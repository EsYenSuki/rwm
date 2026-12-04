//! dwm.c's `sound_monitor_*` and `on_process`: captures the system output
//! through PipeWire and publishes raw RMS and peak for the adaptive clock animation.

use std::error::Error;
use std::io::Cursor;
use std::mem;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::thread;

use pipewire as pw;
use pw::properties::properties;
use pw::spa;
use spa::param::ParamType;
use spa::param::audio::{AudioFormat, AudioInfoRaw};
use spa::param::format::{MediaSubtype, MediaType};
use spa::param::format_utils;
use spa::pod::serialize::PodSerializer;
use spa::pod::{Object, Pod, Value};
use spa::utils::SpaTypes;

use crate::config::{PW_CAPTURE_LATENCY, PW_MONITOR_SINK};

/// Raw RMS for the adaptive gain and raw peak for the punchy envelope, both
/// `0.0..=1.0`. Normalization and mapping happen in the WM.
#[derive(Clone, Copy, Debug, Default)]
pub struct ChannelLevel {
    pub rms: f32,
    pub peak: f32,
}

/// Per-side levels from the capture stream. The left and right channels are
/// measured independently so the clock can grow toward the side that is
/// actually playing instead of always expanding symmetrically.
pub struct Levels {
    left_rms: AtomicU32,
    left_peak: AtomicU32,
    right_rms: AtomicU32,
    right_peak: AtomicU32,
    /// Set while the bar is hidden behind a fullscreen window. The capture
    /// stream is deactivated, so PipeWire stops delivering buffers at all.
    paused: AtomicBool,
    /// Sends the wanted stream state (`true` = active) to the capture thread.
    control: pw::channel::Sender<bool>,
}

pub type Level = Arc<Levels>;

struct State {
    format: AudioInfoRaw,
    level: Level,
}

/// Starts the capture thread and returns the shared level. It stays at 0 when
/// PipeWire is unavailable, which leaves the clock at its fixed width.
pub fn start() -> Level {
    let (control, commands) = pw::channel::channel::<bool>();
    let level: Level = Arc::new(Levels {
        left_rms: AtomicU32::new(0),
        left_peak: AtomicU32::new(0),
        right_rms: AtomicU32::new(0),
        right_peak: AtomicU32::new(0),
        paused: AtomicBool::new(false),
        control,
    });
    let writer = level.clone();
    let spawned = thread::Builder::new()
        .name("rwm-sound-bar".into())
        .spawn(move || {
            if let Err(err) = run(writer, commands) {
                eprintln!("rwm: clock level monitor stopped: {err}");
            }
        });
    if let Err(err) = spawned {
        eprintln!("rwm: clock level monitor not started: {err}");
    }
    level
}

/// Returns `(left, right)` levels from the most recent buffer.
pub fn read(level: &Level) -> (ChannelLevel, ChannelLevel) {
    (
        ChannelLevel {
            rms: f32::from_bits(level.left_rms.load(Ordering::Relaxed)),
            peak: f32::from_bits(level.left_peak.load(Ordering::Relaxed)),
        },
        ChannelLevel {
            rms: f32::from_bits(level.right_rms.load(Ordering::Relaxed)),
            peak: f32::from_bits(level.right_peak.load(Ordering::Relaxed)),
        },
    )
}

/// Picks the channels that feed the left and right halves of the visualizer.
/// Positioned streams use front-left/front-right; unpositioned or mono streams
/// fall back to the first two interleaved channels (or the single channel for
/// mono, which drives both sides).
fn stereo_channels(format: &AudioInfoRaw) -> (usize, usize) {
    let channels = format.channels() as usize;
    if channels <= 1 {
        return (0, 0);
    }
    let positions = format.position();
    if channels > positions.len() {
        return (0, 1);
    }
    let left = positions[..channels]
        .iter()
        .position(|&p| p == spa::sys::SPA_AUDIO_CHANNEL_FL);
    let right = positions[..channels]
        .iter()
        .position(|&p| p == spa::sys::SPA_AUDIO_CHANNEL_FR);
    match (left, right) {
        (Some(left), Some(right)) => (left, right),
        _ => (0, 1),
    }
}

/// Stops the capture stream while the animated bar is invisible, so PipeWire
/// delivers no buffers and the visualizer costs no CPU. Resuming reactivates
/// the stream; the first frame after that uses a fresh level.
pub fn set_paused(level: &Level, paused: bool) {
    if level.paused.swap(paused, Ordering::Relaxed) == paused {
        return;
    }
    let _ = level.control.send(!paused);
}

