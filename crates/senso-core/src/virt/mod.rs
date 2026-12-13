//! Virtual wired DualSense or DualShock 4, served over USB/IP to the
//! usbip-win2 driver.
//!
//! The engine is the USB device: it listens on a loopback port, asks the
//! driver to attach it, and answers every URB itself. Windows loads its
//! own HID driver on top, so games see an ordinary wired DualSense.
//!
//! ```text
//! game ─ HID ─► usbip-win2 ─ TCP 127.0.0.1 ─► session thread
//!   ◄── input: push_input() completes a waiting interrupt-IN URB
//!   ──► output: interrupt OUT / SET_REPORT ─► on_output callback
//! ```
//!
//! An input report completes a pending interrupt-IN URB as soon as it
//! arrives; with no URB pending it is kept and returned by the next one.
//!
//! With the audio layout the pad also has the wired controller's speaker
//! (isochronous OUT, where games put HD haptics on channels 3-4) and
//! microphone (isochronous IN, fed by [`VirtualPad::push_mic`], silent
//! otherwise). A host controller
//! moves one isochronous packet per millisecond, and Windows' USB audio
//! driver keeps its clock by that pace, so the pacer thread completes each
//! isochronous URB only when its packets would have been sent. The speaker
//! samples themselves go to the audio sink as soon as they arrive.

mod descriptors;
mod mic;
pub mod vhci;
mod wire;

use std::collections::VecDeque;
use std::io::{self, BufReader, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use senso_proto::Model;
use senso_proto::input::USB_LEN as INPUT_LEN;

use self::descriptors as d;
use self::wire::{Command, IsoPacket, Submit};
use crate::log::log;

pub use self::descriptors::SERIAL_PREFIX;

const BUSID: &str = "1-1";

/// How long a detached pad waits for the driver to close the connection.
const DETACH_TIMEOUT: Duration = Duration::from_secs(3);

/// Called with each output report the game writes, in the wired layout:
/// `0x02` for a DualSense, `0x05` for a DualShock 4.
pub type OutputSink = Box<dyn Fn(&[u8]) + Send + Sync>;

/// What happens on the virtual speaker.
pub enum AudioEvent<'a> {
    /// PCM written by the host: 4 channels, 16-bit LE, 48 kHz.
    Speaker(&'a [u8]),
    /// The host closed the speaker stream.
    SpeakerStopped,
    /// The host set the speaker's volume (1/256 dB) or mute.
    SpeakerVolume { volume: i16, mute: bool },
    /// The host opened (`true`) or closed the microphone stream.
    Mic(bool),
}

/// Called with the virtual speaker's audio. Giving one selects the audio
/// layout.
pub type AudioSink = Box<dyn Fn(AudioEvent) + Send + Sync>;

/// An isochronous URB that completes at `due`, with its reply ready.
struct Held {
    seq: u32,
    due: Instant,
    reply: Vec<u8>,
}

/// Audio class settings the host may read back.
#[derive(Clone, Copy)]
struct Unit {
    mute: u8,
    volume: i16,
}

const VOLUME_MIN: i16 = -60 * 256;
const VOLUME_MAX: i16 = 0;
const VOLUME_RES: i16 = 256;

/// Feature reports the virtual controller answers with, already in their
/// wired form (see `senso_proto::bridge::usb_feature`).
#[derive(Default, Clone)]
pub struct Features {
    reports: Vec<Vec<u8>>,
}

impl Features {
    pub fn insert(&mut self, report: &[u8]) {
        let Some(&id) = report.first() else { return };
        self.reports.retain(|r| r[0] != id);
        self.reports.push(report.to_vec());
    }

    fn get(&self, id: u8) -> Option<&[u8]> {
        self.reports.iter().find(|r| r[0] == id).map(|r| &r[..])
    }
}

struct Connection {
    stream: TcpStream,
    buf: Vec<u8>,
    /// Interrupt-IN URBs waiting for input, oldest first.
    waiting: VecDeque<u32>,
}

impl Connection {
    fn reply(&mut self, seq: u32, status: i32, actual: u32, data: &[u8]) {
        let mut buf = std::mem::take(&mut self.buf);
        wire::ret_submit(&mut buf, seq, status, actual, data);
        self.send(&buf);
        self.buf = buf;
    }

    fn send(&mut self, bytes: &[u8]) {
        if let Err(e) = self.stream.write_all(bytes) {
            log!("virtual controller: send failed: {e}");
            let _ = self.stream.shutdown(Shutdown::Both);
        }
    }
}

struct State {
    input: [u8; INPUT_LEN],
    /// `input` has not been returned to the game yet.
    fresh: bool,
    idle: u8,
    conn: Option<Connection>,
    /// Isochronous URBs waiting for their time.
    held: Vec<Held>,
    /// When the last held packet of each endpoint completes.
    cursor: [Option<Instant>; 3],
    /// Alternate setting of each interface.
    alt: [u8; 4],
    units: [Unit; 2],
}

struct Shared {
    serial: String,
    devnum: u32,
    layout: &'static d::Layout,
    /// Frame numbers count milliseconds from here.
    epoch: Instant,
    state: Mutex<State>,
    mic: Mutex<mic::MicQueue>,
    features: Mutex<Features>,
    on_output: OutputSink,
    on_audio: Option<AudioSink>,
    stop: AtomicBool,
    /// Virtual hub port once attached, 0 before.
    hub_port: AtomicI32,
}

impl Shared {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn mic(&self) -> MutexGuard<'_, mic::MicQueue> {
        self.mic.lock().unwrap_or_else(|e| e.into_inner())
    }
}

