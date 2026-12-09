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
            None if cfg.audio.enabled => Ok(start(&cfg.audio.device).map_or(Source::Off, Source::Live)),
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
pub fn start(device: &str) -> Option<Shared> {
    #[cfg(windows)]
    {
        let shared = Shared::default();
        let s = shared.clone();
        let wanted = device.trim().to_string();
        std::thread::Builder::new().name("audio".into()).spawn(move || capture_loop(s, wanted)).ok()?;
        Some(shared)
    }
    #[cfg(not(windows))]
    {
        let _ = device;
        None
    }
}

/// The output devices whose sound can be followed: (name, id, is the default).
#[cfg(windows)]
pub fn list_devices() -> Vec<(String, String, bool)> {
    use cpal::traits::{DeviceTrait, HostTrait};
    let host = cpal::default_host();
    let default = host.default_output_device().and_then(|d| d.id().ok()).map(|i| i.to_string());
    host.output_devices()
        .map(|it| {
            it.filter_map(|d| {
                let id = d.id().ok()?.to_string();
                let name = d.description().map(|x| x.name().to_string()).unwrap_or_else(|_| id.clone());
                let is_default = default.as_deref() == Some(id.as_str());
                Some((name, id, is_default))
            })
            .collect()
        })
        .unwrap_or_default()
}

#[cfg(not(windows))]
pub fn list_devices() -> Vec<(String, String, bool)> {
    Vec::new()
}

/// `--list-audio`.
pub fn print_devices() {
    let list = list_devices();
    if list.is_empty() {
        println!("no output devices found (audio capture is Windows only for now)");
    }
    for (name, _id, default) in list {
        println!("{}{name}", if default { "* " } else { "  " });
    }
    println!("\n* = default. Put part of a name in config.toml:  [audio] device = \"Speakers\"");
}

