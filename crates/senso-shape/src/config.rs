//! Shaping settings in `%LOCALAPPDATA%\Senso\core.ini`.
//!
//! One `key = value` per line; ` # ` starts a comment (see [`split_line`]). Missing keys keep
//! their defaults, which change nothing. Fractions are written `0.1` or
//! `10%`.
//!
//! ```ini
//! left.deadzone = scaled      # off | radial | axial | scaled
//! left.inner = 8%             # inner deadzone radius, 0-90%
//! left.outer = 3%             # band that counts as full deflection, 0-50%
//! left.anti = 0               # anti-deadzone, 0-90%
//! left.curve = exp 1.5        # linear | exp E (0.2-5) | points x:y x:y ...
//! left.invert = y             # none | x | y | xy
//! r2.start = 5%               # travel ignored at the start
//! r2.end = 90%                # travel that counts as fully pressed
//! r2.curve = linear
//! ```
//!
//! Sticks are `left` and `right`, triggers `l2` and `r2`. The same file
//! holds the engine's own keys (`virtual`), which this module ignores.

use std::fmt;
use std::fs;
use std::path::PathBuf;

use crate::{Curve, Deadzone, Stick, Trigger};

/// Every shaping setting.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Config {
    pub left: Stick,
    pub right: Stick,
    pub l2: Trigger,
    pub r2: Trigger,
}

/// `%LOCALAPPDATA%\Senso\core.ini`, creating the folder if needed.
pub fn path() -> Option<PathBuf> {
    let base = std::env::var_os("LOCALAPPDATA")?;
    let dir = PathBuf::from(base).join("Senso");
    fs::create_dir_all(&dir).ok()?;
    Some(dir.join("core.ini"))
}

/// Reads the settings file; a missing file is an empty one.
pub fn read() -> String {
    path()
        .and_then(|p| fs::read_to_string(p).ok())
        .unwrap_or_default()
}

/// Splits a line into key and value, without comments. `None` for blank
/// and comment lines.
///
/// A comment is a `#` at the start of the line, or a `#` after a space and
/// followed by a space or the end of the line, so colours like `#FF0078`
/// stay values.
pub fn split_line(line: &str) -> Option<(&str, &str)> {
    let line = strip_comment(line);
    let (k, v) = line.split_once('=')?;
    Some((k.trim(), v.trim()))
}

fn strip_comment(line: &str) -> &str {
    if line.trim_start().starts_with('#') {
        return "";
    }
    let b = line.as_bytes();
    for (i, _) in line.match_indices('#') {
        let before = i > 0 && b[i - 1].is_ascii_whitespace();
        let after = b.get(i + 1).is_none_or(|c| c.is_ascii_whitespace());
        if before && after {
            return &line[..i];
        }
    }
    line
}

/// Returns `text` with `key` set to `value`, or removed when `value` is
/// `None`. Other lines, comments included, are kept as they are.
pub fn set_key(text: &str, key: &str, value: Option<&str>) -> String {
    let mut out = String::new();
    let mut done = false;
    for line in text.lines() {
        if split_line(line).is_some_and(|(k, _)| k == key) {
            if let (Some(v), false) = (value, done) {
                out.push_str(&format!("{key}={v}\n"));
                done = true;
            }
            continue;
        }
        out.push_str(line);
        out.push('\n');
    }
    if let (Some(v), false) = (value, done) {
        out.push_str(&format!("{key}={v}\n"));
    }
    out
}

/// The keys this module reads, for help and validation.
pub const STICK_KEYS: [&str; 6] = ["deadzone", "inner", "outer", "anti", "curve", "invert"];
pub const TRIGGER_KEYS: [&str; 3] = ["start", "end", "curve"];

/// True for a key this module reads, such as `left.inner`.
pub fn is_shape_key(key: &str) -> bool {
    match key.split_once('.') {
        Some(("left" | "right", k)) => STICK_KEYS.contains(&k),
        Some(("l2" | "r2", k)) => TRIGGER_KEYS.contains(&k),
        _ => false,
    }
}

