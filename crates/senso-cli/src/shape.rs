//! `sensoctl shape` and `sensoctl preview`: the engine's deadzones and
//! curves, as set in `%LOCALAPPDATA%\Senso\core.ini`.

use std::io::{self, Write};
use std::time::{Duration, Instant};

use senso_hid::HidDevice;
use senso_proto::Transport;
use senso_proto::bridge;
use senso_proto::input::{self, InputState, ParseError};
use senso_shape::{Config, Shaper, config};

use crate::{Result, enable_full_reports, reject_extra, take_option};

/// Serial prefix of the engine's virtual controllers.
const VIRTUAL_SERIAL: &str = "SENSOV";

/// `shape`, `shape set KEY VALUE`, `shape unset KEY|all`.
pub fn shape(args: &[String]) -> Result<()> {
    match args {
        [] => show(),
        [cmd, key, value @ ..] if cmd == "set" && !value.is_empty() => {
            set(key, Some(&value.join(" ")))
        }
        [cmd, key] if cmd == "unset" => {
            if key == "all" {
                unset_all()
            } else {
                set(key, None)
            }
        }
        _ => Err("expected `shape`, `shape set KEY VALUE` or `shape unset KEY|all`".into()),
    }
}

fn show() -> Result<()> {
    let path = config::path().ok_or("LOCALAPPDATA is not set")?;
    println!("{}", path.display());
    let (c, problems) = Config::parse(&config::read());
    let lines = c.to_lines();
    if lines.is_empty() {
        println!("  no shaping: the virtual controller sends the raw input");
    }
    for l in lines {
        println!("  {l}");
    }
    for p in problems {
        println!("  ignored, {p}");
    }
    Ok(())
}

fn write(text: &str) -> Result<()> {
    let path = config::path().ok_or("LOCALAPPDATA is not set")?;
    std::fs::write(&path, text).map_err(|e| format!("{}: {e}", path.display()))
}

fn set(key: &str, value: Option<&str>) -> Result<()> {
    if !config::is_shape_key(key) {
        return Err(format!(
            "unknown key `{key}`: sticks are left.{{{}}}, triggers l2.{{{}}} (or right, r2)",
            config::STICK_KEYS.join(","),
            config::TRIGGER_KEYS.join(",")
        ));
    }
    let text = config::set_key(&config::read(), key, value);
    // Refuse a value the engine would ignore.
    let (_, problems) = Config::parse(&text);
    let group = key.split('.').next().unwrap_or(key);
    if let Some(p) = problems
        .iter()
        .find(|p| p.contains(&format!("{key}:")) || p.starts_with(&format!("{group}:")))
    {
        return Err(p.clone());
    }
    write(&text)?;
    show()
}

fn unset_all() -> Result<()> {
    let text = config::read();
    let mut out = String::new();
    for line in text.lines() {
        if config::split_line(line).is_some_and(|(k, _)| config::is_shape_key(k)) {
            continue;
        }
        out.push_str(line);
        out.push('\n');
    }
    write(&out)?;
    show()
}

fn load_shaper() -> Shaper {
    Shaper::new(&Config::parse(&config::read()).0)
}

/// Shows raw and shaped stick and trigger values side by side, with the
/// settings in `core.ini` read again every second.
pub fn preview(d: &mut HidDevice, mut args: Vec<String>) -> Result<()> {
    let seconds: Option<u64> = take_option(&mut args, "--seconds")?;
    reject_extra(&args)?;
    let bt = d.info.transport == Transport::Bluetooth;
    let shaped_already = d.info.serial.starts_with(VIRTUAL_SERIAL);
    if shaped_already {
        println!(
            "This is the engine's virtual controller: its values are already shaped.\n\
             Turn off \"DualSense virtuale\" in the tray to see raw and shaped side by side."
        );
    }
    enable_full_reports(d)?;

    let mut shaper = load_shaper();
    let start = Instant::now();
    let mut reload = Instant::now();
    let mut last_print = Instant::now()
        .checked_sub(Duration::from_secs(1))
        .unwrap_or_else(Instant::now);
    let mut buf = vec![0u8; d.info.input_len];
    let mut usb = [0u8; input::USB_LEN];
    let mut stdout = io::stdout().lock();
    loop {
        if seconds.is_some_and(|s| start.elapsed() >= Duration::from_secs(s)) {
            break;
        }
        if reload.elapsed() >= Duration::from_secs(1) {
            shaper = load_shaper();
            reload = Instant::now();
        }
        let Some(n) = d.read_timeout(&mut buf, 250).map_err(|e| e.to_string())? else {
            continue;
        };
        let raw = match InputState::parse(&buf[..n], bt) {
            Ok(s) => s,
            Err(ParseError::BadCrc) => continue,
            Err(e) => return Err(format!("bad report: {e:?}")),
        };
        if last_print.elapsed() < Duration::from_millis(50) {
            continue;
        }
        last_print = Instant::now();
        if shaped_already || bridge::usb_input(&buf[..n], bt, &mut usb).is_err() {
            write!(
                stdout,
                "\rL {:3},{:3} | R {:3},{:3} | L2 {:3} | R2 {:3}    ",
                raw.left.0, raw.left.1, raw.right.0, raw.right.1, raw.l2, raw.r2
            )
            .ok();
        } else {
            shaper.apply(&mut usb);
            let out = InputState::parse(&usb, false).map_err(|e| format!("{e:?}"))?;
            write!(
                stdout,
                "\rL {:3},{:3} -> {:3},{:3} | R {:3},{:3} -> {:3},{:3} | L2 {:3} -> {:3} | R2 {:3} -> {:3}    ",
                raw.left.0,
                raw.left.1,
                out.left.0,
                out.left.1,
                raw.right.0,
                raw.right.1,
                out.right.0,
                out.right.1,
                raw.l2,
                out.l2,
                raw.r2,
                out.r2
            )
            .ok();
        }
        stdout.flush().ok();
    }
    writeln!(stdout).ok();
    Ok(())
}
