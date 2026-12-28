use std::fs;
use std::process::{Command, Output, Stdio};
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use zbus::blocking::{Connection, Proxy};
use zbus::zvariant::OwnedObjectPath;

/// Convert a 24-bit RGB value to the normalized RGBA used by status tokens.
fn col(hex: u32) -> [f32; 4] {
    [
        ((hex >> 16) & 0xff) as f32 / 255.0,
        ((hex >> 8) & 0xff) as f32 / 255.0,
        (hex & 0xff) as f32 / 255.0,
        1.0,
    ]
}

#[derive(Debug, Clone, PartialEq)]
pub enum StatusToken {
    Text(String),
    ScrollText(String),
    Fg([f32; 4]),
    Bg([f32; 4]),
    Reset,
    Forward(i32),
    Rect(i32, i32, u32, u32),
}

/// Battery state for the drawn gauge. The icon is geometry, not a font glyph.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BatteryGauge {
    pub percent: i32,
    pub charging: bool,
}

/// Reference size of the drawn battery, used to scale it to the bar height.
const BATTERY_REF_W: i32 = 51;
const BATTERY_REF_H: i32 = 25;

/// The gauge is deliberately smaller than the bar's full content height.
pub fn battery_height(content_h: i32) -> i32 {
    ((content_h * 9) / 10).clamp(12, 24)
}

/// Width of the drawn gauge for a given bar content height. Both the painter
/// and the bar geometry use this so the reserved space matches the pixels.
pub fn battery_width(content_h: i32) -> i32 {
    (battery_height(content_h) * BATTERY_REF_W) / BATTERY_REF_H
}

/// One painted run of the status bar: a string and the two colors it is drawn
/// with. Layout and color decisions live in `Status::runs`, so the renderer
/// never has to interpret markup characters to know what to draw.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StatusRun {
    pub text: String,
    pub fg: u32,
    pub bg: u32,
    /// Draw with the animated, clipped scroll field instead of plain text.
    pub scroll: bool,
    /// When set, draw a battery gauge instead of `text`.
    pub battery: Option<BatteryGauge>,
}

/// The top-right bar's state as typed values. Icons are derived from the
/// readings and only change when the underlying state changes; the text
/// values are the parts that get re-polled. Nothing here is a markup string.
#[derive(Debug, Clone, PartialEq)]
pub struct Status {
    /// Custom root-window text. When set it replaces the built-in cells.
    pub custom: Option<String>,
    /// Scrolling title while a player is playing, empty otherwise.
    pub playing: Option<String>,
    pub battery_percent: i32,
    pub battery_charging: bool,
    pub cpu_percent: f32,
    pub mem_icon: &'static str,
    pub mem_text: String,
    pub mem_warn: bool,
    pub wifi_icon: &'static str,
    pub wifi_text: String,
}

impl Status {
    /// Value used by the bar cache. Only the polled values appear here, so a
    /// stable idle reading keeps the right window untouched.
    pub fn key(&self) -> String {
        if let Some(custom) = &self.custom {
            return format!("custom:{custom}");
        }
        format!(
            "{}:{}:{}:{}:{}:{}:{}:{}:{}",
            self.playing.as_deref().unwrap_or(""),
            self.battery_percent,
            self.battery_charging,
            self.cpu_percent,
            self.mem_icon,
            self.mem_text,
            self.mem_warn,
            self.wifi_icon,
            self.wifi_text,
        )
    }

