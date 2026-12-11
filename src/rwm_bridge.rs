use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::OnceLock;
use std::thread;
use std::time::{Duration, Instant};

use serde::Deserialize;

use crate::mpris::Snapshot;

#[derive(Debug, Clone, Deserialize, Default)]
struct Msg {
    #[serde(default)]
    r#type: String,
    #[serde(default)]
    present: bool,
    #[serde(default)]
    playing: bool,
    #[serde(default)]
    position: f64,
    #[serde(default)]
    duration: f64,
    #[serde(default)]
    volume: f64,
    #[serde(default)]
    muted: bool,
    #[serde(default)]
    title: String,
    #[serde(default)]
    url: String,
    #[serde(default)]
    tab_id: i64,
    #[serde(default)]
    window_id: i64,
}

#[derive(Debug, Clone, Default)]
pub struct YoutubeState {
    pub present: bool,
    pub playing: bool,
    pub position: f64,
    pub duration: f64,
    pub volume: f32,
    pub title: String,
    pub url: String,
}

static CMD_TX: OnceLock<Sender<serde_json::Value>> = OnceLock::new();

fn socket_path() -> PathBuf {
    if let Ok(dir) = std::env::var("XDG_RUNTIME_DIR") {
        PathBuf::from(dir).join("rwm-bridge.sock")
    } else {
        PathBuf::from("/tmp/rwm-bridge.sock")
    }
}

pub fn start_monitor() -> Receiver<YoutubeState> {
    let (state_tx, state_rx) = mpsc::channel();
    let (cmd_tx, cmd_rx) = mpsc::channel::<serde_json::Value>();
    let _ = CMD_TX.set(cmd_tx.clone());

    thread::Builder::new()
        .name("rwm-bridge".into())
        .spawn(move || loop {
            match connect_and_run(&state_tx, &cmd_rx) {
                Ok(()) => {}
                Err(_) => {}
            }
            // Signal absent on disconnect so rwm can fall back to native mpris.
            let _ = state_tx.send(YoutubeState::default());
            thread::sleep(Duration::from_secs(2));
        })
        .ok();

    state_rx
}

fn connect_and_run(
    state_tx: &Sender<YoutubeState>,
    cmd_rx: &Receiver<serde_json::Value>,
) -> std::io::Result<()> {
    let path = socket_path();
    let stream = UnixStream::connect(path)?;
    stream.set_read_timeout(Some(Duration::from_millis(200)))?;
    let mut writer = stream.try_clone()?;
    let mut reader = BufReader::new(stream);

    // Ask host for current state.
    let _ = writeln!(writer, "{{\"type\":\"query\"}}");
    let _ = writer.flush();

    let mut line = String::new();
    loop {
        // Flush pending commands.
        while let Ok(cmd) = cmd_rx.try_recv() {
            if let Ok(s) = serde_json::to_string(&cmd) {
                if writeln!(writer, "{s}").is_err() {
                    return Err(std::io::Error::new(std::io::ErrorKind::BrokenPipe, "write failed"));
                }
                if writer.flush().is_err() {
                    return Err(std::io::Error::new(std::io::ErrorKind::BrokenPipe, "flush failed"));
                }
            }
        }

        line.clear();
        match reader.read_line(&mut line) {
            Ok(0) => return Ok(()), // EOF
            Ok(_) => {
                let trimmed = line.trim();
                if trimmed.is_empty() {
                    continue;
                }
                if let Ok(msg) = serde_json::from_str::<Msg>(trimmed) {
                    if msg.r#type == "youtube_state" {
                        let st = YoutubeState {
                            present: msg.present,
                            playing: msg.playing,
                            position: msg.position.max(0.0),
                            duration: msg.duration.max(0.0),
                            volume: (msg.volume as f32).clamp(0.0, 1.0),
                            title: msg.title,
                            url: msg.url,
                        };
                        let _ = state_tx.send(st);
                    }
                }
            }
            Err(e)
                if e.kind() == std::io::ErrorKind::WouldBlock
                    || e.kind() == std::io::ErrorKind::TimedOut =>
            {
                // Used as a wakeup to send pending commands.
                continue;
            }
            Err(e) => return Err(e),
        }
    }
}

