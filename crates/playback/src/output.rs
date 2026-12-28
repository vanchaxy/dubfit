//! Output backends for the engine. Both pull from the shared transport:
//! the mix for `[pos, pos+n)` is rendered and the position advances by
//! what was consumed, so the device is the master clock.

use super::Shared;

/// Renders `frames` device frames (stereo interleaved into `out`, which has
/// `channels` per frame) at `dev_rate`, resampling linearly from the mixer
/// rate, and advances the transport.
fn fill(shared: &Shared, out: &mut [f32], channels: usize, dev_rate: u32, latency: f64) {
    out.fill(0.0);
    let channels = channels.max(1);
    let frames = out.len() / channels;
    let (mixer, pos, playing) = {
        let t = shared.lock().unwrap_or_else(|e| e.into_inner());
        (t.mixer.clone(), t.pos, t.playing)
    };
    let (Some(m), true) = (mixer, playing) else {
        return;
    };
    let ratio = m.rate() as f64 / dev_rate.max(1) as f64;
    let src_n = (frames as f64 * ratio).ceil() as usize + 2;
    let start = pos.floor() as i64;
    let frac0 = pos - start as f64;
    let src = m.mix(start, src_n);
    let mut peak = [0f32; 2];
    for (f, o) in out.chunks_exact_mut(channels).enumerate() {
        let x = frac0 + f as f64 * ratio;
        let i = x.floor() as usize;
        let w = (x - i as f64) as f32;
        let at = |k: usize, c: usize| src.get(k * 2 + c).copied().unwrap_or(0.0);
        let l = at(i, 0) * (1.0 - w) + at(i + 1, 0) * w;
        let r = at(i, 1) * (1.0 - w) + at(i + 1, 1) * w;
        peak[0] = peak[0].max(l.abs());
        peak[1] = peak[1].max(r.abs());
        match channels {
            1 => o[0] = 0.5 * (l + r),
            _ => {
                o[0] = l;
                o[1] = r;
            }
        }
    }
    let mut t = shared.lock().unwrap_or_else(|e| e.into_inner());
    t.latency = latency;
    // Peak meters with a ~1.5 s fall (per callback).
    let fall = (-(frames as f32 / dev_rate.max(1) as f32) / 0.5).exp();
    for (m, p) in t.meters.iter_mut().zip(peak) {
        *m = p.max(*m * fall);
    }
    // A seek during the callback wins.
    if (t.pos - pos).abs() < 1e-9 {
        t.advance(frames as f64 * ratio);
    }
}

#[cfg(feature = "cpal")]
mod device {
    use super::{Shared, fill};
    use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};

    pub struct Device {
        _stream: cpal::Stream,
        pub desc: String,
        pub name: String,
        /// The device's output channels (1 = mono).
        pub channels: usize,
    }

    /// Time from this callback until its samples are heard.
    fn latency_of(info: &cpal::OutputCallbackInfo) -> f64 {
        let ts = info.timestamp();
        ts.playback.duration_since(ts.callback).as_secs_f64()
    }

    fn name_of(d: &cpal::Device) -> String {
        d.description()
            .map(|d| d.to_string())
            .unwrap_or_else(|_| "unnamed device".into())
    }

    /// Output device names of the default host.
    pub fn names() -> Vec<String> {
        cpal::default_host()
            .output_devices()
            .map(|it| it.map(|d| name_of(&d)).collect())
            .unwrap_or_default()
    }

    /// Opens `name` (the default device when `None` or not found).
    pub fn open(shared: Shared, name: Option<&str>) -> Result<Device, String> {
        let host = cpal::default_host();
        let named = name.and_then(|n| host.output_devices().ok()?.find(|d| name_of(d) == n));
        let dev = named
            .or_else(|| host.default_output_device())
            .ok_or_else(|| "no default output device".to_string())?;
        let def = dev.default_output_config().map_err(|e| e.to_string())?;
        // Prefer 48 kHz (the preview PCM rate) when the device offers it.
        let want = 48_000;
        let cfg = dev
            .supported_output_configs()
            .ok()
            .and_then(|mut it| {
                it.find(|c| {
                    c.sample_format() == cpal::SampleFormat::F32
                        && c.channels() >= 2
                        && c.min_sample_rate() <= want
                        && c.max_sample_rate() >= want
                })
            })
            .map(|c| c.with_sample_rate(want))
            .unwrap_or(def);
        let rate = cfg.sample_rate();
        let channels = cfg.channels() as usize;
        let format = cfg.sample_format();
        // A short device buffer keeps seeks and A/B switches responsive
        // (PulseAudio otherwise buffers ~2 s).
        let fixed = match cfg.buffer_size() {
            cpal::SupportedBufferSize::Range { min, max } => {
                Some(cpal::BufferSize::Fixed(2048.clamp(*min, *max)))
            }
            cpal::SupportedBufferSize::Unknown => None,
        };
        let mut sc: cpal::StreamConfig = cfg.into();
        if let Some(b) = fixed {
            sc.buffer_size = b;
        }
        let err = |e| tracing::warn!(target: "playback", "audio stream error: {e}");
        let stream = match format {
            cpal::SampleFormat::F32 => dev.build_output_stream(
                sc,
                move |d: &mut [f32], info: &cpal::OutputCallbackInfo| {
                    fill(&shared, d, channels, rate, latency_of(info))
                },
                err,
                None,
            ),
            cpal::SampleFormat::I16 => {
                let mut buf = Vec::new();
                dev.build_output_stream(
                    sc,
                    move |d: &mut [i16], info: &cpal::OutputCallbackInfo| {
                        buf.resize(d.len(), 0.0);
                        fill(&shared, &mut buf, channels, rate, latency_of(info));
                        for (o, x) in d.iter_mut().zip(&buf) {
                            *o = (x.clamp(-1.0, 1.0) * 32767.0) as i16;
                        }
                    },
                    err,
                    None,
                )
            }
            f => return Err(format!("unsupported sample format {f:?}")),
        }
        .map_err(|e| e.to_string())?;
        stream.play().map_err(|e| e.to_string())?;
        let name = name_of(&dev);
        Ok(Device {
            name: name.clone(),
            channels,
            _stream: stream,
            desc: format!(
                "cpal {}: {name}, {rate} Hz, {channels} ch",
                host.id().name()
            ),
        })
    }
}

