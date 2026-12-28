//! Audio playback shared by the desktop apps: the device is the **master
//! clock** (the position advances only as the device consumes samples);
//! the editor's playhead and the video follow it.
//!
//! * [`Engine`]: transport (play, pause, seek, loop, end) over any
//!   [`MixSource`], with peak meters.
//! * [`multi::LaneMixer`]: any number of lanes (decoded tracks, fitted
//!   results rendered from their edit list) with mute/solo/gain, A/B and
//!   play-together.
//!
//! Outputs: `cpal` (feature `cpal`: WASAPI on Windows) or a silent
//! wall-clock output that runs the same mixer, so the transport behaves
//! the same without a sound device.

pub mod multi;
mod output;
pub use output::device_names;

use std::sync::{Arc, Mutex};

/// What the transport plays: stereo interleaved frames at `rate()`,
/// addressed in output samples.
pub trait MixSource: Send + Sync {
    fn rate(&self) -> u32;
    /// Where playback stops (samples), if anywhere.
    fn end(&self) -> Option<i64>;
    /// Stereo frames `[pos, pos+n)`.
    fn mix(&self, pos: i64, n: usize) -> Vec<f32>;
}

/// State shared with the output callback.
pub struct Transport {
    /// Output position in samples (fractional, at the mixer rate).
    pub pos: f64,
    pub playing: bool,
    /// Loop region `[a, b)` in samples.
    pub loop_region: Option<(i64, i64)>,
    pub mixer: Option<Arc<dyn MixSource>>,
    /// Stop at this position (end of the timeline or of a played range).
    pub end: Option<i64>,
    /// Output latency (s): the device plays `pos − latency` now.
    pub latency: f64,
    /// Where playback (re)started: the heard position never goes below it.
    pub from: f64,
    /// Peak level per channel (linear, falling).
    pub meters: [f32; 2],
}

impl Transport {
    fn new() -> Self {
        Self {
            pos: 0.0,
            playing: false,
            loop_region: None,
            mixer: None,
            end: None,
            latency: 0.0,
            from: 0.0,
            meters: [0.0; 2],
        }
    }

    /// The position heard now.
    pub fn heard(&self) -> f64 {
        let rate = self.mixer.as_ref().map_or(48_000, |m| m.rate()) as f64;
        if self.playing {
            (self.pos - self.latency * rate).max(self.from)
        } else {
            self.pos
        }
    }

    /// Advances by `n` source frames, honouring the loop and the end.
    pub fn advance(&mut self, n: f64) {
        if !self.playing {
            return;
        }
        self.pos += n;
        if let Some((a, b)) = self.loop_region
            && b > a
            && self.pos >= b as f64
        {
            self.pos = a as f64 + (self.pos - b as f64) % (b - a) as f64;
        }
        if let Some(e) = self.end
            && self.pos >= e as f64
        {
            self.pos = e as f64;
            self.playing = false;
        }
    }
}

pub type Shared = Arc<Mutex<Transport>>;

pub struct Engine {
    shared: Shared,
    output: Mutex<output::Output>,
}

impl Default for Engine {
    fn default() -> Self {
        Self::new()
    }
}

impl Engine {
    pub fn new() -> Self {
        let shared = Arc::new(Mutex::new(Transport::new()));
        let output = Mutex::new(output::Output::open(shared.clone(), None));
        Self { shared, output }
    }

    fn out(&self) -> std::sync::MutexGuard<'_, output::Output> {
        self.output.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Switches the output device (`None` = the system default); the
    /// transport keeps its position.
    pub fn set_device(&self, name: Option<&str>) {
        let mut o = self.out();
        // Close the old stream first (some devices allow one stream).
        *o = output::Output::Null(output::NullClock::idle(), String::new());
        *o = output::Output::open(self.shared.clone(), name);
    }

    /// The open device's name (`None` on the silent clock).
    pub fn device_name(&self) -> Option<String> {
        self.out().name()
    }

    fn t(&self) -> std::sync::MutexGuard<'_, Transport> {
        self.shared.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Output device description ("cpal: …" or the silent clock).
    pub fn device(&self) -> String {
        self.out().describe()
    }

    /// The output's channel count (1 = a mono device: Split cannot be
    /// heard there).
    pub fn channels(&self) -> usize {
        self.out().channels()
    }

    /// Whether sound reaches a device (not the silent clock).
    pub fn has_device(&self) -> bool {
        self.out().has_device()
    }

    /// Replaces what is played, without a gap; the end follows it.
    pub fn set_source(&self, m: Option<Arc<dyn MixSource>>) {
        let mut t = self.t();
        t.end = m.as_ref().and_then(|m| m.end());
        t.mixer = m;
    }

    pub fn rate(&self) -> u32 {
        self.t().mixer.as_ref().map_or(48_000, |m| m.rate())
    }

    pub fn play(&self) {
        let mut t = self.t();
        if let (Some(e), true) = (t.end, t.mixer.is_some())
            && t.pos >= e as f64
        {
            t.pos = 0.0;
        }
        t.playing = t.mixer.is_some();
        t.from = t.pos;
    }

    /// Plays `[a, b)` once (the end is restored by the next `set_source`
    /// or `set_end`).
    pub fn play_range(&self, a: i64, b: i64) {
        {
            let mut t = self.t();
            t.pos = a.max(0) as f64;
            t.end = Some(b);
        }
        self.play();
    }

    pub fn set_end(&self, e: Option<i64>) {
        self.t().end = e;
    }

    /// Stops where it is heard (the buffered samples are dropped).
    pub fn pause(&self) {
        let mut t = self.t();
        let h = t.heard();
        t.playing = false;
        t.pos = h;
        t.meters = [0.0; 2];
    }

    pub fn toggle(&self) {
        if self.is_playing() {
            self.pause()
        } else {
            self.play()
        }
    }

    pub fn is_playing(&self) -> bool {
        self.t().playing
    }

    pub fn seek(&self, samples: i64) {
        let mut t = self.t();
        t.pos = samples.max(0) as f64;
        t.from = t.pos;
    }

    /// The master clock: what is heard now (samples).
    pub fn position(&self) -> i64 {
        self.t().heard() as i64
    }

    pub fn set_loop(&self, r: Option<(i64, i64)>) {
        self.t().loop_region = r.filter(|(a, b)| b > a);
    }

    pub fn loop_region(&self) -> Option<(i64, i64)> {
        self.t().loop_region
    }

    pub fn meters(&self) -> [f32; 2] {
        self.t().meters
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transport_loops_and_stops() {
        let mut t = Transport {
            pos: 90.0,
            playing: true,
            loop_region: Some((50, 100)),
            end: Some(1000),
            ..Transport::new()
        };
        t.advance(20.0);
        assert_eq!(t.pos, 60.0);
        t.loop_region = None;
        t.advance(2000.0);
        assert_eq!(t.pos, 1000.0);
        assert!(!t.playing);
        t.advance(5.0);
        assert_eq!(t.pos, 1000.0, "paused: no advance");
    }
}
