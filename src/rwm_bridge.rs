use std::fs::{File, OpenOptions};
use std::io::{BufRead, BufReader, BufWriter, Write};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Mutex, OnceLock};
use std::thread;
use std::time::{Duration, Instant};

use serde::Deserialize;

use crate::mpris::Snapshot;

struct LogSink {
    path: PathBuf,
    writer: BufWriter<File>,
}

/// Shortcut/bridge diagnostics go to stderr and to a small append-only file so
/// they are still available when rwm is launched by a session manager.
pub fn write_yt_log(args: std::fmt::Arguments<'_>) {
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| format!("{}.{:03}", d.as_secs(), d.subsec_millis()))
        .unwrap_or_else(|_| "?".to_string());
    eprintln!("[{stamp}] {args}");
    let path = std::env::var_os("RWM_YT_LOG")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/tmp/rwm-yt.log"));
    // Reuse one buffered append handle instead of opening and closing the log
    // file for every diagnostic line.
    static SINK: OnceLock<Mutex<Option<LogSink>>> = OnceLock::new();
    let sink = SINK.get_or_init(|| Mutex::new(None));
    if let Ok(mut guard) = sink.lock() {
        if guard.as_ref().is_none_or(|sink| sink.path != path) {
            *guard = OpenOptions::new()
                .create(true)
                .append(true)
                .open(&path)
                .ok()
                .map(|file| LogSink {
                    path,
                    writer: BufWriter::new(file),
                });
        }
        if let Some(sink) = guard.as_mut() {
            let _ = writeln!(sink.writer, "[{stamp}] {args}");
            // Flush per line so diagnostics survive an immediate crash.
            let _ = sink.writer.flush();
        }
    }
}

macro_rules! yt_log {
    ($($arg:tt)*) => {
        write_yt_log(format_args!($($arg)*))
    };
}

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
    #[allow(dead_code)]
    muted: bool,
    #[serde(default)]
    title: String,
    #[serde(default)]
    url: String,
    #[serde(default)]
    #[allow(dead_code)]
    tab_id: i64,
    #[serde(default)]
    #[allow(dead_code)]
    window_id: i64,
    #[serde(default)]
    active: bool,
}

#[derive(Debug, Clone, Default)]
pub struct YoutubeState {
    pub present: bool,
    pub active: bool,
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
                Ok(()) => yt_log!("[rwm][yt] bridge disconnected"),
                Err(err) => yt_log!("[rwm][yt] bridge unavailable: {err}"),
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
    let stream = UnixStream::connect(&path)?;
    yt_log!("[rwm][yt] bridge connected: {}", path.display());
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
                            active: msg.active,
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

#[allow(dead_code)]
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