    /// The status cells in the exact dwm left-to-right order. Each run carries
    /// its own foreground and background, so the drawn pixels are fully
    /// described here with no `^c`/`^b` markup in between. `scroll` marks the
    /// animated MPRIS field, which the renderer clips and advances itself.
    pub fn runs(&self) -> Vec<StatusRun> {
        const SAV: u32 = 0xa6e3a1;
        const BAT: u32 = 0x96cdfb;
        const DIM: u32 = 0x1e1d2d;
        const VAL: u32 = 0xd9e0ee;
        const NORM: u32 = 0x585767;
        const CPU_BG: u32 = 0xa6e3a1;
        const VAL_BG: u32 = 0x282737;
        const WIFI_BG: u32 = 0x96cdfb;
        const PLAY_BG: u32 = 0xb8e9b4;
        let mem_fg = if self.mem_warn { 0xed8796 } else { DIM };

        if let Some(playing) = &self.playing {
            let runs = vec![
                StatusRun {
                    text: String::new(),
                    fg: SAV,
                    bg: DIM,
                    scroll: false,
                    battery: None,
                },
                StatusRun {
                    text: " ".into(),
                    fg: SAV,
                    bg: DIM,
                    scroll: false,
                    battery: None,
                },
                StatusRun {
                    text: " ".into(),
                    fg: DIM,
                    bg: DIM,
                    scroll: false,
                    battery: None,
                },
                StatusRun {
                    text: " 󰎆".into(),
                    fg: DIM,
                    bg: PLAY_BG,
                    scroll: false,
                    battery: None,
                },
                StatusRun {
                    text: format!(" {playing}"),
                    fg: DIM,
                    bg: PLAY_BG,
                    scroll: true,
                    battery: None,
                },
                StatusRun {
                    text: " ".into(),
                    fg: mem_fg,
                    bg: DIM,
                    scroll: false,
                    battery: None,
                },
                StatusRun {
                    text: format!(" {}", self.mem_icon),
                    fg: mem_fg,
                    bg: WIFI_BG,
                    scroll: false,
                    battery: None,
                },
                StatusRun {
                    text: " ".into(),
                    fg: mem_fg,
                    bg: WIFI_BG,
                    scroll: false,
                    battery: None,
                },
                StatusRun {
                    text: " ".into(),
                    fg: DIM,
                    bg: DIM,
                    scroll: false,
                    battery: None,
                },
                StatusRun {
                    text: format!(" {}", self.wifi_icon),
                    fg: DIM,
                    bg: WIFI_BG,
                    scroll: false,
                    battery: None,
                },
                // Trailing padding keeps the WiFi background the same shape as
                // the memory cell's background.
                StatusRun {
                    text: " ".into(),
                    fg: VAL,
                    bg: WIFI_BG,
                    scroll: false,
                    battery: None,
                },
                // Single gap between the WiFi cell and the battery gauge.
                StatusRun {
                    text: " ".into(),
                    fg: DIM,
                    bg: DIM,
                    scroll: false,
                    battery: None,
                },
                StatusRun {
                    text: String::new(),
                    fg: BAT,
                    bg: DIM,
                    scroll: false,
                    battery: Some(BatteryGauge {
                        percent: self.battery_percent,
                        charging: self.battery_charging,
                    }),
                },
                StatusRun {
                    text: " ".into(),
                    fg: BAT,
                    bg: DIM,
                    scroll: false,
                    battery: None,
                },
            ];
            return runs;
        }

        vec![
            StatusRun {
                text: "  ".into(),
                fg: SAV,
                bg: DIM,
                scroll: false,
                battery: None,
            },
            StatusRun {
                text: " ".into(),
                fg: DIM,
                bg: CPU_BG,
                scroll: false,
                battery: None,
            },
            StatusRun {
                text: " ".into(),
                fg: VAL,
                bg: CPU_BG,
                scroll: false,
                battery: None,
            },
            StatusRun {
                text: format!(" {:>4.1}% ", self.cpu_percent),
                fg: VAL,
                bg: VAL_BG,
                scroll: false,
                battery: None,
            },
            StatusRun {
                text: " ".into(),
                fg: mem_fg,
                bg: DIM,
                scroll: false,
                battery: None,
            },
            StatusRun {
                text: format!(" {}", self.mem_icon),
                fg: mem_fg,
                bg: CPU_BG,
                scroll: false,
                battery: None,
            },
            StatusRun {
                text: " ".into(),
                fg: VAL,
                bg: CPU_BG,
                scroll: false,
                battery: None,
            },
            StatusRun {
                text: format!(" {} ", self.mem_text),
                fg: VAL,
                bg: VAL_BG,
                scroll: false,
                battery: None,
            },
            StatusRun {
                text: " ".into(),
                fg: DIM,
                bg: DIM,
                scroll: false,
                battery: None,
            },
            StatusRun {
                text: format!(" {}", self.wifi_icon),
                fg: DIM,
                bg: WIFI_BG,
                scroll: false,
                battery: None,
            },
            StatusRun {
                text: " ".into(),
                fg: VAL,
                bg: WIFI_BG,
                scroll: false,
                battery: None,
            },
            StatusRun {
                text: format!(" {} ", self.wifi_text),
                fg: VAL,
                bg: VAL_BG,
                scroll: false,
                battery: None,
            },
            // One gap after the WiFi cell, as in MPRIS mode.
            StatusRun {
                text: " ".into(),
                fg: NORM,
                bg: DIM,
                scroll: false,
                battery: None,
            },
            StatusRun {
                text: String::new(),
                fg: BAT,
                bg: DIM,
                scroll: false,
                battery: Some(BatteryGauge {
                    percent: self.battery_percent,
                    charging: self.battery_charging,
                }),
            },
            StatusRun {
                text: " ".into(),
                fg: BAT,
                bg: DIM,
                scroll: false,
                battery: None,
            },
        ]
    }
}

pub fn parse_color(s: &str) -> Option<[f32; 4]> {
    let s = s.trim().trim_start_matches('#');
    if s.len() == 6 {
        let val = u32::from_str_radix(s, 16).ok()?;
        Some(col(val))
    } else if s.len() == 3 {
        let r = u8::from_str_radix(&s[0..1], 16).ok()?;
        let g = u8::from_str_radix(&s[1..2], 16).ok()?;
        let b = u8::from_str_radix(&s[2..3], 16).ok()?;
        Some([
            (r * 17) as f32 / 255.0,
            (g * 17) as f32 / 255.0,
            (b * 17) as f32 / 255.0,
            1.0,
        ])
    } else {
        None
    }
}