/// `--audio-test`: shows the three levels as bars for a while, so the capture can be checked
/// without the wallpaper.
pub fn meter(cfg: &hillview_core::config::Config, seconds: u32) -> Result<(), String> {
    let shared = start(&cfg.audio.device).ok_or("audio capture is not available here")?;
    let bar = |v: f32| {
        let n = (v.clamp(0.0, 1.0) * 24.0).round() as usize;
        format!("{}{}", "#".repeat(n), ".".repeat(24 - n))
    };
    let t0 = std::time::Instant::now();
    while t0.elapsed().as_secs() < seconds as u64 {
        let l = shared.get();
        println!("{}  low {}  mid {}  high {}", if l.active { "playing" } else { "silent " }, bar(l.low), bar(l.mid), bar(l.high));
        std::thread::sleep(std::time::Duration::from_millis(250));
    }
    Ok(())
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
fn capture_loop(shared: Shared, wanted: String) {
    use cpal::traits::DeviceTrait;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::Duration;

    let device_id = |d: &cpal::Device| d.id().map(|i| i.to_string()).unwrap_or_default();
    let mut warned = false;
    let mut warned_missing = false;
    loop {
        let host = cpal::default_host();
        let Some(device) = pick_device(&host, &wanted, &mut warned_missing) else {
            shared.set(AudioLevels::default());
            std::thread::sleep(Duration::from_secs(5));
            continue;
        };
        let id = device_id(&device);
        let failed = Arc::new(AtomicBool::new(false));
        // Some devices (virtual surround, 7.1) refuse their own default format in loopback: try the
        // default, then every other supported format, until one opens.
        let stream = (|| -> Result<cpal::Stream, String> {
            let mut configs: Vec<cpal::SupportedStreamConfig> = Vec::new();
            if let Ok(c) = device.default_output_config() {
                configs.push(c);
            }
            if let Ok(all) = device.supported_output_configs() {
                for r in all {
                    configs.push(r.with_max_sample_rate());
                }
            }
            let mut errors: Vec<String> = Vec::new();
            for cfg in configs {
                let what = format!("{}ch {}Hz {:?}", cfg.channels(), cfg.sample_rate(), cfg.sample_format());
                match open_stream(&device, cfg, &shared, &failed) {
                    Ok(s) => return Ok(s),
                    Err(e) => {
                        let e = format!("{what}: {e}");
                        if !errors.contains(&e) {
                            errors.push(e);
                        }
                    }
                }
            }
            Err(match errors.first() {
                None => "no usable format".to_string(),
                Some(first) => {
                    let mut m = first.clone();
                    if first.contains("-2004287478") {
                        m.push_str(" - the device is in use by something else (exclusive mode?)");
                    }
                    if errors.len() > 1 {
                        m.push_str(&format!(" (+{} other formats failed too)", errors.len() - 1));
                    }
                    m
                }
            })
        })();
        match stream {
            Ok(stream) => {
                eprintln!("audio: listening to {}", device.description().map(|d| d.name().to_string()).unwrap_or(id.clone()));
                warned = false;
                // Stay until the stream breaks or the default device changes.
                loop {
                    std::thread::sleep(Duration::from_secs(2));
                    let same = pick_device(&cpal::default_host(), &wanted, &mut true).is_some_and(|d| device_id(&d) == id);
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

/// The device to follow: the one whose name contains `wanted` (case-insensitive), or the default
/// output device when `wanted` is empty or nothing matches (said once through `warned`).
#[cfg(windows)]
fn pick_device(host: &cpal::Host, wanted: &str, warned: &mut bool) -> Option<cpal::Device> {
    use cpal::traits::{DeviceTrait, HostTrait};
    if !wanted.is_empty() {
        let w = wanted.to_lowercase();
        let found = host.output_devices().ok()?.find(|d| {
            d.description().is_ok_and(|x| x.name().to_lowercase().contains(&w)) || d.id().is_ok_and(|i| i.to_string().to_lowercase().contains(&w))
        });
        if found.is_some() {
            return found;
        }
        if !*warned {
            eprintln!("audio: no output device matches `{wanted}` (see --list-audio); using the default one");
            *warned = true;
        }
    }
    host.default_output_device()
}

#[cfg(windows)]
fn open_stream(
    device: &cpal::Device,
    cfg: cpal::SupportedStreamConfig,
    shared: &Shared,
    failed: &Arc<std::sync::atomic::AtomicBool>,
) -> Result<cpal::Stream, String> {
    use cpal::traits::{DeviceTrait, StreamTrait};
    use hillview_core::audio::Analyzer;
    use std::sync::atomic::Ordering;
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
    let mut glitches = 0u32;
    let on_err = move |e: cpal::Error| {
        let text = e.to_string();
        // Over/underruns are momentary glitches (virtual devices throw them often): keep going,
        // mention it once. Anything else means the stream is gone: reconnect.
        if text.contains("underrun") || text.contains("overrun") {
            glitches += 1;
            if glitches == 1 {
                eprintln!("audio: buffer glitch ({text}); ignoring further ones");
            }
            return;
        }
        eprintln!("audio: stream error: {text}");
        bad.store(true, Ordering::Relaxed);
    };
    let stream = match cfg.sample_format() {
        cpal::SampleFormat::F32 => {
            device.build_input_stream::<f32, _, _>(cfg.config(), move |d, _| feed(&mut d.iter().copied()), on_err, None)
        }
        cpal::SampleFormat::I16 => {
            device.build_input_stream::<i16, _, _>(cfg.config(), move |d, _| feed(&mut d.iter().map(|s| *s as f32 / 32768.0)), on_err, None)
        }
        cpal::SampleFormat::I32 => device.build_input_stream::<i32, _, _>(
            cfg.config(),
            move |d, _| feed(&mut d.iter().map(|s| *s as f32 / 2147483648.0)),
            on_err,
            None,
        ),
        cpal::SampleFormat::F64 => {
            device.build_input_stream::<f64, _, _>(cfg.config(), move |d, _| feed(&mut d.iter().map(|s| *s as f32)), on_err, None)
        }
        other => return Err(format!("unsupported sample format {other:?}")),
    }
    .map_err(|e| e.to_string())?;
    stream.play().map_err(|e| e.to_string())?;
    Ok(stream)
}
