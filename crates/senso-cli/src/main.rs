//! `sensoctl`: diagnostic command line for the DualSense.
//!
//! Talks to the controller directly through HID, without the engine. Useful
//! to check the protocol layer on real hardware over USB and Bluetooth.

mod shape;

use std::io::{self, Write};
use std::process::ExitCode;
use std::time::{Duration, Instant};

use senso_hid::{DeviceInfo, HidDevice};
use senso_proto::Transport;
use senso_proto::feature::{self, Calibration, Firmware};
use senso_proto::input::{self, Battery, Format, Hat, InputState, ParseError};
use senso_proto::output::{self, Output, PLAYER_PATTERNS, Rgb};
use senso_proto::trigger::{EFFECT_LEN, TriggerEffect};

const USAGE: &str = "\
sensoctl - DualSense diagnostics

USAGE:
  sensoctl list
  sensoctl info
  sensoctl dump [--seconds N] [--raw N]
  sensoctl light <R G B | #RRGGBB> [--player 1-5]
  sensoctl trigger <left|right|both> off
  sensoctl trigger <left|right|both> feedback <position 0-9> <strength 1-8>
  sensoctl trigger <left|right|both> weapon <start 2-7> <end 3-8> <strength 1-8>
  sensoctl trigger <left|right|both> vibration <position 0-9> <amplitude 1-8> <hz 1-255>
  sensoctl trigger <left|right|both> raw <11 hex bytes>
  sensoctl rumble <left 0-255> <right 0-255> [--ms N]
  sensoctl reset
  sensoctl haptics [--hz N] [--ms N] [--volume] [--speaker-init] [--exact] [--gap MS] [--prelude FRAMES]
  sensoctl preview [--seconds N]
  sensoctl shape
  sensoctl shape set <KEY> <VALUE>
  sensoctl shape unset <KEY|all>

`preview` shows raw and shaped stick and trigger values live. `shape`
shows and changes the engine's deadzones and curves in
%LOCALAPPDATA%\\Senso\\core.ini; the engine picks changes up within a second.

Shape keys (fractions as 0.1 or 10%):
  left.deadzone, right.deadzone   off | radial | axial | scaled
  left.inner, right.inner         inner deadzone radius, 0-90%
  left.outer, right.outer         band that counts as full deflection, 0-50%
  left.anti, right.anti           anti-deadzone, 0-90%
  left.curve, right.curve         linear | exp E (0.2-5) | points x:y x:y ...
  left.invert, right.invert       none | x | y | xy
  l2.start, r2.start              travel ignored at the start, 0-90%
  l2.end, r2.end                  travel that counts as fully pressed
  l2.curve, r2.curve              as for sticks

Options for every command except list and shape:
  --device N    use the N-th controller from `sensoctl list` (default 0)
";

type Result<T> = std::result::Result<T, String>;

fn main() -> ExitCode {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    let device_index = match take_option(&mut args, "--device") {
        Ok(v) => v.unwrap_or(0),
        Err(e) => return fail(e),
    };
    let Some(command) = args.first().cloned() else {
        print!("{USAGE}");
        return ExitCode::SUCCESS;
    };
    let rest = args.split_off(1);
    let result = match command.as_str() {
        "list" => list(),
        "info" => with_device(device_index, info),
        "dump" => with_device(device_index, |d| dump(d, rest)),
        "light" => with_device(device_index, |d| light(d, rest)),
        "trigger" => with_device(device_index, |d| trigger(d, rest)),
        "rumble" => with_device(device_index, |d| rumble(d, rest)),
        "reset" => with_device(device_index, reset),
        "haptics" => with_device(device_index, |d| haptics_test(d, rest)),
        "preview" => with_device(device_index, |d| shape::preview(d, rest)),
        "shape" => shape::shape(&rest),
        "help" | "-h" | "--help" => {
            print!("{USAGE}");
            Ok(())
        }
        other => Err(format!("unknown command `{other}`\n\n{USAGE}")),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => fail(e),
    }
}

fn fail(e: String) -> ExitCode {
    eprintln!("error: {e}");
    ExitCode::FAILURE
}

fn transport_name(t: Transport) -> &'static str {
    match t {
        Transport::Usb => "USB",
        Transport::Bluetooth => "Bluetooth",
    }
}

