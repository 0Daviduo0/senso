//! Engine settings kept between runs, in `%LOCALAPPDATA%\Senso\core.ini`
//! as `key=value` lines. Profiles replace this in phase 5.

use std::fs;
use std::path::PathBuf;

fn path() -> Option<PathBuf> {
    let base = std::env::var_os("LOCALAPPDATA")?;
    let dir = PathBuf::from(base).join("Senso");
    fs::create_dir_all(&dir).ok()?;
    Some(dir.join("core.ini"))
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Settings {
    /// Serve a virtual controller and hide the physical one.
    pub virtual_pad: bool,
}

impl Settings {
    pub fn load() -> Self {
        let text = path()
            .and_then(|p| fs::read_to_string(p).ok())
            .unwrap_or_default();
        Self::parse(&text)
    }

    fn parse(text: &str) -> Self {
        let mut s = Self::default();
        for line in text.lines() {
            if let Some((k, v)) = line.split_once('=')
                && k.trim() == "virtual"
            {
                s.virtual_pad = v.trim() == "1";
            }
        }
        s
    }

    pub fn save(&self) {
        if let Some(p) = path() {
            let _ = fs::write(p, format!("virtual={}\n", u8::from(self.virtual_pad)));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse() {
        assert!(Settings::parse("virtual=1\n").virtual_pad);
        assert!(!Settings::parse("virtual = 0").virtual_pad);
        assert!(!Settings::parse("").virtual_pad);
    }
}
