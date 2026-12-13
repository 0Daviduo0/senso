//! Per-game profiles and the choice of the active one.
//!
//! The default profile is `core.ini` itself: its `virtual` key, its shaping
//! keys and `light`/`player`. Game profiles are `.ini` files in
//! `%LOCALAPPDATA%\Senso\profiles`, named after the profile:
//!
//! ```ini
//! exe = eldenring.exe; start_protected_game.exe
//! mode = virtual          # virtual | passthrough; missing: as the default
//! anticheat = ignore      # keep the chosen mode even with a kernel anti-cheat
//! light = #FF0078         # lightbar colour while no game sets one
//! player = 1              # player LEDs 1-5, or off
//! left.inner = 12%        # any shaping key; missing keys come from core.ini
//! ```
//!
//! Once a second the tray looks at the running processes. The profile whose
//! game started last wins; with none running the default applies. A known
//! kernel anti-cheat forces passthrough, because it may refuse virtual
//! devices or HidHide.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use senso_proto::Model;
use senso_proto::output::{self, Output, PLAYER_PATTERNS, Rgb};
use senso_shape::{Config, config};

use crate::anticheat;
use crate::log::log;
use crate::procs::Process;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// As the default profile (`virtual` in core.ini).
    Default,
    Virtual,
    Passthrough,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Profile {
    pub name: String,
    /// Executable file names, lower case.
    pub exes: Vec<String>,
    pub mode: Mode,
    /// Keep the mode even when a kernel anti-cheat runs.
    pub ignore_anticheat: bool,
    /// The whole file, for the shaping and light keys.
    pub text: String,
}

impl Profile {
    pub fn parse(name: &str, text: &str) -> (Self, Vec<String>) {
        let mut p = Self {
            name: name.to_string(),
            exes: Vec::new(),
            mode: Mode::Default,
            ignore_anticheat: false,
            text: text.to_string(),
        };
        let mut problems = Vec::new();
        for (k, v) in text.lines().filter_map(config::split_line) {
            match k {
                "exe" => p.exes.extend(
                    v.split([';', ','])
                        .map(|e| e.trim().to_lowercase())
                        .filter(|e| !e.is_empty()),
                ),
                "mode" => {
                    p.mode = match v {
                        "virtual" => Mode::Virtual,
                        "passthrough" => Mode::Passthrough,
                        "default" | "" => Mode::Default,
                        _ => {
                            problems.push(format!("mode: `{v}` is not virtual or passthrough"));
                            Mode::Default
                        }
                    }
                }
                "anticheat" => p.ignore_anticheat = v == "ignore",
                _ => {}
            }
        }
        (p, problems)
    }
}

/// `%LOCALAPPDATA%\Senso\profiles`, created if needed.
pub fn dir() -> Option<PathBuf> {
    let d = config::path()?.parent()?.join("profiles");
    fs::create_dir_all(&d).ok()?;
    Some(d)
}

/// Lightbar and player LEDs set by a profile.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Light {
    pub rgb: Option<Rgb>,
    /// Raw LED mask; `Some(0)` turns them off.
    pub player: Option<u8>,
}

impl Light {
    /// Reads `light` and `player`; later lines win.
    pub fn parse(text: &str) -> (Self, Vec<String>) {
        let mut l = Self::default();
        let mut problems = Vec::new();
        for (k, v) in text.lines().filter_map(config::split_line) {
            match k {
                "light" if v.is_empty() || v == "none" => l.rgb = None,
                "light" => match parse_rgb(v) {
                    Some(c) => l.rgb = Some(c),
                    None => problems.push(format!("light: `{v}` is not #RRGGBB")),
                },
                "player" => match v {
                    "" | "none" => l.player = None,
                    "off" => l.player = Some(0),
                    _ => match v.parse::<usize>() {
                        Ok(n @ 1..=5) => l.player = Some(PLAYER_PATTERNS[n - 1]),
                        _ => problems.push(format!("player: `{v}` is not 1-5 or off")),
                    },
                },
                _ => {}
            }
        }
        (l, problems)
    }

    pub fn is_set(&self) -> bool {
        self.rgb.is_some() || self.player.is_some()
    }