fn list() -> Result<()> {
    let devices = senso_hid::enumerate().map_err(|e| e.to_string())?;
    if devices.is_empty() {
        println!("No DualSense found.");
    }
    for (i, d) in devices.iter().enumerate() {
        println!(
            "[{i}] {} ({:04x}:{:04x}) via {}",
            if d.product.is_empty() {
                "DualSense"
            } else {
                &d.product
            },
            d.vendor_id,
            d.product_id,
            transport_name(d.transport)
        );
        println!(
            "    reports: input {} / output {} / feature {} bytes",
            d.input_len, d.output_len, d.feature_len
        );
        if !d.serial.is_empty() {
            println!("    serial:  {}", d.serial);
        }
        println!("    path:    {}", d.path);
    }
    Ok(())
}

fn with_device(index: usize, f: impl FnOnce(&mut HidDevice) -> Result<()>) -> Result<()> {
    let devices = senso_hid::enumerate().map_err(|e| e.to_string())?;
    let info: &DeviceInfo = devices
        .get(index)
        .ok_or_else(|| format!("no DualSense at index {index} ({} found)", devices.len()))?;
    let mut device = HidDevice::open(info).map_err(|e| format!("open failed: {e}"))?;
    f(&mut device)
}

/// Reading calibration switches a Bluetooth controller to full reports.
fn enable_full_reports(d: &HidDevice) -> Result<Vec<u8>> {
    d.get_feature(feature::CALIBRATION_ID)
        .map_err(|e| format!("feature 0x05: {e}"))
}

fn info(d: &mut HidDevice) -> Result<()> {
    let bt = d.info.transport == Transport::Bluetooth;
    println!("Transport: {}", transport_name(d.info.transport));
    let cal = enable_full_reports(d)?;
    if bt {
        let crc_ok = senso_proto::crc::verify(
            senso_proto::crc::SEED_FEATURE,
            &cal[..feature::CALIBRATION_LEN],
        );
        println!("Calibration CRC: {}", if crc_ok { "ok" } else { "BAD" });
    }
    match Calibration::parse(&cal) {
        Some(c) => println!(
            "Calibration: gyro bias {:?}, gyro speed {:?}",
            c.gyro_bias, c.gyro_speed
        ),
        None => println!("Calibration: unreadable"),
    }
    match d.get_feature(feature::PAIRING_ID) {
        Ok(r) => match feature::mac_address(&r) {
            Some(m) => println!(
                "MAC: {:02X}:{:02X}:{:02X}:{:02X}:{:02X}:{:02X}",
                m[0], m[1], m[2], m[3], m[4], m[5]
            ),
            None => println!("MAC: unreadable"),
        },
        Err(e) => println!("MAC: {e}"),
    }
    match d.get_feature(feature::FIRMWARE_ID) {
        Ok(r) => match Firmware::parse(&r) {
            Some(f) => println!(
                "Firmware: hw {:08x}, fw {:08x}, update {}.{:02} (rumble flag v{})",
                f.hardware,
                f.firmware,
                f.update >> 8,
                f.update & 0xFF,
                if f.uses_vibration_v2() { 2 } else { 1 }
            ),
            None => println!("Firmware: unreadable"),
        },
        Err(e) => println!("Firmware: {e}"),
    }
    let mut buf = vec![0u8; d.info.input_len];
    let deadline = Instant::now() + Duration::from_secs(2);
    while Instant::now() < deadline {
        if let Some(n) = d.read_timeout(&mut buf, 200).map_err(|e| e.to_string())?
            && let Ok(s) = InputState::parse(&buf[..n], bt)
            && s.format == Format::Full
        {
            println!("Battery: {}", battery_text(s.battery));
            return Ok(());
        }
    }
    println!("Battery: no full input report within 2 s");
    Ok(())
}

fn battery_text(b: Battery) -> String {
    match b {
        Battery::Discharging(p) => format!("{p}%"),
        Battery::Charging(p) => format!("{p}% (charging)"),
        Battery::Full => "100% (full)".into(),
        Battery::NotCharging => "not charging (error)".into(),
        Battery::Unknown => "unknown".into(),
    }
}

fn hat_text(h: Hat) -> &'static str {
    match h {
        Hat::Up => "Up",
        Hat::UpRight => "UpRight",
        Hat::Right => "Right",
        Hat::DownRight => "DownRight",
        Hat::Down => "Down",
        Hat::DownLeft => "DownLeft",
        Hat::Left => "Left",
        Hat::UpLeft => "UpLeft",
        Hat::Neutral => "-",
    }
}

