//! Audio analysis (PLAN §6.1): mono samples in, three smoothed 0..1 band levels out.
//! No capture here (that is the app's job), so it is testable with synthetic signals.
//!
//! 2048-sample Hann frames, half overlap, `realfft`. Bands: low 30-200 Hz, mid 0.2-2 kHz,
//! high 2-10 kHz. Each band has an attack/release envelope and its own automatic gain (the
//! recent peak), so the reaction is about the same whatever the volume. Silence for a while
//! turns `active` off and lets the levels fade to 0.

use realfft::{num_complex::Complex, RealFftPlanner, RealToComplex};
use std::sync::Arc;

const FRAME: usize = 2048;
const HOP: usize = 1024;
/// Envelope times (seconds).
const ATTACK: f32 = 0.040;
const RELEASE: f32 = 0.450;
/// The gain follows the recent peak and forgets it over this long.
const GAIN_MEMORY: f32 = 8.0;
/// Below this band energy there is nothing to normalise (noise floor).
const GAIN_FLOOR: f32 = 2e-4;
/// Frame RMS below this is silence; after `IDLE_AFTER` seconds of it the analyser goes idle.
const SILENCE_RMS: f32 = 3e-4;
const IDLE_AFTER: f32 = 1.5;
/// Band weights before the shared normalisation (low, mid, high).
const TILT: [f32; 3] = [1.0, 2.0, 4.0];

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct AudioLevels {
    pub low: f32,
    pub mid: f32,
    pub high: f32,
    /// False after a while of silence (nothing is playing).
    pub active: bool,
}

pub struct Analyzer {
    fft: Arc<dyn RealToComplex<f32>>,
    window: Vec<f32>,
    pending: Vec<f32>,
    bins: [(usize, usize); 3],
    hop_secs: f32,
    env: [f32; 3],
    /// One gain for all bands, so their proportions survive (a bass tone must not light the highs).
    gain: f32,
    quiet: f32,
    pub levels: AudioLevels,
}

impl Analyzer {
    pub fn new(sample_rate: u32) -> Analyzer {
        let sr = sample_rate.max(8000) as f32;
        let fft = RealFftPlanner::<f32>::new().plan_fft_forward(FRAME);
        let window = (0..FRAME).map(|i| 0.5 - 0.5 * (std::f32::consts::TAU * i as f32 / FRAME as f32).cos()).collect();
        let bin = |hz: f32| ((hz * FRAME as f32 / sr).round() as usize).clamp(1, FRAME / 2);
        let nyq = sr / 2.0 - 1.0;
        let bins = [(bin(30.0), bin(200.0)), (bin(200.0), bin(2000.0)), (bin(2000.0), bin(10000.0_f32.min(nyq)))];
        Analyzer {
            fft,
            window,
            pending: Vec::with_capacity(FRAME * 2),
            bins,
            hop_secs: HOP as f32 / sr,
            env: [0.0; 3],
            gain: GAIN_FLOOR,
            quiet: 0.0,
            levels: AudioLevels::default(),
        }
    }

    /// Feeds mono samples (any chunk size).
    pub fn push(&mut self, mono: &[f32]) {
        self.pending.extend_from_slice(mono);
        while self.pending.len() >= FRAME {
            let frame: Vec<f32> = self.pending[..FRAME].to_vec();
            self.process(&frame);
            self.pending.drain(..HOP);
        }
    }