pub fn parse_status(text: &str) -> Vec<StatusToken> {
    let mut tokens = Vec::new();
    let mut current_text = String::new();
    let mut scrolling = false;
    let mut chars = text.chars().peekable();

    while let Some(ch) = chars.next() {
        if ch == '^' {
            if chars.peek() == Some(&'^') {
                chars.next();
                current_text.push('^');
                continue;
            }
            if !current_text.is_empty() {
                let text = std::mem::take(&mut current_text);
                tokens.push(if scrolling {
                    StatusToken::ScrollText(text)
                } else {
                    StatusToken::Text(text)
                });
            }
            let mut code = String::new();
            for c in chars.by_ref() {
                if c == '^' {
                    break;
                }
                code.push(c);
            }
            if code.is_empty() {
                continue;
            }
            match code.chars().next() {
                Some('c') => {
                    if let Some(color) = parse_color(&code[1..]) {
                        tokens.push(StatusToken::Fg(color));
                    }
                }
                Some('b') => {
                    if let Some(color) = parse_color(&code[1..]) {
                        tokens.push(StatusToken::Bg(color));
                    }
                }
                Some('d') => {
                    tokens.push(StatusToken::Reset);
                }
                Some('m') => scrolling = true,
                Some('M') => scrolling = false,
                Some('f') => {
                    if let Ok(offset) = code[1..].parse::<i32>() {
                        tokens.push(StatusToken::Forward(offset));
                    }
                }
                Some('r') => {
                    let parts: Vec<&str> = code[1..].split(',').collect();
                    if parts.len() == 4
                        && let (Ok(x), Ok(y), Ok(w), Ok(h)) = (
                            parts[0].parse::<i32>(),
                            parts[1].parse::<i32>(),
                            parts[2].parse::<u32>(),
                            parts[3].parse::<u32>(),
                        )
                    {
                        tokens.push(StatusToken::Rect(x, y, w, h));
                    }
                }
                _ => {}
            }
        } else {
            current_text.push(ch);
        }
    }

    if !current_text.is_empty() {
        tokens.push(if scrolling {
            StatusToken::ScrollText(current_text)
        } else {
            StatusToken::Text(current_text)
        });
    }

    tokens
}

/// Hard deadline for every status helper process. `Command::output()` would
/// wait forever on a stalled NetworkManager D-Bus call and freeze the WM's
/// single main loop; the worker kills the child instead.
const WIFI_COMMAND_TIMEOUT: Duration = Duration::from_millis(500);
/// Coalesce signal bursts (a disconnect emits many) into at most one read per
/// this interval.
const WIFI_MIN_REFRESH: Duration = Duration::from_millis(500);
/// Background cadence for setups without NetworkManager signals.
const WIFI_FALLBACK_INTERVAL: Duration = Duration::from_secs(3);
const WIFI_TICK: Duration = Duration::from_millis(100);

#[derive(Debug, Clone)]
struct WifiReading {
    ok: bool,
    ssid: String,
    icon: &'static str,
}

impl Default for WifiReading {
    fn default() -> Self {
        Self {
            ok: false,
            ssid: String::new(),
            icon: "󰤭",
        }
    }
}

/// Network status is gathered entirely off the main thread. The WM only
/// copies the cached tuple, so a slow `nmcli`/D-Bus call can never stall
/// drawing or input handling.
struct WifiMonitor {
    reading: Arc<Mutex<WifiReading>>,
}

impl WifiMonitor {
    fn start() -> Self {
        let reading = Arc::new(Mutex::new(WifiReading::default()));
        // Start with one read as soon as the worker runs.
        let dirty = Arc::new(AtomicBool::new(true));

        let worker_dirty = Arc::clone(&dirty);
        let worker_reading = Arc::clone(&reading);
        let _ = thread::Builder::new()
            .name("rwm-wifi".into())
            .spawn(move || Self::read_loop(worker_dirty, worker_reading));

        let signal_dirty = Arc::clone(&dirty);
        let signal_cache = Arc::clone(&reading);
        let _ = thread::Builder::new()
            .name("rwm-wifi-dbus".into())
            .spawn(move || Self::listen_network_manager(signal_dirty, signal_cache));

        Self { reading }
    }

    /// D-Bus setup happens here, not in `StatusSampler::new()`. If
    /// NetworkManager is absent or slow to answer, the read loop still
    /// refreshes on its own 3 s cadence.
    fn listen_network_manager(dirty: Arc<AtomicBool>, cache: Arc<Mutex<WifiReading>>) {
        let Ok(conn) = zbus::blocking::Connection::system() else {
            return;
        };
        let Ok(dbus) = zbus::blocking::fdo::DBusProxy::new(&conn) else {
            return;
        };
        let Ok(names) = dbus.list_names() else {
            return;
        };
        if !names
            .iter()
            .any(|name| name.as_str() == "org.freedesktop.NetworkManager")
        {
            return;
        }
        let rules = [
            "type='signal',sender='org.freedesktop.NetworkManager',interface='org.freedesktop.DBus.Properties',member='PropertiesChanged'",
            "type='signal',sender='org.freedesktop.NetworkManager',member='StateChanged'",
        ];
        for rule in rules {
            let Ok(parsed) = zbus::OwnedMatchRule::try_from(rule) else {
                continue;
            };
            if dbus.add_match_rule(parsed.into()).is_err() {
                return;
            }
        }
        let events = zbus::blocking::MessageIterator::from(&conn);
        for _ in events {
            match StatusSampler::read_wifi_dbus(&conn) {
                Some((ok, ssid, icon)) => Self::publish(&cache, WifiReading { ok, ssid, icon }),
                None => dirty.store(true, Ordering::Release),
            }
        }
    }