fn dump(d: &mut HidDevice, mut args: Vec<String>) -> Result<()> {
    let seconds: Option<u64> = take_option(&mut args, "--seconds")?;
    let mut raw_left: usize = take_option(&mut args, "--raw")?.unwrap_or(0);
    reject_extra(&args)?;
    let bt = d.info.transport == Transport::Bluetooth;
    enable_full_reports(d)?;

    let start = Instant::now();
    let mut window = Instant::now();
    let mut last_print = Instant::now() - Duration::from_secs(1);
    let (mut count, mut rate, mut crc_errors, mut simple) = (0u32, 0u32, 0u32, 0u32);
    let mut buf = vec![0u8; d.info.input_len];
    let mut stdout = io::stdout().lock();
    loop {
        if seconds.is_some_and(|s| start.elapsed() >= Duration::from_secs(s)) {
            break;
        }
        let Some(n) = d.read_timeout(&mut buf, 250).map_err(|e| e.to_string())? else {
            continue;
        };
        let report = &buf[..n];
        if raw_left > 0 {
            raw_left -= 1;
            let hex: Vec<String> = report.iter().map(|b| format!("{b:02x}")).collect();
            writeln!(stdout, "{}", hex.join(" ")).ok();
            continue;
        }
        count += 1;
        if window.elapsed() >= Duration::from_secs(1) {
            rate = count;
            count = 0;
            window = Instant::now();
        }
        let state = match InputState::parse(report, bt) {
            Ok(s) => s,
            Err(ParseError::BadCrc) => {
                crc_errors += 1;
                continue;
            }
            Err(e) => return Err(format!("bad report: {e:?}")),
        };
        if state.format == Format::Simple {
            simple += 1;
        }
        if last_print.elapsed() < Duration::from_millis(50) {
            continue;
        }
        last_print = Instant::now();
        let pressed: Vec<&str> = input::button::NAMES
            .iter()
            .filter(|(bit, _)| state.buttons & bit != 0)
            .map(|(_, name)| *name)
            .collect();
        let touch = state
            .touch
            .iter()
            .filter(|t| t.active)
            .map(|t| format!("{}:{},{}", t.id, t.x, t.y))
            .collect::<Vec<_>>()
            .join(" ");
        write!(
            stdout,
            "\r{rate:4} Hz | L {:3},{:3} R {:3},{:3} | L2 {:3} R2 {:3} | dpad {:9} | gyro {:6},{:6},{:6} | touch {:14} | bat {:15} | crc err {crc_errors} | simple {simple} | {:<40}",
            state.left.0,
            state.left.1,
            state.right.0,
            state.right.1,
            state.l2,
            state.r2,
            hat_text(state.hat),
            state.gyro[0],
            state.gyro[1],
            state.gyro[2],
            touch,
            battery_text(state.battery),
            pressed.join(" ")
        )
        .ok();
        stdout.flush().ok();
    }
    writeln!(stdout).ok();
    Ok(())
}

/// Sends `out` with the framing the controller's transport needs.
fn send(d: &HidDevice, out: &Output) -> Result<()> {
    let common = out.common();
    let mut report = vec![0u8; d.info.output_len];
    match d.info.transport {
        Transport::Usb => {
            output::write_usb(&common, &mut report)
                .map_err(|_| format!("output report too small: {}", report.len()))?;
        }
        Transport::Bluetooth => {
            if report.len() < output::BT_LEN {
                return Err(format!("output report too small: {}", report.len()));
            }
            let mut bt = [0u8; output::BT_LEN];
            output::write_bt(&common, 0, &mut bt);
            report[..output::BT_LEN].copy_from_slice(&bt);
        }
    }
    d.write(&report).map_err(|e| format!("write failed: {e}"))
}

fn light(d: &mut HidDevice, mut args: Vec<String>) -> Result<()> {
    let player: Option<usize> = take_option(&mut args, "--player")?;
    let rgb = match args.as_slice() {
        [hex] => parse_hex_color(hex)?,
        [r, g, b] => Rgb {
            r: parse_num(r, "R")?,
            g: parse_num(g, "G")?,
            b: parse_num(b, "B")?,
        },
        _ => return Err("expected `R G B` or `#RRGGBB`".into()),
    };
    let player_leds = match player {
        None => None,
        Some(p @ 1..=5) => Some(PLAYER_PATTERNS[p - 1]),
        Some(_) => return Err("--player must be 1-5".into()),
    };
    send(
        d,
        &Output {
            lightbar: Some(rgb),
            release_lightbar: true,
            player_leds,
            ..Default::default()
        },
    )
}

