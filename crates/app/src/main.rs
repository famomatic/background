mod audio;
mod cli;
mod common;
#[cfg(windows)]
mod frameapi;
mod live;
#[cfg(windows)]
mod desktop;
mod preview;
mod settings;
mod settings_ui;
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
        settings_ui::run(args.config.clone())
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