    fn read_loop(dirty: Arc<AtomicBool>, cache: Arc<Mutex<WifiReading>>) {
        // One system bus connection for the life of the worker, reused by every read.
        let dbus = Connection::system().ok();
        let mut last_read = Instant::now() - WIFI_MIN_REFRESH;
        let mut have_reading = false;
        loop {
            let now = Instant::now();
            let signaled = dirty.load(Ordering::Acquire);
            let due = now.duration_since(last_read) >= WIFI_FALLBACK_INTERVAL;
            if (signaled || due || !have_reading)
                && now.duration_since(last_read) >= WIFI_MIN_REFRESH
            {
                // Clear before the read: signals that arrive while we are
                // blocked schedule one more read after the minimum interval.
                dirty.store(false, Ordering::Release);
                let (ok, ssid, icon) = dbus
                    .as_ref()
                    .and_then(|conn| StatusSampler::read_wifi_dbus(conn))
                    .unwrap_or_else(StatusSampler::read_wifi);
                Self::publish(&cache, WifiReading { ok, ssid, icon });
                have_reading = true;
                last_read = Instant::now();
            }
            thread::sleep(WIFI_TICK);
        }
    }

    /// Keep a real SSID when a probe only reports the generic "Connected"
    /// fallback (same rule as the old sampler).
    fn should_replace(next: &WifiReading, current: &WifiReading) -> bool {
        next.ssid != "Connected"
            || !current.ok
            || current.ssid.is_empty()
            || current.ssid == "Connected"
    }

    fn publish(cache: &Mutex<WifiReading>, next: WifiReading) {
        let mut current = cache
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if Self::should_replace(&next, &current) {
            *current = next;
        }
    }

    fn snapshot(&self) -> (bool, String, &'static str) {
        let guard = self
            .reading
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        (guard.ok, guard.ssid.clone(), guard.icon)
    }
}

pub struct StatusSampler {
    last_total: u64,
    last_active: u64,
    last_sample_time: Instant,
    wifi: WifiMonitor,
    cached_status: Status,
    cached_mpris_key: String,
    custom: Option<String>,
}

impl StatusSampler {
    pub fn new() -> Self {
        let mut s = Self {
            last_total: 0,
            last_active: 0,
            last_sample_time: Instant::now() - Duration::from_secs(10),
            wifi: WifiMonitor::start(),
            cached_status: Status {
                custom: None,
                playing: None,
                battery_percent: 100,
                battery_charging: false,
                cpu_percent: 0.0,
                mem_icon: "󰾆",
                mem_text: "0Mi".into(),
                mem_warn: false,
                wifi_icon: "󰤭",
                wifi_text: "Disconnected".into(),
            },
            cached_mpris_key: String::new(),
            custom: None,
        };
        s.cached_status = s.sample();
        s
    }

    pub fn set_custom(&mut self, text: Option<String>) {
        self.custom = text;
    }

    pub fn sample(&mut self) -> Status {
        self.sample_with_mpris(None)
    }

    /// When the cached status becomes stale, so the main loop can sleep until
    /// then instead of waking on a fixed timer.
    pub fn next_sample(&self) -> Instant {
        self.last_sample_time + std::time::Duration::from_secs(1)
    }

    pub fn sample_with_mpris(&mut self, mpris: Option<&crate::mpris::Snapshot>) -> Status {
        let has_player = mpris.is_some_and(|player| player.present);
        if !has_player && let Some(ref custom) = self.custom {
            return Status {
                custom: Some(custom.clone()),
                playing: None,
                battery_percent: 0,
                battery_charging: false,
                cpu_percent: 0.0,
                mem_icon: "",
                mem_text: String::new(),
                mem_warn: false,
                wifi_icon: "",
                wifi_text: String::new(),
            };
        }
        let mpris_key = match mpris {
            Some(player) if player.present && player.playing => {
                format!("playing:{}:{}", player.service, player.scroll_text())
            }
            Some(player) if player.present => format!("paused:{}", player.service),
            _ => String::new(),
        };
        let now = Instant::now();
        // Update every 1000ms
        if now.duration_since(self.last_sample_time).as_millis() >= 1000
            || self.cached_mpris_key != mpris_key
        {
            self.last_sample_time = now;
            self.cached_status = self.generate_status(mpris);
            self.cached_mpris_key = mpris_key;
        }
        self.cached_status.clone()
    }

    fn get_wifi(&mut self) -> (bool, String, &'static str) {
        // The worker owns every blocking nmcli/D-Bus call. This only copies a
        // mutex-guarded tuple, so sampling never stalls the WM's main loop.
        self.wifi.snapshot()
    }

    fn generate_status(&mut self, mpris: Option<&crate::mpris::Snapshot>) -> Status {
        let mpris_player = mpris.filter(|player| player.present && player.playing);
        let cpu = self.read_cpu();
        let (mem_percent, mem_text) = Self::read_memory();
        let (cap, charging) = Self::read_battery();
        let (wifi_ok, ssid, wicon) = self.get_wifi();

        let mem_icon = if mem_percent < 40 {
            "󰾆"
        } else if mem_percent < 80 {
            "󰾅"
        } else {
            "󰓅"
        };

        Status {
            custom: None,
            playing: mpris_player.map(|player| player.scroll_text()),
            battery_percent: cap,
            battery_charging: charging,
            cpu_percent: cpu,
            mem_icon,
            mem_text,
            mem_warn: mem_percent >= 80,
            wifi_icon: wicon,
            wifi_text: if wifi_ok { ssid } else { "Disconnected".into() },
        }
    }

