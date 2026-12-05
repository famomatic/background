mod cli;
mod common;
mod preview;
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
    let result = if let Some(out) = args.screenshot.clone() {
        shot::run(&args, &out)
    } else if args.preview {
        preview::run(args)
    } else {
        Err("desktop embedding is not implemented yet (P5); use --preview".into())
    };
    if let Err(e) = result {
        eprintln!("error: {e}");
        std::process::exit(1);
    }
}
