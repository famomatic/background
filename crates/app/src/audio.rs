//! System-audio capture (PLAN §6, §8): WASAPI loopback on the default output device through
//! `cpal`, analysed by `hillview_core::audio`. Runs on its own thread and reconnects when the
//! default device changes or the stream dies; with no audio the wallpaper simply stays calm.

use hillview_core::audio::AudioLevels;
use std::sync::{Arc, Mutex};

/// The latest levels, written by the capture thread and read by the renderer.
#[derive(Clone, Default)]
pub struct Shared(Arc<Mutex<AudioLevels>>);

impl Shared {
    pub fn get(&self) -> AudioLevels {
        self.0.lock().map(|l| *l).unwrap_or_default()
    }

    pub fn set(&self, l: AudioLevels) {
        if let Ok(mut g) = self.0.lock() {
            *g = l;
        }
    }
}

/// Where the audio levels of a frame come from.
pub enum Source {
    Off,
    Live(Shared),
    /// `--audio demo`: synthetic beat.
    Demo,
    /// `--audio 0.8,0.4,0.2`: fixed levels (screenshots).
    Fixed(AudioLevels),
}

impl Source {
    pub fn new(cfg: &hillview_core::config::Config, arg: Option<&str>) -> Result<Source, String> {
        match arg {
            Some("demo") => Ok(Source::Demo),
            Some(v) => {
                let p: Vec<f32> = v.split(',').map(|x| x.trim().parse::<f32>().map_err(|_| format!("--audio: bad number `{x}`"))).collect::<Result<_, _>>()?;
                let [l, m, h] = p[..] else { return Err("--audio takes `demo` or `LOW,MID,HIGH` (0..1 each)".into()) };
                Ok(Source::Fixed(AudioLevels { low: l, mid: m, high: h, active: true }))
            }
            None if cfg.audio.enabled => Ok(start().map_or(Source::Off, Source::Live)),
            None => Ok(Source::Off),
        }
    }

    pub fn levels(&self, t: f64) -> AudioLevels {
        match self {
            Source::Off => AudioLevels::default(),
            Source::Live(s) => s.get(),
            Source::Demo => demo(t),
            Source::Fixed(l) => *l,
        }
    }
}

/// Starts the capture thread. `None` when the platform has no loopback capture.
pub fn start() -> Option<Shared> {
    #[cfg(windows)]
    {
        let shared = Shared::default();
        let s = shared.clone();
        std::thread::Builder::new().name("audio".into()).spawn(move || capture_loop(s)).ok()?;
        Some(shared)
    }
    #[cfg(not(windows))]
    {
        None
    }
}

/// Test signal for `--audio-demo`: a slow beat on the bass, wandering mids, sparkling highs.
pub fn demo(t: f64) -> AudioLevels {
    let beat = (t * 2.0).fract();
    let kick = (-beat * 6.0).exp() as f32;
    let mid = (0.5 + 0.5 * (t * 1.7).sin() * (t * 0.43).cos()) as f32;
    let high = ((t * 5.3).sin() * (t * 2.9).sin()).max(0.0) as f32;
    AudioLevels { low: kick, mid: mid * 0.8, high: high * 0.7, active: true }
}

#[cfg(windows)]
fn capture_loop(shared: Shared) {
    use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
    use hillview_core::audio::Analyzer;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::Duration;

    let device_id = |d: &cpal::Device| d.id().map(|i| i.to_string()).unwrap_or_default();
    let mut warned = false;
    loop {
        let host = cpal::default_host();
        let Some(device) = host.default_output_device() else {
            shared.set(AudioLevels::default());
            std::thread::sleep(Duration::from_secs(5));
            continue;
        };
        let id = device_id(&device);
        let failed = Arc::new(AtomicBool::new(false));
        let stream = (|| -> Result<cpal::Stream, String> {
            let cfg = device.default_output_config().map_err(|e| e.to_string())?;
            let (rate, channels) = (cfg.sample_rate(), cfg.channels().max(1) as usize);
            let mut analyzer = Analyzer::new(rate);
            let out = shared.clone();
            let bad = failed.clone();
            let mut mono: Vec<f32> = Vec::new();
            let mut feed = move |frames: &mut dyn Iterator<Item = f32>| {
                mono.clear();
                let mut acc = 0.0;
                let mut n = 0;
                for s in frames {
                    acc += s;
                    n += 1;
                    if n == channels {
                        mono.push(acc / channels as f32);
                        (acc, n) = (0.0, 0);
                    }
                }
                analyzer.push(&mono);
                out.set(analyzer.levels);
            };
            let on_err = move |e: cpal::Error| {
                eprintln!("audio: stream error: {e}");
                bad.store(true, Ordering::Relaxed);
            };
            let stream = match cfg.sample_format() {
                cpal::SampleFormat::F32 => device
                    .build_input_stream::<f32, _, _>(cfg.config(), move |d, _| feed(&mut d.iter().copied()), on_err, None),
                cpal::SampleFormat::I16 => device.build_input_stream::<i16, _, _>(
                    cfg.config(),
                    move |d, _| feed(&mut d.iter().map(|s| *s as f32 / 32768.0)),
                    on_err,
                    None,
                ),
                cpal::SampleFormat::I32 => device.build_input_stream::<i32, _, _>(
                    cfg.config(),
                    move |d, _| feed(&mut d.iter().map(|s| *s as f32 / 2147483648.0)),
                    on_err,
                    None,
                ),
                other => return Err(format!("unsupported sample format {other:?}")),
            }
            .map_err(|e| e.to_string())?;
            stream.play().map_err(|e| e.to_string())?;
            Ok(stream)
        })();
        match stream {
            Ok(stream) => {
                eprintln!("audio: listening to the default output device ({id})");
                warned = false;
                // Stay until the stream breaks or the default device changes.
                loop {
                    std::thread::sleep(Duration::from_secs(2));
                    let same = cpal::default_host().default_output_device().is_some_and(|d| device_id(&d) == id);
                    if failed.load(Ordering::Relaxed) || !same {
                        break;
                    }
                }
                drop(stream);
                shared.set(AudioLevels::default());
            }
            Err(e) => {
                if !warned {
                    eprintln!("audio: cannot capture ({e}); retrying quietly");
                    warned = true;
                }
                std::thread::sleep(Duration::from_secs(5));
            }
        }
    }
}