fn trigger(d: &mut HidDevice, args: Vec<String>) -> Result<()> {
    let [side, kind, params @ ..] = args.as_slice() else {
        return Err("expected `trigger <left|right|both> <effect> ...`".into());
    };
    let n = |i: usize, name: &str| -> Result<u8> {
        params
            .get(i)
            .ok_or_else(|| format!("missing {name}"))
            .and_then(|v| parse_num(v, name))
    };
    let (effect, expected) = match kind.as_str() {
        "off" => (Ok(TriggerEffect::off()), 0),
        "feedback" => (
            TriggerEffect::feedback(n(0, "position")?, n(1, "strength")?),
            2,
        ),
        "weapon" => (
            TriggerEffect::weapon(n(0, "start")?, n(1, "end")?, n(2, "strength")?),
            3,
        ),
        "vibration" => (
            TriggerEffect::vibration(n(0, "position")?, n(1, "amplitude")?, n(2, "frequency")?),
            3,
        ),
        "raw" => {
            let mut bytes = [0u8; EFFECT_LEN];
            if params.len() != EFFECT_LEN {
                return Err(format!("raw needs {EFFECT_LEN} hex bytes"));
            }
            for (b, p) in bytes.iter_mut().zip(params) {
                *b = u8::from_str_radix(p.trim_start_matches("0x"), 16)
                    .map_err(|_| format!("bad hex byte `{p}`"))?;
            }
            (Ok(TriggerEffect::raw(bytes)), EFFECT_LEN)
        }
        other => return Err(format!("unknown effect `{other}`")),
    };
    if params.len() != expected {
        return Err(format!("`{kind}` takes {expected} values"));
    }
    let effect = effect.map_err(|_| "value out of range, see `sensoctl help`".to_string())?;
    let (left, right) = match side.as_str() {
        "left" => (Some(effect), None),
        "right" => (None, Some(effect)),
        "both" => (Some(effect), Some(effect)),
        other => return Err(format!("unknown side `{other}`")),
    };
    send(
        d,
        &Output {
            left_trigger: left,
            right_trigger: right,
            ..Default::default()
        },
    )
}

fn rumble(d: &mut HidDevice, mut args: Vec<String>) -> Result<()> {
    let ms: u64 = take_option(&mut args, "--ms")?.unwrap_or(500);
    let [left, right] = args.as_slice() else {
        return Err("expected `rumble <left> <right>`".into());
    };
    let vibration_v2 = d
        .get_feature(feature::FIRMWARE_ID)
        .ok()
        .and_then(|r| Firmware::parse(&r))
        .is_some_and(|f| f.uses_vibration_v2());
    let on = Output {
        rumble: Some((parse_num(left, "left")?, parse_num(right, "right")?)),
        vibration_v2,
        ..Default::default()
    };
    send(d, &on)?;
    std::thread::sleep(Duration::from_millis(ms));
    send(
        d,
        &Output {
            rumble: Some((0, 0)),
            ..on
        },
    )
}

