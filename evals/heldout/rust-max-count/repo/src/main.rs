use finder::{args, search, settings};
use std::process::ExitCode;

fn main() -> ExitCode {
    match run() {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::from(1),
        Err(message) => {
            eprintln!("finder: {message}");
            ExitCode::from(2)
        }
    }
}

fn run() -> Result<bool, String> {
    let argv: Vec<String> = std::env::args().skip(1).collect();
    if argv.iter().any(|a| a == "--help") {
        print!("{}", args::HELP);
        return Ok(true);
    }
    let args = args::parse(&argv)?;
    let settings = settings::resolve(&args.given, &|name| std::env::var(name).ok())?;
    let mut found = false;
    for path in &args.files {
        let text = std::fs::read_to_string(path).map_err(|e| format!("{path}: {e}"))?;
        let prefix = if args.files.len() > 1 { format!("{path}:") } else { String::new() };
        let result = search::search(&text, &args.text, &settings);
        found |= result.matches > 0;
        if settings.count {
            println!("{prefix}{}", result.matches);
        } else {
            for line in &result.lines {
                println!("{prefix}{line}");
            }
        }
    }
    Ok(found)
}