/// A virtual DualSense, present while this value lives.
pub struct VirtualPad {
    shared: Arc<Shared>,
    port: u16,
    server: Option<JoinHandle<()>>,
    attach: Option<JoinHandle<()>>,
    pacer: Option<JoinHandle<()>>,
}

/// Distinguishes the serials of pads created during one run.
static NEXT_DEVNUM: AtomicU32 = AtomicU32::new(1);

impl VirtualPad {
    /// Starts serving and asks the driver to attach. Returns at once; the
    /// device appears in Windows a moment later. With `on_audio` the pad
    /// is the full composite controller, speaker and microphone included;
    /// a DualShock 4 is always HID only.
    pub fn create(
        model: Model,
        features: Features,
        on_output: OutputSink,
        on_audio: Option<AudioSink>,
    ) -> io::Result<Self> {
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let port = listener.local_addr()?.port();
        let devnum = NEXT_DEVNUM.fetch_add(1, Ordering::Relaxed);
        let layout = match model {
            Model::DualShock4 => &d::DS4,
            Model::DualSense if on_audio.is_some() => &d::AUDIO,
            Model::DualSense => &d::HID_ONLY,
        };
        let on_audio = on_audio.filter(|_| layout.audio);
        let shared = Arc::new(Shared {
            serial: format!("{SERIAL_PREFIX}{}{devnum}", layout.serial_tag),
            devnum,
            layout,
            epoch: Instant::now(),
            state: Mutex::new(State {
                input: match model {
                    Model::DualSense => senso_proto::bridge::idle_input(),
                    Model::DualShock4 => senso_proto::ds4::idle_input(),
                },
                fresh: true,
                idle: 0,
                conn: None,
                held: Vec::new(),
                cursor: [None; 3],
                alt: [0; 4],
                units: [Unit {
                    mute: 0,
                    volume: VOLUME_MAX,
                }; 2],
            }),
            mic: Mutex::new(mic::MicQueue::default()),
            features: Mutex::new(features),
            on_output,
            on_audio,
            stop: AtomicBool::new(false),
            hub_port: AtomicI32::new(0),
        });
        let server = {
            let s = shared.clone();
            std::thread::Builder::new()
                .name("senso-usbip".into())
                .spawn(move || serve(&s, listener))?
        };
        let attach = {
            let s = shared.clone();
            std::thread::Builder::new()
                .name("senso-attach".into())
                .spawn(move || match vhci::attach(port, BUSID) {
                    Ok(p) => {
                        s.hub_port.store(p, Ordering::Release);
                        log!("virtual controller {} attached on port {p}", s.serial);
                        if s.stop.load(Ordering::Acquire) {
                            // Dropped while attaching: undo.
                            let _ = vhci::detach(p);
                        }
                    }
                    Err(e) => log!("virtual controller {}: attach failed: {e}", s.serial),
                })?
        };
        let pacer = if layout.audio {
            let s = shared.clone();
            Some(
                std::thread::Builder::new()
                    .name("senso-iso".into())
                    .spawn(move || pacer(&s))?,
            )
        } else {
            None
        };
        Ok(Self {
            shared,
            port,
            server: Some(server),
            attach: Some(attach),
            pacer,
        })
    }

