//! The command line.

use crate::settings::Layer;

pub const HELP: &str = "\
usage: finder [OPTIONS] TEXT FILE...

  --ignore-case   upper and lower case are the same
  --count         print how many lines match, per file
  --context N     also show N lines around each match
  --width N       cut longer lines at N characters (0: never)
  --help          show this text
";

#[derive(Debug)]
pub struct Args {
    pub text: String,
    pub files: Vec<String>,
    /// The settings that were given as options.
    pub given: Layer,
}

/// Options may stand anywhere before `--`. One with a value is written `--name value` or
/// `--name=value`; when it is given twice, the last one counts.
pub fn parse(argv: &[String]) -> Result<Args, String> {
    let mut given = Layer::default();
    let mut rest = Vec::new();
    let mut argv = argv.iter();
    while let Some(arg) = argv.next() {
        if arg == "--" {
            rest.extend(argv.by_ref().cloned());
            break;
        }
        let Some(option) = arg.strip_prefix("--") else {
            rest.push(arg.clone());
            continue;
        };
        let (name, mut value) = match option.split_once('=') {
            Some((name, value)) => (name, Some(value.to_string())),
            None => (option, None),
        };
        match name {
            "ignore-case" | "count" => {
                if value.is_some() {
                    return Err(format!("--{name} takes no value"));
                }
                value = Some("yes".into());
            }
            "context" | "width" => {
                if value.is_none() {
                    value = argv.next().cloned();
                }
                if value.is_none() {
                    return Err(format!("--{name} needs a value"));
                }
            }
            _ => return Err(format!("unknown option --{name}")),
        }
        given.set(&name.replace('-', "_"), value.unwrap_or_default(), &format!("--{name}"));
    }
    if rest.len() < 2 {
        return Err("give a text and at least one file (see --help)".into());
    }
    let text = rest.remove(0);
    Ok(Args { text, files: rest, given })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse_line(line: &str) -> Result<Args, String> {
        parse(&line.split(' ').map(String::from).collect::<Vec<_>>())
    }

    #[test]
    fn options_can_be_anywhere() {
        let args = parse_line("--context 2 x a.txt --width=5 b.txt").unwrap();
        assert_eq!((args.text.as_str(), args.files.len()), ("x", 2));
        assert_eq!(args.given.get("width").unwrap().0, "5");
    }

    #[test]
    fn mistakes() {
        assert_eq!(parse_line("x a --context").unwrap_err(), "--context needs a value");
        assert_eq!(parse_line("--nope x a").unwrap_err(), "unknown option --nope");
    }
}
