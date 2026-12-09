mod audio;
mod cli;
mod common;
mod live;
#[cfg(windows)]
mod desktop;
mod preview;
mod settings;
mod shot;

fn main() {
    let args = match cli::parse(std::env::args().skip(1)) {
        Ok(a) => a,
        Err(e) => {
            eprintln!("error: {e}\n\n{}", cli::USAGE);
            std::process::exit(2);
        }
    };
    if args.help {
        print!("{}", cli::USAGE);
        return;
    }
    let result = if args.settings {
        open_settings(args.config.as_deref())
    } else if args.list_audio {
        audio::print_devices();
        Ok(())
    } else if args.audio_test {
        let cfg_path = args.config.clone().or_else(common::default_config_path);
        let (cfg, _) = common::load_config(cfg_path.as_deref());
        audio::meter(&cfg, args.seconds.unwrap_or(10))
    } else if let Some(q) = args.search.clone() {
        search(&q, args.config.as_deref())
    } else if let Some(out) = args.screenshot.clone() {
        shot::run(&args, &out)
    } else if args.preview {
        preview::run(args)
    } else if args.desktop {
        #[cfg(windows)]
        {
            desktop::run(args)
        }
        #[cfg(not(windows))]
        {
            Err("--desktop is Windows only for now; use --preview".to_string())
        }
    } else {
        Err("pass --preview or --desktop".into())
    };
    if let Err(e) = result {
        eprintln!("error: {e}");
        std::process::exit(1);
    }
}

/// `--search NAME`: lists what the place search finds, so the user can pick a good `query`.
fn search(query: &str, config: Option<&std::path::Path>) -> Result<(), String> {
    let cfg_path = config.map(|p| p.to_path_buf()).or_else(common::default_config_path);
    let (cfg, _) = common::load_config(cfg_path.as_deref());
    let places = live::search_places(query, &cfg.location.language)?;
    if places.is_empty() {
        println!("nothing found for `{query}`");
    }
    for p in places {
        println!("{}  ({:.3}, {:.3})  {}", p.label(), p.latitude, p.longitude, p.timezone);
    }
    Ok(())
}

/// `--settings`: serves the settings page and opens it in the browser (the wallpaper's tray
/// menu does the same); stops with Ctrl+C.
fn open_settings(config: Option<&std::path::Path>) -> Result<(), String> {
    let path = config.map(|p| p.to_path_buf()).or_else(common::default_config_path).ok_or("no config location")?;
    let server = settings::start(path).ok_or("cannot start the settings server")?;
    println!("settings page: {}\n(Ctrl+C to stop)", server.url);
    #[cfg(windows)]
    if std::env::var_os("HV_NO_BROWSER").is_none() {
        hillview_platform::win::system::open_path(&server.url);
    }
    loop {
        std::thread::sleep(std::time::Duration::from_secs(3600));
    }
}