fn run(level: Level, commands: pw::channel::Receiver<bool>) -> Result<(), Box<dyn Error>> {
    pw::init();
    let mainloop = pw::main_loop::MainLoopRc::new(None)?;
    let context = pw::context::ContextRc::new(&mainloop, None)?;
    let core = context.connect_rc(None)?;

    let mut props = properties! {
        *pw::keys::MEDIA_TYPE => "Audio",
        *pw::keys::MEDIA_CATEGORY => "Capture",
        *pw::keys::MEDIA_ROLE => "Music",
        *pw::keys::NODE_LATENCY => PW_CAPTURE_LATENCY,
    };
    if PW_MONITOR_SINK {
        props.insert(*pw::keys::STREAM_CAPTURE_SINK, "true");
    }

    let stream = pw::stream::StreamRc::new(core.clone(), "rwm-sound-bar", props)?;
    let control_stream = stream.clone();
    let _control = commands.attach(mainloop.loop_(), move |active| {
        let _ = control_stream.set_active(active);
    });
    let _listener = stream
        .add_local_listener_with_user_data(State {
            format: AudioInfoRaw::default(),
            level,
        })
        .param_changed(|_, state, id, param| {
            let Some(param) = param else {
                return;
            };
            if id != ParamType::Format.as_raw() {
                return;
            }
            let Ok((media_type, media_subtype)) = format_utils::parse_format(param) else {
                return;
            };
            if media_type != MediaType::Audio || media_subtype != MediaSubtype::Raw {
                return;
            }
            let _ = state.format.parse(param);
        })
        .process(|stream, state| {
            let Some(mut buffer) = stream.dequeue_buffer() else {
                return;
            };
            // A buffer can still arrive just before deactivation takes effect.
            if state.level.paused.load(Ordering::Relaxed) {
                return;
            }
            let datas = buffer.datas_mut();
            let channels = state.format.channels() as usize;
            if datas.is_empty() || channels == 0 {
                return;
            }
            let data = &mut datas[0];
            let size = data.chunk().size() as usize;
            let Some(samples) = data.data() else {
                return;
            };
            let count = (size / mem::size_of::<f32>()).min(samples.len() / mem::size_of::<f32>());
            let frames = count / channels;
            if frames == 0 {
                return;
            }

            // Compute directly from the interleaved F32LE bytes, with no
            // temporary Vec allocation in the RT callback. Each side is
            // measured separately so a right-only source cannot grow the left
            // padding (and vice versa).
            let bytes = &samples[..frames * channels * mem::size_of::<f32>()];
            let (left_ch, right_ch) = stereo_channels(&state.format);
            let (left_rms, left_peak) =
                crate::simd::rms_peak_f32le_channel(bytes, frames, channels, left_ch);
            let (right_rms, right_peak) =
                crate::simd::rms_peak_f32le_channel(bytes, frames, channels, right_ch);
            state
                .level
                .left_rms
                .store(left_rms.to_bits(), Ordering::Relaxed);
            state
                .level
                .left_peak
                .store(left_peak.to_bits(), Ordering::Relaxed);
            state
                .level
                .right_rms
                .store(right_rms.to_bits(), Ordering::Relaxed);
            state
                .level
                .right_peak
                .store(right_peak.to_bits(), Ordering::Relaxed);
        })
        .register()?;

    let mut info = AudioInfoRaw::new();
    info.set_format(AudioFormat::F32LE);
    let obj = Object {
        type_: SpaTypes::ObjectParamFormat.as_raw(),
        id: ParamType::EnumFormat.as_raw(),
        properties: info.into(),
    };
    let values: Vec<u8> = PodSerializer::serialize(Cursor::new(Vec::new()), &Value::Object(obj))?
        .0
        .into_inner();
    let mut params = [Pod::from_bytes(&values).ok_or("invalid format pod")?];

    stream.connect(
        spa::utils::Direction::Input,
        None,
        pw::stream::StreamFlags::AUTOCONNECT
            | pw::stream::StreamFlags::MAP_BUFFERS
            | pw::stream::StreamFlags::RT_PROCESS,
        &mut params,
    )?;

    mainloop.run();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mono_drives_both_sides() {
        let mut format = AudioInfoRaw::default();
        format.set_channels(1);
        assert_eq!(stereo_channels(&format), (0, 0));
    }

    #[test]
    fn unpositioned_stereo_uses_the_first_two_channels() {
        let mut format = AudioInfoRaw::default();
        format.set_channels(2);
        assert_eq!(stereo_channels(&format), (0, 1));
    }

    #[test]
    fn positioned_surround_uses_front_left_and_front_right() {
        let mut format = AudioInfoRaw::default();
        format.set_channels(6);
        let mut positions = format.position();
        positions[0] = spa::sys::SPA_AUDIO_CHANNEL_FC;
        positions[1] = spa::sys::SPA_AUDIO_CHANNEL_FL;
        positions[2] = spa::sys::SPA_AUDIO_CHANNEL_FR;
        format.set_position(positions);
        assert_eq!(stereo_channels(&format), (1, 2));
    }
}