    /// Wired output report that sets only the light, for `model`. A
    /// DualShock 4 has no player LEDs: with only those set, `None`.
    pub fn report_for(&self, model: Model) -> Option<Vec<u8>> {
        match model {
            Model::DualSense => Some(self.report()),
            Model::DualShock4 => {
                let c = self.rgb?;
                Some(senso_proto::ds4::light_report(c.r, c.g, c.b).to_vec())
            }
        }
    }

    /// Wired DualSense output report (`0x02`) that sets only the light.
    pub fn report(&self) -> Vec<u8> {
        let out = Output {
            lightbar: self.rgb,
            player_leds: self.player,
            ..Output::default()
        };
        let mut r = vec![0u8; output::USB_MIN_LEN];
        r[0] = output::USB_ID;
        r[output::USB_COMMON..].copy_from_slice(&out.common());
        r
    }
}

fn parse_rgb(v: &str) -> Option<Rgb> {
    let hex = v.strip_prefix('#')?;
    if hex.len() != 6 {
        return None;
    }
    let n = u32::from_str_radix(hex, 16).ok()?;
    Some(Rgb {
        r: (n >> 16) as u8,
        g: (n >> 8) as u8,
        b: n as u8,
    })
}

/// What the engine should do now.
#[derive(Debug, Clone, PartialEq)]
pub struct Active {
    /// Game profile in use, `None` for the default.
    pub profile: Option<String>,
    pub virtual_mode: bool,
    /// Process of the anti-cheat that forced passthrough.
    pub forced_by: Option<String>,
    pub config: Config,
    pub light: Light,
}

/// Picks the active profile. `core` is the text of core.ini.
pub fn resolve(core: &str, profiles: &[Profile], procs: &[Process]) -> (Active, Vec<String>) {
    let running = |p: &Profile| {
        procs
            .iter()
            .filter(|pr| p.exes.contains(&pr.name))
            .map(|pr| pr.started)
            .max()
    };
    let game = profiles
        .iter()
        .filter_map(|p| running(p).map(|t| (t, p)))
        .max_by_key(|(t, _)| *t)
        .map(|(_, p)| p);

    let default_virtual = core
        .lines()
        .filter_map(config::split_line)
        .rfind(|(k, _)| *k == "virtual")
        .is_some_and(|(_, v)| v == "1");
    let mut virtual_mode = match game.map(|g| g.mode) {
        Some(Mode::Virtual) => true,
        Some(Mode::Passthrough) => false,
        Some(Mode::Default) | None => default_virtual,
    };
    let forced_by = if game.is_some_and(|g| g.ignore_anticheat) {
        None
    } else {
        anticheat::detect(procs.iter().map(|p| p.name.as_str())).map(str::to_string)
    };
    if forced_by.is_some() {
        virtual_mode = false;
    }

    // Game keys after the default ones: later lines win.
    let text = match game {
        Some(g) => format!("{core}\n{}", g.text),
        None => core.to_string(),
    };
    let (config, mut problems) = Config::parse(&text);
    let (light, light_problems) = Light::parse(&text);
    problems.extend(light_problems);
    let active = Active {
        profile: game.map(|g| g.name.clone()),
        virtual_mode,
        forced_by,
        config,
        light,
    };
    (active, problems)
}

/// Profiles on disk, read again when a file changes.
#[derive(Default)]
pub struct ProfileDir {
    stamps: Vec<(PathBuf, Option<SystemTime>)>,
    pub profiles: Vec<Profile>,
}

fn stamp(p: &Path) -> Option<SystemTime> {
    fs::metadata(p).and_then(|m| m.modified()).ok()
}