impl Config {
    /// Parses the settings file. Bad values keep their defaults and are
    /// reported, one message per problem.
    pub fn parse(text: &str) -> (Self, Vec<String>) {
        let mut c = Self::default();
        let mut problems = Vec::new();
        for (n, line) in text.lines().enumerate() {
            let Some((key, value)) = split_line(line) else {
                continue;
            };
            let Some((group, name)) = key.split_once('.') else {
                continue;
            };
            let result = match group {
                "left" => set_stick(&mut c.left, name, value),
                "right" => set_stick(&mut c.right, name, value),
                "l2" => set_trigger(&mut c.l2, name, value),
                "r2" => set_trigger(&mut c.r2, name, value),
                _ => continue,
            };
            if let Err(e) = result {
                problems.push(format!("line {}: {key}: {e}", n + 1));
            }
        }
        for (name, s) in [("left", &mut c.left), ("right", &mut c.right)] {
            if s.inner + s.outer > 0.9 {
                problems.push(format!("{name}: inner + outer above 90%, outer ignored"));
                s.outer = 0.0;
            }
        }
        for (name, t) in [("l2", &mut c.l2), ("r2", &mut c.r2)] {
            if t.end < t.start + 0.05 {
                problems.push(format!(
                    "{name}: end must be at least 5% past start, range ignored"
                ));
                t.start = 0.0;
                t.end = 1.0;
            }
        }
        (c, problems)
    }

    /// The settings as `key=value` lines, defaults left out.
    pub fn to_lines(&self) -> Vec<String> {
        let mut out = Vec::new();
        for (name, s) in [("left", &self.left), ("right", &self.right)] {
            let d = Stick::default();
            if s.deadzone != d.deadzone {
                out.push(format!("{name}.deadzone={}", deadzone_name(s.deadzone)));
            }
            for (key, v) in [("inner", s.inner), ("outer", s.outer), ("anti", s.anti)] {
                if v != 0.0 {
                    out.push(format!("{name}.{key}={}", percent(v)));
                }
            }
            if s.curve != d.curve {
                out.push(format!("{name}.curve={}", s.curve));
            }
            let invert = match (s.invert_x, s.invert_y) {
                (false, false) => None,
                (true, false) => Some("x"),
                (false, true) => Some("y"),
                (true, true) => Some("xy"),
            };
            if let Some(i) = invert {
                out.push(format!("{name}.invert={i}"));
            }
        }
        for (name, t) in [("l2", &self.l2), ("r2", &self.r2)] {
            let d = Trigger::default();
            if t.start != d.start {
                out.push(format!("{name}.start={}", percent(t.start)));
            }
            if t.end != d.end {
                out.push(format!("{name}.end={}", percent(t.end)));
            }
            if t.curve != d.curve {
                out.push(format!("{name}.curve={}", t.curve));
            }
        }
        out
    }
}

fn percent(v: f32) -> String {
    let p = (v * 1000.0).round() / 10.0;
    format!("{p}%")
}

fn deadzone_name(d: Deadzone) -> &'static str {
    match d {
        Deadzone::Off => "off",
        Deadzone::Radial => "radial",
        Deadzone::Axial => "axial",
        Deadzone::ScaledRadial => "scaled",
    }
}

impl fmt::Display for Curve {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Linear => write!(f, "linear"),
            Self::Exponential(e) => write!(f, "exp {e}"),
            Self::Points(p) => {
                write!(f, "points")?;
                for (x, y) in p {
                    write!(f, " {x}:{y}")?;
                }
                Ok(())
            }
        }
    }
}

/// A fraction written as `0.25` or `25%`, inside `min..=max`.
fn fraction(v: &str, min: f32, max: f32) -> Result<f32, String> {
    let n = match v.strip_suffix('%') {
        Some(p) => p.trim().parse::<f32>().map(|p| p / 100.0),
        None => v.parse::<f32>(),
    }
    .map_err(|_| format!("`{v}` is not a number"))?;
    if !(min..=max).contains(&n) {
        return Err(format!("{v} outside {}-{}", percent(min), percent(max)));
    }
    Ok(n)
}

fn parse_curve(v: &str) -> Result<Curve, String> {
    let mut words = v.split_whitespace();
    match words.next() {
        Some("linear") if words.next().is_none() => Ok(Curve::Linear),
        Some("exp") => {
            let e = words
                .next()
                .and_then(|w| w.parse::<f32>().ok())
                .ok_or("expected `exp E`")?;
            if words.next().is_some() || !(0.2..=5.0).contains(&e) {
                return Err("exponent must be one number in 0.2-5".into());
            }
            Ok(Curve::Exponential(e))
        }
        Some("points") => {
            let mut points = Vec::new();
            for w in words {
                let (x, y) = w.split_once(':').ok_or(format!("`{w}` is not x:y"))?;
                let x = fraction(x, 0.0, 1.0)?;
                let y = fraction(y, 0.0, 1.0)?;
                let last_x = points.last().map_or(0.0, |p: &(f32, f32)| p.0);
                if x <= last_x || x >= 1.0 {
                    return Err("x must grow and stay strictly inside 0-1".into());
                }
                points.push((x, y));
            }
            if points.is_empty() || points.len() > 16 {
                return Err("expected 1 to 16 points".into());
            }
            Ok(Curve::Points(points))
        }
        _ => Err("expected `linear`, `exp E` or `points x:y ...`".into()),
    }
}