    fn read_cpu(&mut self) -> f32 {
        let Ok(content) = fs::read_to_string("/proc/stat") else {
            return 0.0;
        };
        let Some(line) = content.lines().next() else {
            return 0.0;
        };
        let parts: Vec<u64> = line
            .split_whitespace()
            .skip(1)
            .filter_map(|s| s.parse().ok())
            .collect();
        if parts.len() < 4 {
            return 0.0;
        }
        let total: u64 = parts.iter().sum();
        let idle: u64 = parts[3] + parts.get(4).copied().unwrap_or(0);
        let active = total.saturating_sub(idle);

        let mut cpu = 0.0f32;
        if self.last_total > 0 && total > self.last_total {
            let td = total - self.last_total;
            let ad = active.saturating_sub(self.last_active);
            cpu = (ad as f32 * 100.0) / (td as f32);
        }
        self.last_total = total;
        self.last_active = active;
        cpu
    }

    fn read_memory() -> (u32, String) {
        let Ok(content) = fs::read_to_string("/proc/meminfo") else {
            return (0, "0Mi".into());
        };
        let mut total = 0u64;
        let mut available = 0u64;
        for line in content.lines() {
            if line.starts_with("MemTotal:") {
                total = line
                    .split_whitespace()
                    .nth(1)
                    .and_then(|s| s.parse().ok())
                    .unwrap_or(0);
            } else if line.starts_with("MemAvailable:") {
                available = line
                    .split_whitespace()
                    .nth(1)
                    .and_then(|s| s.parse().ok())
                    .unwrap_or(0);
            }
        }
        let used = total.saturating_sub(available);
        let percent = (used * 100 + total / 2).checked_div(total).unwrap_or(0) as u32;
        let text = if used >= 1024 * 1024 {
            format!("{:.1}Gi", used as f64 / (1024.0 * 1024.0))
        } else if used >= 1024 {
            format!("{:.1}Mi", used as f64 / 1024.0)
        } else {
            format!("{}kB", used)
        };
        (percent, text)
    }

    fn read_battery() -> (i32, bool) {
        let cap = fs::read_to_string("/sys/class/power_supply/BAT0/capacity")
            .ok()
            .and_then(|s| s.trim().parse().ok())
            .unwrap_or(100);
        let charging = fs::read_to_string("/sys/class/power_supply/AC0/online")
            .ok()
            .and_then(|s| s.trim().parse::<i32>().ok())
            .unwrap_or(0)
            == 1;
        (cap, charging)
    }

    /// Runs a status helper with a hard deadline. `Command::output()` would
    /// wait indefinitely if NetworkManager stops answering D-Bus; polling
    /// `try_wait()` lets the worker kill a stuck child and move on.
    fn command_with_timeout(args: &[&str]) -> Option<Output> {
        let (program, rest) = args.split_first()?;
        let mut child = Command::new(program)
            .args(rest)
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .ok()?;
        let deadline = Instant::now() + WIFI_COMMAND_TIMEOUT;
        loop {
            match child.try_wait() {
                Ok(Some(_)) => break,
                Ok(None) if Instant::now() < deadline => {
                    thread::sleep(Duration::from_millis(5));
                }
                _ => {
                    let _ = child.kill();
                    break;
                }
            }
        }
        // Reaps the child (including one we just killed) and drains stdout.
        child.wait_with_output().ok()
    }