    /// True while the host has muted the virtual microphone.
    pub fn mic_muted(&self) -> bool {
        self.shared.state().units[1].mute != 0
    }

    /// Queues microphone audio, mono 16-bit at 48 kHz, for the host.
    pub fn push_mic(&self, mono: &[i16]) {
        self.shared.mic().push(mono);
    }

    /// Sends one wired input report (`0x01`, 64 bytes) to the game.
    pub fn push_input(&self, report: &[u8; INPUT_LEN]) {
        let mut st = self.shared.state();
        st.input = *report;
        let State {
            input, conn, fresh, ..
        } = &mut *st;
        match conn
            .as_mut()
            .and_then(|c| c.waiting.pop_front().map(|seq| (c, seq)))
        {
            Some((c, seq)) => {
                c.reply(seq, 0, INPUT_LEN as u32, &input[..]);
                *fresh = false;
            }
            None => *fresh = true,
        }
    }

    /// True while the driver is connected.
    pub fn connected(&self) -> bool {
        self.shared.state().conn.is_some()
    }
}

impl Drop for VirtualPad {
    fn drop(&mut self) {
        let start = std::time::Instant::now();
        self.shared.stop.store(true, Ordering::Release);
        if let Some(t) = self.attach.take() {
            let _ = t.join();
        }
        let hub_port = self.shared.hub_port.load(Ordering::Acquire);
        if hub_port > 0
            && let Err(e) = vhci::detach(hub_port)
        {
            log!(
                "virtual controller {}: detach failed: {e}",
                self.shared.serial
            );
        }
        // The driver unlinks its pending URBs and closes the connection
        // itself. Cutting the socket first would leave it waiting for the
        // unlink replies until its own timeout, about two seconds.
        if hub_port > 0 {
            while self.connected() && start.elapsed() < DETACH_TIMEOUT {
                std::thread::sleep(Duration::from_millis(5));
            }
        }
        let detached = start.elapsed().as_millis();
        if let Some(c) = self.shared.state().conn.as_ref() {
            let _ = c.stream.shutdown(Shutdown::Both);
        }
        if let Some(t) = self.pacer.take() {
            let _ = t.join();
        }
        if let Some(t) = self.server.take() {
            // Wake the accept loop if it is still waiting. Only then: on
            // Windows a connect to a closed loopback port takes ~2 s to fail.
            if !t.is_finished() {
                let addr = (std::net::Ipv4Addr::LOCALHOST, self.port).into();
                let _ = TcpStream::connect_timeout(&addr, Duration::from_millis(200));
            }
            let _ = t.join();
        }
        log!(
            "virtual controller {} removed ({detached} ms detach, {} ms total)",
            self.shared.serial,
            start.elapsed().as_millis()
        );
    }
}