impl ProfileDir {
    /// Returns true when something changed.
    pub fn refresh(&mut self) -> bool {
        let Some(dir) = dir() else {
            return false;
        };
        let mut stamps: Vec<(PathBuf, Option<SystemTime>)> = fs::read_dir(&dir)
            .map(|rd| {
                rd.filter_map(Result::ok)
                    .map(|e| e.path())
                    .filter(|p| p.extension().is_some_and(|x| x.eq_ignore_ascii_case("ini")))
                    .map(|p| {
                        let s = stamp(&p);
                        (p, s)
                    })
                    .collect()
            })
            .unwrap_or_default();
        stamps.sort();
        if stamps == self.stamps {
            return false;
        }
        self.profiles.clear();
        for (path, _) in &stamps {
            let Some(name) = path.file_stem().map(|s| s.to_string_lossy().into_owned()) else {
                continue;
            };
            let text = fs::read_to_string(path).unwrap_or_default();
            let (p, problems) = Profile::parse(&name, &text);
            for e in problems {
                log!("profile {name}: {e}");
            }
            self.profiles.push(p);
        }
        self.stamps = stamps;
        log!("{} game profiles", self.profiles.len());
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn proc(name: &str, started: u64) -> Process {
        Process {
            name: name.into(),
            started,
        }
    }

    fn profile(name: &str, text: &str) -> Profile {
        Profile::parse(name, text).0
    }

    #[test]
    fn profile_keys() {
        let (p, problems) = Profile::parse(
            "Elden Ring",
            "exe = EldenRing.exe; start_protected_game.exe\nmode=passthrough\nanticheat=ignore\n",
        );
        assert!(problems.is_empty());
        assert_eq!(p.exes, ["eldenring.exe", "start_protected_game.exe"]);
        assert_eq!(p.mode, Mode::Passthrough);
        assert!(p.ignore_anticheat);
    }

    #[test]
    fn default_without_games() {
        let (a, _) = resolve(
            "virtual=1\nleft.inner=10%\n",
            &[],
            &[proc("explorer.exe", 1)],
        );
        assert_eq!(a.profile, None);
        assert!(a.virtual_mode);
        assert!((a.config.left.inner - 0.1).abs() < 1e-6);
    }

    #[test]
    fn latest_game_wins_and_inherits() {
        let profiles = [
            profile("A", "exe=a.exe\nleft.inner=20%\n"),
            profile("B", "exe=b.exe\nmode=passthrough\nright.inner=5%\n"),
        ];
        let procs = [proc("a.exe", 10), proc("b.exe", 20)];
        let (a, _) = resolve("virtual=1\nleft.inner=10%\n", &profiles, &procs);
        assert_eq!(a.profile.as_deref(), Some("B"));
        assert!(!a.virtual_mode);
        assert!((a.config.left.inner - 0.1).abs() < 1e-6);
        assert!((a.config.right.inner - 0.05).abs() < 1e-6);

        let (a, _) = resolve("virtual=0\n", &profiles, &procs[..1]);
        assert_eq!(a.profile.as_deref(), Some("A"));
        assert!(!a.virtual_mode);
        assert!((a.config.left.inner - 0.2).abs() < 1e-6);
    }

    #[test]
    fn anticheat_forces_passthrough() {
        let procs = [proc("game.exe", 1), proc("easyanticheat.exe", 2)];
        let (a, _) = resolve("virtual=1\n", &[], &procs);
        assert!(!a.virtual_mode);
        assert_eq!(a.forced_by.as_deref(), Some("easyanticheat.exe"));

        let profiles = [profile("G", "exe=game.exe\nanticheat=ignore\n")];
        let (a, _) = resolve("virtual=1\n", &profiles, &procs);
        assert!(a.virtual_mode);
        assert_eq!(a.forced_by, None);
    }

    #[test]
    fn light_keys() {
        let (l, p) = Light::parse("light=#FF0078\nplayer=2\n");
        assert!(p.is_empty());
        assert_eq!(
            l.rgb,
            Some(Rgb {
                r: 0xFF,
                g: 0,
                b: 0x78
            })
        );
        assert_eq!(l.player, Some(PLAYER_PATTERNS[1]));
        let r = l.report();
        assert_eq!(r[0], output::USB_ID);
        assert_eq!(r.len(), output::USB_MIN_LEN);

        let (l, p) = Light::parse("light=red\nplayer=9\nplayer=off\n");
        assert_eq!(p.len(), 2);
        assert_eq!(l.rgb, None);
        assert_eq!(l.player, Some(0));
    }
}