    fn signal_icon(strength: i32) -> &'static str {
        if strength > 60 {
            "󰤨"
        } else if strength > 45 {
            "󰤥"
        } else if strength > 35 {
            "󰤢"
        } else {
            "󰤟"
        }
    }

    /// Reads WiFi state from NetworkManager over the already-open system bus.
    /// Returns `None` when NetworkManager is absent or the connection is not
    /// wired/wireless, so the caller can use the command fallback chain.
    fn read_wifi_dbus(conn: &Connection) -> Option<(bool, String, &'static str)> {
        let nm = Proxy::new(
            conn,
            "org.freedesktop.NetworkManager",
            "/org/freedesktop/NetworkManager",
            "org.freedesktop.NetworkManager",
        )
        .ok()?;

        // "/" means there is no primary connection at all.
        let primary: OwnedObjectPath = nm.get_property("PrimaryConnection").ok()?;
        if primary.as_str() == "/" {
            return Some((false, "Disconnected".into(), "󰤭"));
        }

        let active = Proxy::new(
            conn,
            "org.freedesktop.NetworkManager",
            primary.as_str(),
            "org.freedesktop.NetworkManager.Connection.Active",
        )
        .ok()?;
        let conn_type: String = active.get_property("Type").ok()?;
        let id: String = active.get_property("Id").unwrap_or_default();

        if conn_type == "802-3-ethernet" {
            return Some((true, if id.is_empty() { "Wired".into() } else { id }, "󰈀"));
        }
        if conn_type != "802-11-wireless" {
            return None;
        }

        let devices: Vec<OwnedObjectPath> = active.get_property("Devices").unwrap_or_default();
        for dev_path in devices {
            let Ok(dev) = Proxy::new(
                conn,
                "org.freedesktop.NetworkManager",
                dev_path.as_str(),
                "org.freedesktop.NetworkManager.Device.Wireless",
            ) else {
                continue;
            };
            let Ok(ap_path) = dev.get_property::<OwnedObjectPath>("ActiveAccessPoint") else {
                continue;
            };
            if ap_path.as_str() == "/" {
                continue;
            }
            let Ok(ap) = Proxy::new(
                conn,
                "org.freedesktop.NetworkManager",
                ap_path.as_str(),
                "org.freedesktop.NetworkManager.AccessPoint",
            ) else {
                continue;
            };
            let ssid_bytes: Vec<u8> = ap.get_property("Ssid").unwrap_or_default();
            let ssid = String::from_utf8_lossy(&ssid_bytes).into_owned();
            if ssid.is_empty() {
                continue;
            }
            let strength: u8 = ap.get_property("Strength").unwrap_or(80);
            return Some((true, ssid, Self::signal_icon(strength as i32)));
        }

        // Connected per NM but the AP could not be read: use the profile name.
        Some((true, if id.is_empty() { "Connected".into() } else { id }, "󰤨"))
    }

    fn read_wifi() -> (bool, String, &'static str) {
        let wireless_interfaces = Self::wireless_interfaces();

        // 1. Try nmcli dev status / device listing (fastest and most reliable for NetworkManager)
        if let Some(output) = Self::command_with_timeout(&[
            "nmcli",
            "-t",
            "-f",
            "DEVICE,TYPE,STATE,CONNECTION",
            "device",
        ]) && output.status.success()
        {
            let text = String::from_utf8_lossy(&output.stdout);
            for line in text.lines() {
                let parts: Vec<&str> = line.split(':').collect();
                if parts.len() >= 4 {
                    let dev = parts[0].trim();
                    let dtype = parts[1].trim();
                    let state = parts[2].trim();
                    let conn = parts[3..].join(":").trim().replace("\\:", ":");
                    if (dev.starts_with("wl") || dtype == "wifi" || dtype == "wireless")
                        && state == "connected"
                        && !conn.is_empty()
                    {
                        return (true, conn, "󰤨");
                    }
                }
            }
        }

        // 2. Try nmcli dev wifi (to get active SSID with signal strength if possible)
        for args in [
            &["-t", "-f", "in-use,ssid,signal", "dev", "wifi"][..],
            &["-t", "-f", "active,ssid,signal", "dev", "wifi"][..],
        ] {
            if let Some(output) = Self::command_with_timeout(args)
                && output.status.success()
            {
                let text = String::from_utf8_lossy(&output.stdout);
                for line in text.lines() {
                    let is_active = line.starts_with('*')
                        || line.starts_with("yes")
                        || line.starts_with("true")
                        || line.starts_with("\\*");
                    if is_active {
                        let after_colon = line.split_once(':').map(|(_, r)| r).unwrap_or(line);
                        let mut parts = after_colon.split(':');
                        let ssid = parts.next().unwrap_or("").trim().replace("\\:", ":");
                        let signal: i32 = parts.next().and_then(|s| s.parse().ok()).unwrap_or(80);
                        if !ssid.is_empty() {
                            let icon = if signal > 60 {
                                "󰤨"
                            } else if signal > 45 {
                                "󰤥"
                            } else if signal > 35 {
                                "󰤢"
                            } else {
                                "󰤟"
                            };
                            return (true, ssid, icon);
                        }
                    }
                }
            }
        }

        // 3. Try nmcli active connections
        if let Some(output) = Self::command_with_timeout(&[
            "nmcli",
            "-t",
            "-f",
            "NAME,TYPE,DEVICE",
            "connection",
            "show",
            "--active",
        ]) && output.status.success()
        {
            let text = String::from_utf8_lossy(&output.stdout);
            for line in text.lines() {
                let parts: Vec<&str> = line.split(':').collect();
                if parts.len() >= 2 {
                    let name = parts[0].trim().replace("\\:", ":");
                    let rest = parts[1..].join(":");
                    if (rest.contains("wireless") || rest.contains("wifi") || rest.contains("wlan"))
                        && !name.is_empty()
                    {
                        return (true, name, "󰤨");
                    }
                }
            }
        }

        // 4. Try busctl to query NetworkManager PrimaryConnection over system D-Bus
        if let Some(output) = Self::command_with_timeout(&[
            "busctl",
            "--system",
            "get-property",
            "org.freedesktop.NetworkManager",
            "/org/freedesktop/NetworkManager",
            "org.freedesktop.NetworkManager",
            "PrimaryConnection",
        ]) && output.status.success()
        {
            let text = String::from_utf8_lossy(&output.stdout);
            if let Some(path) = text.split('"').nth(1)
                && path.starts_with("/org/freedesktop/NetworkManager/ActiveConnection/")
                && let Some(id_out) = Self::command_with_timeout(&[
                    "busctl",
                    "--system",
                    "get-property",
                    "org.freedesktop.NetworkManager",
                    path,
                    "org.freedesktop.NetworkManager.Connection.Active",
                    "Id",
                ])
                && id_out.status.success()
            {
                let id_text = String::from_utf8_lossy(&id_out.stdout);
                if let Some(ssid) = id_text.split('"').nth(1) {
                    let s = ssid.trim();
                    if !s.is_empty() {
                        return (true, s.to_string(), "󰤨");
                    }
                }
            }
        }

        // 5. Try iwctl (for iwd daemon)
        for name in &wireless_interfaces {
            if let Some(output) = Self::command_with_timeout(&[
                "iwctl",
                "--dont-ask",
                "station",
                name.as_str(),
                "show",
            ]) && output.status.success()
            {
                let text = String::from_utf8_lossy(&output.stdout);
                for line in text.lines() {
                    if let Some(pos) = line.find("Connected network") {
                        let rest = &line[pos + "Connected network".len()..];
                        let ssid = rest.trim();
                        if !ssid.is_empty() {
                            return (true, ssid.to_string(), "󰤨");
                        }
                    }
                }
            }
        }

        // 6. Try wpa_cli status
        if let Some(output) = Self::command_with_timeout(&["wpa_cli", "status"])
            && output.status.success()
        {
            let text = String::from_utf8_lossy(&output.stdout);
            for line in text.lines() {
                if let Some(ssid) = line.strip_prefix("ssid=") {
                    let s = ssid.trim();
                    if !s.is_empty() {
                        return (true, s.to_string(), "󰤨");
                    }
                }
            }
        }

        // 7. Try iw dev <iface> link
        for name in &wireless_interfaces {
            if let Some(output) = Self::command_with_timeout(&["iw", "dev", name.as_str(), "link"])
                && output.status.success()
            {
                let text = String::from_utf8_lossy(&output.stdout);
                for line in text.lines() {
                    let line = line.trim();
                    if let Some(ssid) = line.strip_prefix("SSID: ") {
                        let ssid = ssid.trim();
                        if !ssid.is_empty() {
                            return (true, ssid.to_string(), "󰤨");
                        }
                    }
                }
            }
        }

        // 8. Try iwgetid -r
        if let Some(output) = Self::command_with_timeout(&["iwgetid", "-r"])
            && output.status.success()
        {
            let ssid = String::from_utf8_lossy(&output.stdout).trim().to_string();
            if !ssid.is_empty() {
                return (true, ssid, "󰤨");
            }
        }

        // 9. Check if any wireless interface is UP / has carrier
        for name in &wireless_interfaces {
            let path = std::path::Path::new("/sys/class/net").join(name);
            let oper = fs::read_to_string(path.join("operstate"))
                .map(|s| s.trim().to_string())
                .unwrap_or_default();
            let carrier = fs::read_to_string(path.join("carrier"))
                .map(|s| s.trim() == "1")
                .unwrap_or(false);
            if oper == "up" || carrier {
                return (true, "Connected".to_string(), "󰤨");
            }
        }

        // 10. Check ethernet
        if let Ok(entries) = fs::read_dir("/sys/class/net") {
            for entry in entries.flatten() {
                let name = entry.file_name().to_string_lossy().into_owned();
                if name.starts_with("en") || name.starts_with("eth") {
                    let oper = fs::read_to_string(entry.path().join("operstate"))
                        .map(|s| s.trim().to_string())
                        .unwrap_or_default();
                    if oper == "up" {
                        return (true, "Wired".to_string(), "󰈀");
                    }
                }
            }
        }

        (false, "Disconnected".to_string(), "󰤭")
    }

    fn wireless_interfaces() -> Vec<String> {
        let Ok(entries) = fs::read_dir("/sys/class/net") else {
            return Vec::new();
        };

        entries
            .flatten()
            .filter_map(|entry| {
                let name = entry.file_name().to_string_lossy().into_owned();
                (entry.path().join("wireless").exists() || name.starts_with("wl")).then_some(name)
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_status() {
        let s = "^c#a6e3a1^hello ^b#1E1D2D^world^d^";
        let tokens = parse_status(s);
        assert_eq!(tokens.len(), 5);
        assert!(matches!(tokens[0], StatusToken::Fg(_)));
        assert_eq!(tokens[1], StatusToken::Text("hello ".to_string()));
        assert!(matches!(tokens[2], StatusToken::Bg(_)));
        assert_eq!(tokens[3], StatusToken::Text("world".to_string()));
        assert_eq!(tokens[4], StatusToken::Reset);
    }

    #[test]
    fn test_parse_mpris_scroll_markers() {
        let tokens = parse_status("before^m^scrolling title^M^after");
        assert_eq!(tokens[0], StatusToken::Text("before".to_string()));
        assert_eq!(
            tokens[1],
            StatusToken::ScrollText("scrolling title".to_string())
        );
        assert_eq!(tokens[2], StatusToken::Text("after".to_string()));
    }

    #[test]
    fn test_active_mpris_status_is_typed() {
        let player = crate::mpris::Snapshot {
            present: true,
            playing: true,
            artist: "Example Band".into(),
            title: "A Song".into(),
            ..crate::mpris::Snapshot::default()
        };
        let mut sampler = StatusSampler::new();
        let status = sampler.generate_status(Some(&player));
        assert_eq!(status.playing.as_deref(), Some("[EXAMPLE BAND]  A Song"));
        assert_eq!(status.custom, None);
        let runs = status.runs();
        assert!(
            runs.iter()
                .any(|run| run.text == " 󰎆" && run.bg == 0xb8e9b4)
        );
        let battery_index = runs
            .iter()
            .position(|run| run.battery.is_some())
            .expect("battery run");
        assert_eq!(runs[battery_index - 1].text, " ");
        assert_eq!(runs[battery_index - 1].bg, 0x1e1d2d);
        assert_eq!(runs[battery_index - 2].text, " ");
        assert_eq!(runs[battery_index - 2].bg, 0x96cdfb);
    }

    #[test]
    fn test_active_mpris_mode_bypasses_status_cache() {
        let player = crate::mpris::Snapshot {
            present: true,
            playing: true,
            artist: "Example Band".into(),
            title: "A Song".into(),
            ..crate::mpris::Snapshot::default()
        };
        let mut sampler = StatusSampler::new();
        let status = sampler.sample_with_mpris(Some(&player));
        assert_eq!(status.playing.as_deref(), Some("[EXAMPLE BAND]  A Song"));
    }

    #[test]
    fn test_paused_mpris_mode_reverts_immediately() {
        let playing = crate::mpris::Snapshot {
            present: true,
            playing: true,
            artist: "Example Band".into(),
            title: "A Song".into(),
            service: "org.mpris.MediaPlayer2.test".into(),
            ..crate::mpris::Snapshot::default()
        };
        let paused = crate::mpris::Snapshot {
            playing: false,
            ..playing.clone()
        };
        let mut sampler = StatusSampler::new();
        assert!(sampler.sample_with_mpris(Some(&playing)).playing.is_some());
        let status = sampler.sample_with_mpris(Some(&paused));
        assert!(status.playing.is_none());
        let runs = status.runs();
        assert!(
            runs.iter()
                .any(|run| run.text == " " && run.bg == 0xa6e3a1)
        );
        assert!(runs.iter().any(|run| run.fg == 0x96cdfb
            && run.battery == Some(BatteryGauge {
                percent: status.battery_percent,
                charging: status.battery_charging,
            })));
    }

    #[test]
    fn test_status_sampler_runs_are_markup_free() {
        let mut sampler = StatusSampler::new();
        let status = sampler.sample();
        assert!(status.playing.is_none());
        let runs = status.runs();
        assert!(runs.iter().any(|run| run.text == " "));
        assert!(runs.iter().any(|run| run.bg == 0x282737));
        assert!(runs.iter().all(|run| !run.text.contains('^')));
    }

    #[test]
    fn test_status_runs_match_dwm_layout() {
        let status = Status {
            custom: None,
            playing: None,
            battery_percent: 85,
            battery_charging: false,
            cpu_percent: 12.3,
            mem_icon: "󰾆",
            mem_text: "3.2Gi".into(),
            mem_warn: false,
            wifi_icon: "󰤨",
            wifi_text: "MyWiFi".into(),
        };
        let runs = status.runs();
        let texts: Vec<&str> = runs.iter().map(|run| run.text.as_str()).collect();
        assert_eq!(
            texts,
            [
                "  ", " ", " ", " 12.3% ", " ", " 󰾆", " ", " 3.2Gi ", " ", " 󰤨", " ",
                " MyWiFi ", " ", "", " ",
            ]
        );
        assert_eq!(
            runs[13].battery,
            Some(BatteryGauge {
                percent: 85,
                charging: false
            })
        );
        assert_eq!(runs[13].fg, 0x96cdfb);
        assert_eq!(runs[1].bg, 0xa6e3a1);
        assert_eq!(runs[3].bg, 0x282737);
        assert_eq!(runs[5].bg, 0xa6e3a1);
        assert_eq!(runs[9].bg, 0x96cdfb);
    }

    #[test]
    fn test_battery_gauge_scales_with_bar_height() {
        assert_eq!(battery_width(21), 36);
        assert!(battery_width(16) < battery_width(21));
        assert_eq!(battery_width(0), battery_width(10));
    }

    #[test]
    fn test_battery_key_tracks_charging_state() {
        let mut status = Status {
            custom: None,
            playing: None,
            battery_percent: 50,
            battery_charging: false,
            cpu_percent: 0.0,
            mem_icon: "",
            mem_text: String::new(),
            mem_warn: false,
            wifi_icon: "",
            wifi_text: String::new(),
        };
        let key = status.key();
        status.battery_charging = true;
        assert_ne!(status.key(), key);
    }

    #[test]
    fn test_hung_status_helper_is_killed() {
        let start = Instant::now();
        let output = StatusSampler::command_with_timeout(&["sleep", "30"]);
        let elapsed = start.elapsed();
        assert!(output.is_some());
        assert!(!output.expect("output").status.success());
        assert!(elapsed < Duration::from_secs(2), "elapsed: {elapsed:?}");
    }

    #[test]
    fn test_generic_connected_keeps_previous_ssid() {
        let current = WifiReading {
            ok: true,
            ssid: "Home".into(),
            icon: "󰤨",
        };
        let generic = WifiReading {
            ok: true,
            ssid: "Connected".into(),
            icon: "󰤨",
        };
        assert!(!WifiMonitor::should_replace(&generic, &current));

        let disconnected = WifiReading {
            ok: false,
            ssid: "Disconnected".into(),
            icon: "󰤭",
        };
        assert!(WifiMonitor::should_replace(&disconnected, &current));

        let other = WifiReading {
            ok: true,
            ssid: "Office".into(),
            icon: "󰤨",
        };
        assert!(WifiMonitor::should_replace(&other, &current));
    }
}