/// Accepts connections until the pad is dropped. The driver first lists
/// devices or imports right away; after an import the same thread serves
/// the connection until it closes.
fn serve(s: &Arc<Shared>, listener: TcpListener) {
    for stream in listener.incoming() {
        if s.stop.load(Ordering::Acquire) {
            break;
        }
        let Ok(mut stream) = stream else { continue };
        if !stream.peer_addr().is_ok_and(|a| a.ip().is_loopback()) {
            continue;
        }
        match handshake(s, &mut stream) {
            Ok(true) => {
                session(s, stream);
                // Attached once: when the driver lets go, the pad is done.
                break;
            }
            Ok(false) => {}
            Err(e) => log!("virtual controller {}: handshake: {e}", s.serial),
        }
    }
}

fn record(s: &Shared) -> wire::DeviceRecord<'static> {
    wire::DeviceRecord {
        busid: BUSID,
        busnum: 1,
        devnum: s.devnum,
        speed: d::SPEED_HIGH,
        vendor: d::VID,
        product: s.layout.product,
        bcd_device: d::BCD_DEVICE,
        num_interfaces: s.layout.num_interfaces,
    }
}

/// Answers one operation. `Ok(true)` when the device was imported.
fn handshake(s: &Shared, stream: &mut TcpStream) -> io::Result<bool> {
    use std::io::Read;
    stream.set_read_timeout(Some(Duration::from_secs(5)))?;
    let mut op = [0u8; 8];
    stream.read_exact(&mut op)?;
    let mut out = Vec::with_capacity(512);
    match u16::from_be_bytes([op[2], op[3]]) {
        wire::OP_REQ_DEVLIST => {
            wire::op_header(&mut out, wire::OP_REP_DEVLIST, wire::ST_OK);
            out.extend_from_slice(&1u32.to_be_bytes());
            wire::device_record(&mut out, &record(s));
            for i in s.layout.interfaces {
                out.extend_from_slice(i);
                out.push(0); // padding
            }
            stream.write_all(&out)?;
            Ok(false)
        }
        wire::OP_REQ_IMPORT => {
            let mut busid = [0u8; 32];
            stream.read_exact(&mut busid)?;
            let end = busid.iter().position(|&b| b == 0).unwrap_or(32);
            if &busid[..end] != BUSID.as_bytes() {
                wire::op_header(&mut out, wire::OP_REP_IMPORT, wire::ST_NA);
                stream.write_all(&out)?;
                return Ok(false);
            }
            wire::op_header(&mut out, wire::OP_REP_IMPORT, wire::ST_OK);
            wire::device_record(&mut out, &record(s));
            stream.write_all(&out)?;
            Ok(true)
        }
        other => Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("unknown operation {other:#06x}"),
        )),
    }
}

fn session(s: &Shared, stream: TcpStream) {
    let _ = stream.set_read_timeout(None);
    let _ = stream.set_nodelay(true);
    let Ok(writer) = stream.try_clone() else {
        return;
    };
    s.state().conn = Some(Connection {
        stream: writer,
        buf: Vec::with_capacity(256),
        waiting: VecDeque::new(),
    });
    log!("virtual controller {}: driver connected", s.serial);

    let mut r = BufReader::with_capacity(16 * 1024, stream);
    loop {
        match wire::read_command(&mut r) {
            Ok(Some(Command::Submit(u))) => submit(s, u),
            Ok(Some(Command::Unlink { seq, victim })) => unlink(s, seq, victim),
            Ok(None) => break,
            Err(e) => {
                if !s.stop.load(Ordering::Acquire) {
                    log!("virtual controller {}: {e}", s.serial);
                }
                break;
            }
        }
    }
    let alt = {
        let mut st = s.state();
        st.conn = None;
        st.held.clear();
        st.cursor = [None; 3];
        std::mem::take(&mut st.alt)
    };
    if let Some(a) = &s.on_audio {
        if alt[d::IF_SPEAKER as usize] != 0 {
            a(AudioEvent::SpeakerStopped);
        }
        if alt[d::IF_MIC as usize] != 0 {
            s.mic().clear();
            a(AudioEvent::Mic(false));
        }
    }
    if !s.stop.load(Ordering::Acquire) {
        log!("virtual controller {}: driver disconnected", s.serial);
    }
}