    fn process(&mut self, frame: &[f32]) {
        let rms = (frame.iter().map(|x| x * x).sum::<f32>() / FRAME as f32).sqrt();
        let mut input: Vec<f32> = frame.iter().zip(&self.window).map(|(x, w)| x * w).collect();
        let mut spec = vec![Complex::new(0.0, 0.0); FRAME / 2 + 1];
        let _ = self.fft.process(&mut input, &mut spec);

        let dt = self.hop_secs;
        let silent = rms < SILENCE_RMS;
        self.quiet = if silent { self.quiet + dt } else { 0.0 };
        let idle = self.quiet > IDLE_AFTER;
        let (att, rel) = (1.0 - (-dt / ATTACK).exp(), 1.0 - (-dt / RELEASE).exp());
        let forget = (-dt / GAIN_MEMORY).exp();
        let mut out = [0.0f32; 3];
        let mut peak = 0.0f32;
        for b in 0..3 {
            let (lo, hi) = self.bins[b];
            let hi = hi.max(lo + 1);
            // RMS of the band, scaled so a full-scale sine reads about 1.
            let e = (spec[lo..hi].iter().map(|c| c.norm_sqr()).sum::<f32>() / (hi - lo) as f32).sqrt() * 4.0 / FRAME as f32;
            // Music tilts toward the bass: lift the upper bands so they can reach the same level.
            let x = if idle { 0.0 } else { e * TILT[b] };
            let k = if x > self.env[b] { att } else { rel };
            self.env[b] += (x - self.env[b]) * k;
            peak = peak.max(self.env[b]);
        }
        self.gain = (self.gain * forget).max(peak).max(GAIN_FLOOR);
        for b in 0..3 {
            out[b] = (self.env[b] / self.gain).clamp(0.0, 1.0).powf(0.6);
        }
        self.levels = AudioLevels { low: out[0], mid: out[1], high: out[2], active: !idle };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(hz: f32, amp: f32, secs: f32, sr: u32) -> Vec<f32> {
        (0..(secs * sr as f32) as usize).map(|i| amp * (std::f32::consts::TAU * hz * i as f32 / sr as f32).sin()).collect()
    }

    fn run(a: &mut Analyzer, s: &[f32]) {
        for c in s.chunks(480) {
            a.push(c);
        }
    }

    #[test]
    fn each_tone_lights_its_own_band() {
        let sr = 48000;
        let mut a = Analyzer::new(sr);
        run(&mut a, &tone(90.0, 0.3, 2.0, sr));
        let l = a.levels;
        assert!(l.active && l.low > 0.8 && l.mid < 0.25 && l.high < 0.15, "{l:?}");
        let mut a = Analyzer::new(sr);
        run(&mut a, &tone(800.0, 0.3, 2.0, sr));
        assert!(a.levels.mid > 0.8 && a.levels.low < 0.25 && a.levels.high < 0.15, "{:?}", a.levels);
        let mut a = Analyzer::new(sr);
        run(&mut a, &tone(5000.0, 0.3, 2.0, sr));
        assert!(a.levels.high > 0.8 && a.levels.low < 0.15 && a.levels.mid < 0.15, "{:?}", a.levels);
    }

    #[test]
    fn the_reaction_is_about_the_same_at_any_volume() {
        let sr = 44100;
        // A beat: bursts of bass with gaps, loud, then 20 dB quieter.
        let beat = |amp: f32| {
            let mut v = Vec::new();
            for _ in 0..8 {
                v.extend(tone(70.0, amp, 0.12, sr));
                v.extend(vec![0.0; (0.38 * sr as f32) as usize]);
            }
            v
        };
        let peak = |amp: f32, lead_in: f32| {
            let mut a = Analyzer::new(sr);
            run(&mut a, &beat(lead_in)); // settle the gain at some other volume first
            let mut best = 0.0f32;
            for c in beat(amp).chunks(480) {
                a.push(c);
                best = best.max(a.levels.low);
            }
            best
        };
        let loud = peak(0.5, 0.5);
        // After a long quiet passage the gain has adapted to the new volume.
        let mut a = Analyzer::new(sr);
        run(&mut a, &beat(0.5));
        run(&mut a, &beat(0.05));
        run(&mut a, &beat(0.05));
        run(&mut a, &beat(0.05));
        run(&mut a, &beat(0.05));
        let mut best = 0.0f32;
        for c in beat(0.05).chunks(480) {
            a.push(c);
            best = best.max(a.levels.low);
        }
        assert!(loud > 0.8, "{loud}");
        assert!(best > 0.65, "quiet but adapted: {best}");
        let _ = peak;
    }

    #[test]
    fn silence_goes_idle_and_fades_out() {
        let sr = 48000;
        let mut a = Analyzer::new(sr);
        run(&mut a, &tone(90.0, 0.3, 1.0, sr));
        assert!(a.levels.active && a.levels.low > 0.5);
        let before = a.levels.low;
        run(&mut a, &vec![0.0; sr as usize / 2]);
        assert!(a.levels.low < before * 0.8, "decaying: {before} -> {}", a.levels.low);
        run(&mut a, &vec![0.0; sr as usize * 3]);
        assert!(!a.levels.active);
        assert!(a.levels.low < 0.05 && a.levels.mid < 0.05 && a.levels.high < 0.05, "{:?}", a.levels);
        // And it wakes up again.
        run(&mut a, &tone(90.0, 0.3, 1.0, sr));
        assert!(a.levels.active && a.levels.low > 0.5);
    }

    #[test]
    fn noise_floor_does_not_get_amplified() {
        let sr = 48000;
        let mut a = Analyzer::new(sr);
        // A hiss at -80 dBFS is silence, not music.
        let hiss: Vec<f32> = (0..sr as usize * 4).map(|i| 1e-4 * ((i * 7919 % 211) as f32 / 211.0 - 0.5)).collect();
        run(&mut a, &hiss);
        assert!(!a.levels.active && a.levels.low < 0.05 && a.levels.high < 0.05, "{:?}", a.levels);
    }
}