fn set_stick(s: &mut Stick, name: &str, v: &str) -> Result<(), String> {
    match name {
        "deadzone" => {
            s.deadzone = match v {
                "off" => Deadzone::Off,
                "radial" => Deadzone::Radial,
                "axial" => Deadzone::Axial,
                "scaled" => Deadzone::ScaledRadial,
                _ => return Err("expected off, radial, axial or scaled".into()),
            }
        }
        "inner" => s.inner = fraction(v, 0.0, 0.9)?,
        "outer" => s.outer = fraction(v, 0.0, 0.5)?,
        "anti" => s.anti = fraction(v, 0.0, 0.9)?,
        "curve" => s.curve = parse_curve(v)?,
        "invert" => {
            (s.invert_x, s.invert_y) = match v {
                "none" => (false, false),
                "x" => (true, false),
                "y" => (false, true),
                "xy" => (true, true),
                _ => return Err("expected none, x, y or xy".into()),
            }
        }
        _ => return Err("unknown key".into()),
    }
    Ok(())
}

fn set_trigger(t: &mut Trigger, name: &str, v: &str) -> Result<(), String> {
    match name {
        "start" => t.start = fraction(v, 0.0, 0.9)?,
        "end" => t.end = fraction(v, 0.05, 1.0)?,
        "curve" => t.curve = parse_curve(v)?,
        _ => return Err("unknown key".into()),
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_is_default() {
        let (c, p) = Config::parse("virtual=1\n# comment\n");
        assert_eq!(c, Config::default());
        assert!(p.is_empty());
        assert!(c.to_lines().is_empty());
    }

    #[test]
    fn full_example() {
        let text = "\
left.deadzone = scaled  # comment
left.inner = 8%
left.outer=0.03
left.curve = exp 1.5
left.invert = y
right.curve = points 0.25:0.1 50%:35%
r2.start = 5%
r2.end = 90%
";
        let (c, p) = Config::parse(text);
        assert!(p.is_empty(), "{p:?}");
        assert_eq!(c.left.deadzone, Deadzone::ScaledRadial);
        assert!((c.left.inner - 0.08).abs() < 1e-6);
        assert!((c.left.outer - 0.03).abs() < 1e-6);
        assert_eq!(c.left.curve, Curve::Exponential(1.5));
        assert!(c.left.invert_y && !c.left.invert_x);
        assert_eq!(c.right.curve, Curve::Points(vec![(0.25, 0.1), (0.5, 0.35)]));
        assert!((c.r2.end - 0.9).abs() < 1e-6);

        // Printing and parsing again gives the same settings.
        let again = Config::parse(&c.to_lines().join("\n")).0;
        assert_eq!(again, c);
    }

    #[test]
    fn bad_values_are_reported_and_ignored() {
        let (c, p) = Config::parse(
            "left.inner=95%\nleft.curve=exp 9\nright.deadzone=round\nl2.start=50%\nl2.end=52%\nleft.color=red\n",
        );
        assert_eq!(c, Config::default());
        assert_eq!(p.len(), 5, "{p:?}");
    }

    #[test]
    fn points_must_grow() {
        assert!(parse_curve("points 0.5:0.5 0.4:0.6").is_err());
        assert!(parse_curve("points 1:1").is_err());
        assert!(parse_curve("points").is_err());
    }

    #[test]
    fn set_key_keeps_other_lines() {
        let text = "virtual=1\n# note\nleft.inner=5%\n";
        let t = set_key(text, "left.inner", Some("10%"));
        assert_eq!(t, "virtual=1\n# note\nleft.inner=10%\n");
        let t = set_key(&t, "r2.end", Some("90%"));
        assert!(t.ends_with("r2.end=90%\n"));
        let t = set_key(&t, "left.inner", None);
        assert_eq!(t, "virtual=1\n# note\nr2.end=90%\n");
    }

    #[test]
    fn comments() {
        assert_eq!(split_line("# note = x"), None);
        assert_eq!(
            split_line("light = #FF0078 # pink"),
            Some(("light", "#FF0078"))
        );
        assert_eq!(split_line("a=1 #"), Some(("a", "1")));
        assert_eq!(split_line("a=b#c"), Some(("a", "b#c")));
    }

    #[test]
    fn shape_keys() {
        assert!(is_shape_key("left.anti"));
        assert!(is_shape_key("r2.curve"));
        assert!(!is_shape_key("virtual"));
        assert!(!is_shape_key("l2.inner"));
    }
}