/// Completes held isochronous URBs when their time comes. Runs for the
/// life of an audio pad; `thread::sleep` uses a high resolution timer on
/// Windows, so the pace holds to well under a millisecond.
fn pacer(s: &Shared) {
    while !s.stop.load(Ordering::Acquire) {
        let next = {
            let mut st = s.state();
            let now = Instant::now();
            let State { held, conn, .. } = &mut *st;
            // In submission order, so replies keep their sequence.
            let mut i = 0;
            while i < held.len() {
                if held[i].due <= now {
                    let h = held.remove(i);
                    if let Some(c) = conn.as_mut() {
                        c.send(&h.reply);
                    }
                } else {
                    i += 1;
                }
            }
            held.iter().map(|h| h.due).min()
        };
        let wait = next
            .map(|t| t.saturating_duration_since(Instant::now()))
            .unwrap_or(Duration::from_millis(2))
            .min(Duration::from_millis(2));
        std::thread::sleep(wait);
    }
}

fn unlink(s: &Shared, seq: u32, victim: u32) {
    let mut st = s.state();
    let held = st.held.iter().position(|h| h.seq == victim);
    if let Some(i) = held {
        st.held.remove(i);
    }
    let Some(c) = st.conn.as_mut() else { return };
    let mut found = held.is_some();
    if let Some(i) = c.waiting.iter().position(|&q| q == victim) {
        c.waiting.remove(i);
        found = true;
    }
    let status = if found { wire::ECONNRESET } else { 0 };
    if let Err(e) = c.stream.write_all(&wire::ret_unlink(seq, status)) {
        log!("virtual controller: send failed: {e}");
    }
}

/// Holds an isochronous URB until its packets have had their time, one
/// per millisecond after those already held on the same endpoint.
fn hold(s: &Shared, u: &Submit, data: &[u8], actual: impl Fn(usize) -> u32) {
    let mut st = s.state();
    let now = Instant::now();
    let ep = u.ep as usize;
    // A cursor in the past means the stream paused: start again from now.
    let start = st.cursor[ep].filter(|&c| c > now).unwrap_or(now);
    let due = start + Duration::from_millis(u.packets.len() as u64);
    st.cursor[ep] = Some(due);
    let frame = start.duration_since(s.epoch).as_millis() as u32;
    let mut reply = Vec::with_capacity(wire::HEADER + data.len() + 16 * u.packets.len());
    wire::ret_submit_iso(&mut reply, u.seq, frame, &u.packets, actual, data);
    st.held.push(Held {
        seq: u.seq,
        due,
        reply,
    });
}

