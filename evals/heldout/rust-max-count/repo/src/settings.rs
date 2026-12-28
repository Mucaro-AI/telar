//! Puts the settings together from the command line, the environment and the settings file.

use std::collections::HashMap;

const NAMES: [&str; 4] = ["ignore_case", "count", "context", "width"];

/// What one place says: setting name to its text and where that came from, for messages.
#[derive(Debug, Default)]
pub struct Layer(HashMap<String, (String, String)>);

impl Layer {
    pub fn set(&mut self, name: &str, value: String, origin: &str) {
        self.0.insert(name.to_string(), (value, origin.to_string()));
    }

    pub fn get(&self, name: &str) -> Option<&(String, String)> {
        self.0.get(name)
    }
}

#[derive(Debug, Default, Clone, PartialEq)]
pub struct Settings {
    pub ignore_case: bool,
    pub count: bool,
    pub context: usize,
    pub width: usize,
}

/// `env` looks up an environment variable.
pub fn resolve(given: &Layer, env: &dyn Fn(&str) -> Option<String>) -> Result<Settings, String> {
    let mut environment = Layer::default();
    for name in NAMES {
        let variable = format!("FINDER_{}", name.to_uppercase());
        if let Some(value) = env(&variable) {
            environment.set(name, value, &variable);
        }
    }
    let file = match env("FINDER_SETTINGS") {
        Some(path) => {
            let text = std::fs::read_to_string(&path).map_err(|e| format!("{path}: {e}"))?;
            read_file(&text, &path)?
        }
        None => match std::fs::read_to_string(".finder") {
            Ok(text) => read_file(&text, ".finder")?,
            Err(_) => Layer::default(),
        },
    };
    let layers = [given, &environment, &file];
    Ok(Settings {
        ignore_case: flag(&layers, "ignore_case")?,
        count: flag(&layers, "count")?,
        context: number(&layers, "context")?,
        width: number(&layers, "width")?,
    })
}

fn read_file(text: &str, path: &str) -> Result<Layer, String> {
    let mut layer = Layer::default();
    for (i, line) in text.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let at = format!("{path} line {}", i + 1);
        let (name, value) = line.split_once('=').ok_or(format!("{at}: expected name = value"))?;
        let name = name.trim();
        if !NAMES.contains(&name) {
            return Err(format!("{at}: no such setting: {name}"));
        }
        layer.set(name, value.trim().to_string(), &at);
    }
    Ok(layer)
}

fn first<'a>(layers: &[&'a Layer], name: &str) -> Option<&'a (String, String)> {
    layers.iter().find_map(|l| l.get(name))
}

fn flag(layers: &[&Layer], name: &str) -> Result<bool, String> {
    match first(layers, name) {
        None => Ok(false),
        Some((value, origin)) => match value.as_str() {
            "yes" => Ok(true),
            "no" => Ok(false),
            _ => Err(format!("{origin}: expected yes or no, got \"{value}\"")),
        },
    }
}

fn number(layers: &[&Layer], name: &str) -> Result<usize, String> {
    match first(layers, name) {
        None => Ok(0),
        Some((value, origin)) => value.parse().map_err(|_| format!("{origin}: expected a whole number, got \"{value}\"")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_command_line_wins() {
        let mut given = Layer::default();
        given.set("context", "3".into(), "--context");
        let env = |name: &str| match name {
            "FINDER_CONTEXT" => Some("1".to_string()),
            "FINDER_WIDTH" => Some("9".to_string()),
            _ => None,
        };
        let settings = resolve(&given, &env).unwrap();
        assert_eq!((settings.context, settings.width), (3, 9));
    }

    #[test]
    fn the_settings_file() {
        let layer = read_file("# mine\ncount = yes\n\ncontext=2\n", "f").unwrap();
        assert_eq!(layer.get("context").unwrap(), &("2".to_string(), "f line 4".to_string()));
        assert_eq!(read_file("colour = red", "f").unwrap_err(), "f line 1: no such setting: colour");
    }
}
