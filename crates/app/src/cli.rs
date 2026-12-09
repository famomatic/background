use std::path::PathBuf;

#[derive(Debug, Default, PartialEq)]
pub struct Args {
    pub preview: bool,
    pub desktop: bool,
    pub seconds: Option<u32>,
    pub at: Option<String>,
    pub layout: Option<PathBuf>,
    pub config: Option<PathBuf>,
    pub shader_dir: Option<PathBuf>,
    pub screenshot: Option<PathBuf>,
    pub size: Option<(u32, u32)>,
    pub search: Option<String>,
    pub weather: Option<String>,
    pub audio: Option<String>,
    pub list_audio: bool,
    pub settings: bool,
    pub audio_test: bool,
    pub help: bool,
}

pub const USAGE: &str = "\
hillview --preview [--layout FILE] [--config FILE] [--shader-dir DIR]
         [--screenshot OUT.png [--size WxH]]
hillview --desktop [--seconds N]
hillview --search NAME
hillview --settings
hillview --list-audio | --audio-test [--seconds N]

  --preview        run in an ordinary window
  --desktop        Windows only: one wgpu window per monitor behind the desktop icons (P0 spike)
  --seconds N      --desktop: stop after N seconds (default 20, 0 = until killed);
                   --screenshot: real seconds the clouds have drifted (default 0)
  --weather NAME   clear | cloudy | fog | rain | snow | storm: use this weather (no network)
  --audio VALUE    demo | LOW,MID,HIGH (e.g. 0.9,0.5,0.2): fake audio levels instead of the system sound
  --settings       open the settings page in the browser (place search, weather, audio, display)
  --list-audio     list the output devices whose sound can be followed ([audio] device = \"name\")
  --audio-test     show the audio levels as bars for --seconds N (default 10)
  --search NAME    list matching places (Open-Meteo) and exit
  --at TIME        start at this local time, e.g. 2026-12-05T17:20:00 (config time zone)
  --layout FILE    virtual monitor layout (default: layouts/single.toml)
  --config FILE    config.toml (default: the per-user config folder)
  --shader-dir DIR load WGSL from here and reload on change (default: ./shaders if present)
  --screenshot OUT render one frame offscreen to a PNG and exit (no display needed)
  --size WxH       window / screenshot size (default 1600x600)

keys: [ ] speed down/up   Home real time   Esc quit
";

pub fn parse<I: IntoIterator<Item = String>>(it: I) -> Result<Args, String> {
    let mut a = Args::default();
    let mut it = it.into_iter();
    let value = |it: &mut dyn Iterator<Item = String>, flag: &str| it.next().ok_or_else(|| format!("{flag} needs a value"));
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--preview" => a.preview = true,
            "--desktop" => a.desktop = true,
            "--weather" => a.weather = Some(value(&mut it, &arg)?),
            "--audio" => a.audio = Some(value(&mut it, &arg)?),
            "--settings" => a.settings = true,
            "--list-audio" => a.list_audio = true,
            "--audio-test" => a.audio_test = true,
            "--search" => a.search = Some(value(&mut it, &arg)?),
            "--at" => a.at = Some(value(&mut it, &arg)?),
            "--seconds" => a.seconds = Some(value(&mut it, &arg)?.parse().map_err(|_| "bad --seconds")?),
            "--layout" => a.layout = Some(value(&mut it, &arg)?.into()),
            "--config" => a.config = Some(value(&mut it, &arg)?.into()),
            "--shader-dir" => a.shader_dir = Some(value(&mut it, &arg)?.into()),
            "--screenshot" => a.screenshot = Some(value(&mut it, &arg)?.into()),
            "--size" => {
                let v = value(&mut it, &arg)?;
                let (w, h) = v.split_once('x').ok_or("--size must look like 1600x600")?;
                let (w, h): (u32, u32) = (w.parse().map_err(|_| "bad width")?, h.parse().map_err(|_| "bad height")?);
                if w == 0 || h == 0 || w > 16384 || h > 16384 {
                    return Err("--size out of range".into());
                }
                a.size = Some((w, h));
            }
            "-h" | "--help" => a.help = true,
            other => return Err(format!("unknown argument `{other}`")),
        }
    }
    Ok(a)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(s: &str) -> Result<Args, String> {
        parse(s.split_whitespace().map(String::from))
    }

    #[test]
    fn parses_the_documented_forms() {
        let a = p("--preview --layout layouts/two-far.toml --size 800x300 --screenshot out.png").unwrap();
        assert!(a.preview);
        assert_eq!(a.layout.unwrap().to_str(), Some("layouts/two-far.toml"));
        assert_eq!(a.size, Some((800, 300)));
        assert_eq!(a.screenshot.unwrap().to_str(), Some("out.png"));
    }

    #[test]
    fn rejects_bad_input() {
        assert!(p("--bogus").is_err());
        assert!(p("--layout").is_err());
        assert!(p("--size 10").is_err());
        assert!(p("--size 0x10").is_err());
        assert!(p("--size 99999x10").is_err());
    }
}