pub fn send_set_volume(volume: f32) {
    if let Some(tx) = CMD_TX.get() {
        let _ = tx.send(serde_json::json!({
            "type": "set_volume",
            "volume": volume.clamp(0.0, 1.0)
        }));
    }
}

pub fn send_workspace_switched(has_youtube_browser: bool) {
    if let Some(tx) = CMD_TX.get() {
        let _ = tx.send(serde_json::json!({
            "type": "workspace_switched",
            "has_youtube_browser": has_youtube_browser
        }));
    }
}

pub fn send_workspace_switch(action: &str) {
    eprintln!("[rwm_bridge] send_workspace_switch: {}", action);
    if let Some(tx) = CMD_TX.get() {
        let _ = tx.send(serde_json::json!({
            "type": "workspace_switch",
            "action": action
        }));
    }
}

/// Send PiP helper-tab transitions for a workspace edge:
/// - browser workspace (selected monitor) -> non-browser workspace: send `out`
/// - non-browser workspace -> browser workspace: send `in`
/// - non-browser -> non-browser: nothing
/// - browser -> browser: nothing
pub fn send_workspace_browser_transition(old_has_browser: bool, new_has_browser: bool) {
    eprintln!(
        "[rwm_bridge] workspace transition old_has_browser={} new_has_browser={}",
        old_has_browser, new_has_browser
    );

    // The workspace edge is the source of truth. Do not keep a second global
    // state flag here: it can become stale after a missed/disconnected bridge
    // command and suppress the next legitimate transition.
    if old_has_browser && !new_has_browser {
        send_workspace_switch("out");
        return;
    }

    // Entering a browser workspace closes the helper tab. This is deliberately
    // sent on every non-browser -> browser edge; the extension handles it
    // idempotently even if the helper tab was already gone.
    if !old_has_browser && new_has_browser {
        send_workspace_switch("in");
    }
}

pub fn is_youtube_url(url: &str) -> bool {
    url.contains("youtube.com/watch")
        || url.contains("youtube.com/shorts")
        || url.contains("music.youtube.com/")
        || url.contains("m.youtube.com/")
}

/// Build an mpris::Snapshot overlay for the bar from YouTube state.
/// Keeps artwork/title from native mpris if available, but overrides progress/volume.
pub fn overlay_snapshot(mut base: Snapshot, yt: &YoutubeState) -> Snapshot {
    if !yt.present {
        return base;
    }
    base.present = true;
    // Keep native mpris metadata/artwork; only override position/length/volume.
    // Prefer YouTube's playing state (it reflects the actual video element).
    base.playing = yt.playing;
    if base.title.is_empty() && !yt.title.is_empty() {
        base.title = yt.title.clone();
    }
    if base.artist.is_empty() {
        base.artist = "YOUTUBE".to_string();
    }
    // Disable native MPRIS position/volume for YouTube: use bridge values.
    base.volume = yt.volume.clamp(0.0, 1.0);
    base.length = yt.duration.max(0.0);
    base.position = yt.position.max(0.0);
    base.position_at = Instant::now();
    base.progress = if yt.duration > 0.0 {
        Some(((yt.position / yt.duration).clamp(0.0, 1.0)) as f32)
    } else {
        None
    };
    // Keep the native MPRIS service name.  YouTube state/volume still comes
    // from the bridge, but play/pause/previous/next must be sent to the real
    // MPRIS player rather than to the synthetic bridge service.
    base
}

pub fn is_bridge_service(service: &str) -> bool {
    service == "youtube:bridge"
}

/// Heuristic: native MPRIS player is a YouTube browser player.
pub fn is_youtube_mpris(service: &str, url: &str, title: &str) -> bool {
    let s = service.to_ascii_lowercase();
    let u = url.to_ascii_lowercase();
    let t = title.to_ascii_lowercase();
    u.contains("youtube.com/") || u.contains("music.youtube.com/")
        || s.contains("youtube") // rare, but harmless
        || (s.contains("firefox") && (u.contains("youtube") || t.contains("youtube")))
        || (s.contains("mozilla") && (u.contains("youtube") || t.contains("youtube")))
        || (s.contains("chrom") && (u.contains("youtube")))
}