/// The silent output: a thread that consumes samples at the wall-clock rate.
pub struct NullClock {
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

impl NullClock {
    /// A clock that never runs (a placeholder while switching devices).
    pub fn idle() -> Self {
        Self {
            stop: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true)),
        }
    }

    fn start(shared: Shared) -> Self {
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let s = stop.clone();
        let _ = std::thread::Builder::new()
            .name("audio: silent clock".into())
            .spawn(move || {
                let rate = 48_000u32;
                let mut buf = vec![0f32; 2 * 480];
                let mut last = std::time::Instant::now();
                let mut owed = 0f64;
                while !s.load(std::sync::atomic::Ordering::Relaxed) {
                    std::thread::sleep(std::time::Duration::from_millis(10));
                    let now = std::time::Instant::now();
                    owed += now.duration_since(last).as_secs_f64() * rate as f64;
                    last = now;
                    while owed >= 480.0 {
                        fill(&shared, &mut buf, 2, rate, 0.0);
                        owed -= 480.0;
                    }
                }
            });
        Self { stop }
    }
}

impl Drop for NullClock {
    fn drop(&mut self) {
        self.stop.store(true, std::sync::atomic::Ordering::Relaxed);
    }
}

pub enum Output {
    #[cfg(feature = "cpal")]
    Device(device::Device),
    Null(
        #[allow(dead_code, reason = "held for its Drop, which stops the clock thread")] NullClock,
        String,
    ),
}

/// Output device names (empty without cpal).
pub fn device_names() -> Vec<String> {
    #[cfg(feature = "cpal")]
    {
        device::names()
    }
    #[cfg(not(feature = "cpal"))]
    {
        Vec::new()
    }
}

impl Output {
    /// Opens the named device (the default one for `None`), else the
    /// silent clock with the reason.
    pub fn open(shared: Shared, name: Option<&str>) -> Self {
        let why = if std::env::var_os("DUBFIT_NO_AUDIO").is_some() {
            "DUBFIT_NO_AUDIO is set".to_string()
        } else {
            #[cfg(feature = "cpal")]
            match device::open(shared.clone(), name) {
                Ok(d) => return Output::Device(d),
                Err(e) => e,
            }
            #[cfg(not(feature = "cpal"))]
            {
                let _ = name;
                "built without the cpal feature".to_string()
            }
        };
        Output::Null(NullClock::start(shared), why)
    }

    pub fn has_device(&self) -> bool {
        !matches!(self, Output::Null(..))
    }

    /// The device's name (`None` for the silent clock).
    pub fn name(&self) -> Option<String> {
        match self {
            #[cfg(feature = "cpal")]
            Output::Device(d) => Some(d.name.clone()),
            Output::Null(..) => None,
        }
    }

    /// The output's channel count (the silent clock counts as stereo).
    pub fn channels(&self) -> usize {
        match self {
            #[cfg(feature = "cpal")]
            Output::Device(d) => d.channels,
            Output::Null(..) => 2,
        }
    }

    pub fn describe(&self) -> String {
        match self {
            #[cfg(feature = "cpal")]
            Output::Device(d) => d.desc.clone(),
            Output::Null(_, why) => format!("silent clock (no sound: {why})"),
        }
    }
}