/// Plays a sine on the voice coils over Bluetooth with report `0x32`,
/// alternating left and right every half second. Options try what the
/// controller may need first: `--volume` sends speaker and headphone volume
/// 100 unmuted, `--speaker-init` enables audio control, `--exact` writes
/// 142 bytes instead of padding to the collection's output length;
/// `--gap MS` pauses before the frames and sends the audio control block
/// again, as the engine must after a pause.
fn haptics_test(d: &mut HidDevice, mut args: Vec<String>) -> Result<()> {
    use senso_proto::haptics::{self, FRAME_BYTES, FRAME_SAMPLES, SAMPLE_RATE};
    if d.info.transport != Transport::Bluetooth {
        return Err("haptics test needs a Bluetooth controller".into());
    }
    let hz: f64 = take_option(&mut args, "--hz")?.unwrap_or(150.0);
    let ms: u64 = take_option(&mut args, "--ms")?.unwrap_or(3000);
    let take_flag = |args: &mut Vec<String>, name: &str| {
        let i = args.iter().position(|a| a == name);
        i.map(|i| args.remove(i)).is_some()
    };
    let volume = take_flag(&mut args, "--volume");
    let speaker_init = take_flag(&mut args, "--speaker-init");
    let exact = take_flag(&mut args, "--exact");
    let gap: u64 = take_option(&mut args, "--gap")?.unwrap_or(0);
    let prelude: u32 = take_option(&mut args, "--prelude")?.unwrap_or(0);
    let len = d.info.output_len;
    let mut seq = 0u8;
    let mut next_seq = || {
        let s = seq;
        seq = (seq + 1) & 0x0F;
        s
    };
    let write = |d: &HidDevice, r: &[u8]| -> Result<()> {
        let mut buf = vec![0u8; if exact { r.len() } else { len.max(r.len()) }];
        buf[..r.len()].copy_from_slice(r);
        d.write(&buf)
            .map_err(|e| format!("write {:#04x} failed: {e}", r[0]))
    };
    let state = |seq: u8, f0: u8, f1: u8, set: &[(usize, u8)]| {
        let mut r = [0u8; output::BT_LEN];
        r[..3].copy_from_slice(&[output::BT_ID, seq << 4, output::BT_TAG]);
        r[3] = f0;
        r[4] = f1;
        for &(i, v) in set {
            r[3 + i] = v;
        }
        senso_proto::crc::seal(senso_proto::crc::SEED_OUTPUT, &mut r);
        r
    };
    // Light blue, as the reference tool does first.
    write(
        d,
        &state(next_seq(), 0, 0x04, &[(44, 0), (45, 64), (46, 255)]),
    )?;
    if speaker_init {
        write(d, &state(next_seq(), 0x80, 0, &[(7, 0x08)]))?;
        println!("sent audio control enable");
    }
    if volume {
        write(
            d,
            &state(next_seq(), 0x30, 0x02, &[(4, 100), (5, 100), (9, 0)]),
        )?;
        println!("sent volume 100, unmuted");
    }
    let mut report = [0u8; haptics::BT_LEN];
    haptics::write_audio_control(next_seq(), &mut report);
    write(d, &report)?;
    let period = Duration::from_secs_f64(FRAME_SAMPLES as f64 / f64::from(SAMPLE_RATE));
    for counter in 0..prelude {
        haptics::write(next_seq(), counter as u8, &[0; FRAME_BYTES], &mut report);
        write(d, &report)?;
        std::thread::sleep(period);
    }
    if gap > 0 {
        std::thread::sleep(Duration::from_millis(gap));
        // The controller drops the haptic path after a pause: open it again.
        haptics::write_audio_control(next_seq(), &mut report);
        write(d, &report)?;
    }

    let frames = (ms as f64 / 1000.0 / period.as_secs_f64()) as u32;
    let mut next = Instant::now();
    let mut t = 0u64;
    for counter in 0..frames {
        let mut frame = [0i8; FRAME_BYTES];
        for pair in frame.as_chunks_mut::<2>().0 {
            let secs = t as f64 / f64::from(SAMPLE_RATE);
            let v = (100.0 * (2.0 * std::f64::consts::PI * hz * secs).sin()) as i8;
            let left = ((secs * 2.0) as u64).is_multiple_of(2);
            *pair = if left { [v, 0] } else { [0, v] };
            t += 1;
        }
        haptics::write(next_seq(), counter as u8, &frame, &mut report);
        write(d, &report)?;
        next += period;
        if let Some(w) = next.checked_duration_since(Instant::now()) {
            std::thread::sleep(w);
        }
    }
    for counter in 0..4u32 {
        haptics::write(
            next_seq(),
            (frames + counter) as u8,
            &[0; FRAME_BYTES],
            &mut report,
        );
        write(d, &report)?;
    }
    println!("sent {frames} haptic frames at {hz} Hz");
    Ok(())
}

fn reset(d: &mut HidDevice) -> Result<()> {
    send(
        d,
        &Output {
            left_trigger: Some(TriggerEffect::off()),
            right_trigger: Some(TriggerEffect::off()),
            lightbar: Some(Rgb { r: 0, g: 0, b: 64 }),
            release_lightbar: true,
            player_leds: Some(PLAYER_PATTERNS[0]),
            ..Default::default()
        },
    )
}

fn parse_num<T: std::str::FromStr>(s: &str, name: &str) -> Result<T> {
    s.parse().map_err(|_| format!("invalid {name}: `{s}`"))
}

fn parse_hex_color(s: &str) -> Result<Rgb> {
    let h = s.trim_start_matches('#');
    let v = u32::from_str_radix(h, 16).map_err(|_| format!("invalid colour `{s}`"))?;
    if h.len() != 6 {
        return Err(format!("invalid colour `{s}`"));
    }
    Ok(Rgb {
        r: (v >> 16) as u8,
        g: (v >> 8) as u8,
        b: v as u8,
    })
}

/// Removes `--name value` from `args` and parses the value.
fn take_option<T: std::str::FromStr>(args: &mut Vec<String>, name: &str) -> Result<Option<T>> {
    let Some(i) = args.iter().position(|a| a == name) else {
        return Ok(None);
    };
    if i + 1 >= args.len() {
        return Err(format!("{name} needs a value"));
    }
    let value = args.remove(i + 1);
    args.remove(i);
    parse_num(&value, name).map(Some)
}

fn reject_extra(args: &[String]) -> Result<()> {
    match args.first() {
        Some(a) => Err(format!("unexpected argument `{a}`")),
        None => Ok(()),
    }
}
