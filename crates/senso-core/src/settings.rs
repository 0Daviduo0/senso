//! Engine settings kept between runs, in `%LOCALAPPDATA%\Senso\core.ini`
//! as `key=value` lines. The same file holds the shaping settings (see
//! `senso_shape::config`), so saving rewrites only the engine's own keys.
//! Profiles replace this in phase 5.

use std::fs;

use senso_shape::config;

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Settings {
    /// Serve a virtual controller and hide the physical one.
    pub virtual_pad: bool,
}

impl Settings {
    pub fn load() -> Self {
        Self::parse(&config::read())
    }

    fn parse(text: &str) -> Self {
        let mut s = Self::default();
        for (k, v) in text.lines().filter_map(config::split_line) {
            if k == "virtual" {
                s.virtual_pad = v == "1";
            }
        }
        s
    }

    pub fn save(&self) {
        if let Some(p) = config::path() {
            let text = config::read();
            let value = if self.virtual_pad { "1" } else { "0" };
            let _ = fs::write(p, config::set_key(&text, "virtual", Some(value)));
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
        assert!(Settings::parse("left.inner=5%\nvirtual = 1 # on").virtual_pad);
        assert!(!Settings::parse("").virtual_pad);
    }
}