fn submit(s: &Shared, u: Submit) {
    match (u.ep, u.dir) {
        (d::EP_SPEAKER, wire::DIR_OUT) if s.layout.audio && !u.packets.is_empty() => {
            if let Some(a) = &s.on_audio {
                for p in &u.packets {
                    let (o, n) = (p.offset as usize, p.length as usize);
                    if n > 0 {
                        a(AudioEvent::Speaker(&u.data[o..o + n]));
                    }
                }
            }
            hold(s, &u, &[], |i| u.packets[i].length);
        }
        (d::EP_MIC, wire::DIR_IN) if s.layout.audio && !u.packets.is_empty() => {
            let size = |p: &IsoPacket| p.length.min(d::MIC_PACKET);
            let total: u32 = u.packets.iter().map(size).sum();
            let mut pcm = vec![0u8; total as usize];
            let unit = s.state().units[1];
            s.mic()
                .fill(&mut pcm, mic::gain(unit.volume, unit.mute != 0));
            hold(s, &u, &pcm, |i| size(&u.packets[i]));
        }
        (0, dir) => {
            let answer = control(s, &u);
            let mut st = s.state();
            let Some(c) = st.conn.as_mut() else { return };
            match answer {
                Some(data) if dir == wire::DIR_IN => {
                    let n = data.len().min(u.length as usize);
                    c.reply(u.seq, 0, n as u32, &data[..n]);
                }
                Some(_) => c.reply(u.seq, 0, u.data.len() as u32, &[]),
                None => c.reply(u.seq, wire::EPIPE, 0, &[]),
            }
        }
        (d::EP_INPUT, wire::DIR_IN) => {
            let mut st = s.state();
            let State {
                input, fresh, conn, ..
            } = &mut *st;
            let Some(c) = conn.as_mut() else { return };
            if *fresh {
                *fresh = false;
                c.reply(u.seq, 0, INPUT_LEN as u32, &input[..]);
            } else {
                c.waiting.push_back(u.seq);
            }
        }
        (d::EP_OUTPUT, wire::DIR_OUT) => {
            if let Some(c) = s.state().conn.as_mut() {
                c.reply(u.seq, 0, u.data.len() as u32, &[]);
            }
            (s.on_output)(&u.data);
        }
        _ => {
            log!(
                "virtual controller: URB on unknown endpoint {} dir {}",
                u.ep,
                u.dir
            );
            if let Some(c) = s.state().conn.as_mut() {
                c.reply(u.seq, wire::EPIPE, 0, &[]);
            }
        }
    }
}

/// Answers a control transfer: the data for IN, empty for OUT, `None` to
/// stall.
fn control(s: &Shared, u: &Submit) -> Option<Vec<u8>> {
    let [request_type, request, v0, v1, i0, i1, _, _] = u.setup;
    let value = u16::from_le_bytes([v0, v1]);
    let kind = (request_type >> 5) & 3;
    let recipient = request_type & 0x1F;
    let to_hid = recipient == 1 && i0 == s.layout.if_hid;
    let audio = s.layout.audio;
    match (kind, request) {
        // Standard requests.
        (0, 0x00) => Some(vec![0, 0]), // GET_STATUS
        (0, 0x0B) if recipient == 1 => set_interface(s, i0, value as u8),
        (0, 0x01 | 0x03 | 0x05 | 0x09) => Some(Vec::new()), // features, address, config
        (0, 0x06) => descriptor(s, (value >> 8) as u8, value as u8, to_hid),
        (0, 0x08) => Some(vec![1]), // GET_CONFIGURATION
        (0, 0x0A) => Some(vec![*s.state().alt.get(i0 as usize)?]), // GET_INTERFACE
        // HID class requests.
        (1, _) if to_hid => hid_request(s, request, value, &u.data),
        // Audio class requests to a feature unit of interface 0.
        (1, _) if audio && recipient == 1 && i0 == 0 => {
            unit_request(s, i1, request, value, &u.data)
        }
        // Sampling frequency of a streaming endpoint: fixed at 48 kHz.
        (1, 0x01) if audio && recipient == 2 => Some(Vec::new()),
        (1, 0x81..=0x84) if audio && recipient == 2 => Some(vec![0x80, 0xBB, 0x00]),
        _ => None,
    }
}

fn set_interface(s: &Shared, interface: u8, alt: u8) -> Option<Vec<u8>> {
    let valid = match interface {
        i if i == s.layout.if_hid => alt == 0,
        0 => s.layout.audio && alt == 0,
        d::IF_SPEAKER | d::IF_MIC => s.layout.audio && alt <= 1,
        _ => false,
    };
    if !valid {
        return None;
    }
    let before = std::mem::replace(&mut s.state().alt[interface as usize], alt);
    if interface == d::IF_SPEAKER && before != alt {
        log!(
            "virtual controller {}: speaker {}",
            s.serial,
            if alt == 1 { "streaming" } else { "stopped" }
        );
        if alt == 0
            && let Some(a) = &s.on_audio
        {
            a(AudioEvent::SpeakerStopped);
        }
    }
    if interface == d::IF_MIC && before != alt {
        log!(
            "virtual controller {}: microphone {}",
            s.serial,
            if alt == 1 { "open" } else { "closed" }
        );
        s.mic().clear();
        if let Some(a) = &s.on_audio {
            a(AudioEvent::Mic(alt == 1));
        }
    }
    Some(Vec::new())
}

/// UAC 1.0 requests to feature units 2 (speaker) and 5 (microphone):
/// mute (selector 1) and master volume (selector 2). The values are kept
/// and read back. The speaker's go to the audio sink, for the controller's
/// own speaker; haptics must not follow them.
fn unit_request(s: &Shared, unit: u8, request: u8, value: u16, data: &[u8]) -> Option<Vec<u8>> {
    let index = match unit {
        d::UNIT_SPEAKER => 0,
        d::UNIT_MIC => 1,
        _ => return None,
    };
    let (selector, channel) = ((value >> 8) as u8, value as u8);
    if channel != 0 {
        return None;
    }
    let mut st = s.state();
    let u = &mut st.units[index];
    match (selector, request) {
        (1 | 2, 0x01) => {
            if selector == 1 {
                u.mute = *data.first()?;
            } else {
                u.volume = i16::from_le_bytes([*data.first()?, *data.get(1)?]);
            }
            let set = *u;
            drop(st);
            if index == 0
                && let Some(a) = &s.on_audio
            {
                a(AudioEvent::SpeakerVolume {
                    volume: set.volume,
                    mute: set.mute != 0,
                });
            }
            Some(Vec::new())
        }
        (1, 0x81) => Some(vec![u.mute]),
        (2, 0x81) => Some(u.volume.to_le_bytes().to_vec()),
        (2, 0x82) => Some(VOLUME_MIN.to_le_bytes().to_vec()),
        (2, 0x83) => Some(VOLUME_MAX.to_le_bytes().to_vec()),
        (2, 0x84) => Some(VOLUME_RES.to_le_bytes().to_vec()),
        _ => None,
    }
}

fn descriptor(s: &Shared, kind: u8, index: u8, to_hid: bool) -> Option<Vec<u8>> {
    match kind {
        1 => Some(s.layout.device.to_vec()),
        2 => Some(s.layout.configuration.to_vec()),
        3 => d::string(s.layout, index, &s.serial),
        0x21 if to_hid => Some(s.layout.hid.to_vec()),
        0x22 if to_hid => Some(s.layout.report_descriptor.to_vec()),
        _ => None,
    }
}

fn hid_request(s: &Shared, request: u8, value: u16, data: &[u8]) -> Option<Vec<u8>> {
    let (kind, id) = ((value >> 8) as u8, value as u8);
    match request {
        // GET_REPORT
        0x01 => match kind {
            1 => Some(s.state().input.to_vec()),
            3 => {
                let f = s.features.lock().unwrap_or_else(|e| e.into_inner());
                let r = f.get(id).map(<[u8]>::to_vec);
                if r.is_none() {
                    log!("virtual controller: feature report {id:#04x} not available");
                }
                r
            }
            _ => None,
        },
        0x02 => Some(vec![s.state().idle]), // GET_IDLE
        0x03 => Some(vec![1]),              // GET_PROTOCOL: report
        // SET_REPORT
        0x09 => {
            if kind == 2 {
                (s.on_output)(data);
            }
            Some(Vec::new())
        }
        0x0A => {
            s.state().idle = (value >> 8) as u8; // SET_IDLE
            Some(Vec::new())
        }
        0x0B => Some(Vec::new()), // SET_PROTOCOL
        _ => None,
    }
}
