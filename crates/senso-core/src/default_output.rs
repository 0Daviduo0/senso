//! Keeps Windows' default audio output on the one the user chose.
//!
//! The virtual pad with audio is a wired controller, speaker included, and
//! Windows makes such a device the default output when it first sees it.
//! It also remembers it as the preferred output and moves back to it each
//! time it reappears; when the pad goes away, Windows falls back to some
//! other output, not always the one the user had.
//!
//! So a thread watches the default output for the engine's whole life and
//! remembers the last one the user picked, in `%LOCALAPPDATA%\Senso\
//! default-output.txt`, so the choice survives engine restarts. A change is
//! the user's unless it is a move to a "Wireless Controller" endpoint, or
//! Windows' fallback when such an endpoint disappears. For [`WATCH`] after
//! a pad is created, a move to it is set back to the remembered output; a
//! fallback after a pad is gone is set back at any time. Setting it back
//! also makes the remembered output the preferred one again. A choice made
//! while the engine was not running is not seen.
//!
//! Reading uses the documented `IMMDeviceEnumerator`. Setting uses
//! `IPolicyConfig`, undocumented but stable since Windows 7 and the
//! interface the Sound control panel, EarTrumpet and SoundSwitch use.
//! Both are called through their vtables, as windows-sys has no COM
//! wrappers.

use std::ffi::c_void;
use std::path::PathBuf;
use std::sync::OnceLock;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::{Duration, Instant};

use windows_sys::Win32::System::Com::StructuredStorage::{PROPVARIANT, PropVariantClear};
use windows_sys::Win32::System::Com::{
    CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree,
    CoUninitialize,
};
use windows_sys::core::{GUID, HRESULT};

use crate::log::log;

/// How long after creating the pad a move is undone.
const WATCH: Duration = Duration::from_secs(15);
/// Polling while a new pad may take over, and otherwise.
const POLL_FAST: Duration = Duration::from_millis(250);
const POLL_SLOW: Duration = Duration::from_secs(1);
/// Endpoint names of a DualSense, as "Speakers (Wireless Controller)".
const PAD_NAME: &str = "Wireless Controller";

const CLSID_MM_DEVICE_ENUMERATOR: GUID = GUID::from_u128(0xbcde0395_e52f_467c_8e3d_c4579291692e);
const IID_IMM_DEVICE_ENUMERATOR: GUID = GUID::from_u128(0xa95664d2_9614_4f35_a746_de8db63617e6);
const CLSID_POLICY_CONFIG: GUID = GUID::from_u128(0x870af99c_171d_4f9e_af0d_e63df40c2bc9);
const IID_IPOLICY_CONFIG: GUID = GUID::from_u128(0xf8679f50_850a_41cf_9c72_430f290290c8);
/// PKEY_Device_FriendlyName.
const FRIENDLY_NAME: PropertyKey = PropertyKey {
    fmtid: GUID::from_u128(0xa45c254e_df1c_4efd_8020_67d146a850e0),
    pid: 14,
};

const E_RENDER: i32 = 0;
/// eConsole, eMultimedia, eCommunications.
const ROLES: [i32; 3] = [0, 1, 2];
const VT_LPWSTR: u16 = 31;
const DEVICE_STATE_ACTIVE: u32 = 1;

#[repr(C)]
struct PropertyKey {
    fmtid: GUID,
    pid: u32,
}

/// A COM interface pointer, released on drop.
struct Com(*mut c_void);

impl Com {
    /// The `index`-th entry of the vtable.
    unsafe fn method(&self, index: usize) -> *const c_void {
        // SAFETY: the caller names a method the interface has.
        unsafe { *(*(self.0 as *const *const *const c_void)).add(index) }
    }
}

impl Drop for Com {
    fn drop(&mut self) {
        // SAFETY: IUnknown::Release, slot 2 of every interface.
        unsafe {
            let release: unsafe extern "system" fn(*mut c_void) -> u32 =
                std::mem::transmute(self.method(2));
            release(self.0);
        }
    }
}

fn create(clsid: &GUID, iid: &GUID) -> Option<Com> {
    let mut p = std::ptr::null_mut();
    // SAFETY: plain COM activation into a local pointer.
    let hr = unsafe { CoCreateInstance(clsid, std::ptr::null_mut(), CLSCTX_ALL, iid, &mut p) };
    (hr >= 0 && !p.is_null()).then_some(Com(p))
}

/// An audio endpoint: its NUL-terminated id and friendly name.
#[derive(Clone, PartialEq, Eq)]
struct Endpoint {
    id: Vec<u16>,
    name: String,
}

impl Endpoint {
    fn is_pad(&self) -> bool {
        self.name.contains(PAD_NAME)
    }
}

/// The default render endpoint for `role`.
fn default_output(enumerator: &Com, role: i32) -> Option<Endpoint> {
    // SAFETY: vtable calls with the documented IMMDeviceEnumerator and
    // IMMDevice signatures; every returned pointer is checked and freed.
    unsafe {
        let get_default: unsafe extern "system" fn(
            *mut c_void,
            i32,
            i32,
            *mut *mut c_void,
        ) -> HRESULT = std::mem::transmute(enumerator.method(4));
        let mut dev = std::ptr::null_mut();
        if get_default(enumerator.0, E_RENDER, role, &mut dev) < 0 || dev.is_null() {
            return None;
        }
        let dev = Com(dev);

        let get_id: unsafe extern "system" fn(*mut c_void, *mut *mut u16) -> HRESULT =
            std::mem::transmute(dev.method(5));
        let mut raw = std::ptr::null_mut();
        if get_id(dev.0, &mut raw) < 0 || raw.is_null() {
            return None;
        }
        let id = wide_to_vec(raw);
        CoTaskMemFree(raw as *const c_void);

        let open_store: unsafe extern "system" fn(*mut c_void, u32, *mut *mut c_void) -> HRESULT =
            std::mem::transmute(dev.method(4));
        let mut store = std::ptr::null_mut();
        let mut name = String::new();
        if open_store(dev.0, 0, &mut store) >= 0 && !store.is_null() {
            let store = Com(store);
            let get_value: unsafe extern "system" fn(
                *mut c_void,
                *const PropertyKey,
                *mut PROPVARIANT,
            ) -> HRESULT = std::mem::transmute(store.method(5));
            let mut value: PROPVARIANT = std::mem::zeroed();
            if get_value(store.0, &FRIENDLY_NAME, &mut value) >= 0 {
                // vt at offset 0, the string pointer at offset 8.
                let base = &value as *const PROPVARIANT as *const u8;
                if *(base as *const u16) == VT_LPWSTR {
                    let s = *(base.add(8) as *const *const u16);
                    if !s.is_null() {
                        let w = wide_to_vec(s);
                        name = String::from_utf16_lossy(&w[..w.len() - 1]);
                    }
                }
                PropVariantClear(&mut value);
            }
        }
        Some(Endpoint { id, name })
    }
}

/// Whether the endpoint `id` still exists and is enabled.
fn is_active(enumerator: &Com, id: &[u16]) -> bool {
    // SAFETY: IMMDeviceEnumerator::GetDevice (slot 5) and IMMDevice::GetState
    // (slot 6); `id` is NUL-terminated and the device is released.
    unsafe {
        let get_device: unsafe extern "system" fn(
            *mut c_void,
            *const u16,
            *mut *mut c_void,
        ) -> HRESULT = std::mem::transmute(enumerator.method(5));
        let mut dev = std::ptr::null_mut();
        if get_device(enumerator.0, id.as_ptr(), &mut dev) < 0 || dev.is_null() {
            return false;
        }
        let dev = Com(dev);
        let get_state: unsafe extern "system" fn(*mut c_void, *mut u32) -> HRESULT =
            std::mem::transmute(dev.method(6));
        let mut state = 0;
        get_state(dev.0, &mut state) >= 0 && state == DEVICE_STATE_ACTIVE
    }
}

/// Copies a NUL-terminated wide string, terminator included.
unsafe fn wide_to_vec(p: *const u16) -> Vec<u16> {
    let mut n = 0;
    // SAFETY: the caller passes a NUL-terminated string.
    unsafe {
        while *p.add(n) != 0 {
            n += 1;
        }
        std::slice::from_raw_parts(p, n + 1).to_vec()
    }
}

fn set_default(policy: &Com, id: &[u16], role: i32) -> bool {
    // SAFETY: IPolicyConfig::SetDefaultEndpoint(PCWSTR, ERole), slot 13;
    // `id` is NUL-terminated.
    unsafe {
        let set: unsafe extern "system" fn(*mut c_void, *const u16, i32) -> HRESULT =
            std::mem::transmute(policy.method(13));
        set(policy.0, id.as_ptr(), role) >= 0
    }
}

/// Asks of the watcher thread.
enum Ask {
    /// A pad with a speaker is about to be created; the reply comes once
    /// the outputs before it are read.
    PadComing(mpsc::Sender<()>),
}

static WATCHER: OnceLock<mpsc::Sender<Ask>> = OnceLock::new();

/// Starts the thread that remembers the user's output. Call once, early.
pub fn start() {
    let (tx, rx) = mpsc::channel();
    let spawned = std::thread::Builder::new()
        .name("senso-default-output".into())
        .spawn(move || watch(&rx));
    if spawned.is_ok() {
        let _ = WATCHER.set(tx);
    }
}

/// Returns once the default outputs are read: create the pad right after.
pub fn guard() {
    let Some(watcher) = WATCHER.get() else {
        return;
    };
    let (ready, wait) = mpsc::channel();
    if watcher.send(Ask::PadComing(ready)).is_ok() {
        // The read must come before the pad; it takes milliseconds.
        let _ = wait.recv_timeout(Duration::from_secs(2));
    }
}

fn watch(asks: &mpsc::Receiver<Ask>) {
    // SAFETY: this thread's own COM apartment, closed below.
    let hr = unsafe { CoInitializeEx(std::ptr::null(), COINIT_MULTITHREADED as u32) };
    if hr < 0 {
        log!("default output: COM unavailable");
        return;
    }
    match (
        create(&CLSID_MM_DEVICE_ENUMERATOR, &IID_IMM_DEVICE_ENUMERATOR),
        create(&CLSID_POLICY_CONFIG, &IID_IPOLICY_CONFIG),
    ) {
        (Some(enumerator), Some(policy)) => Watcher::new(enumerator, policy).run(asks),
        _ => log!("default output: audio policy unavailable"),
    }
    // SAFETY: pairs with the CoInitializeEx above; every Com is dropped.
    unsafe { CoUninitialize() };
}

struct Watcher {
    enumerator: Com,
    policy: Com,
    /// The user's output per role, as saved.
    chosen: [Option<Endpoint>; 3],
    /// The default per role at the last poll; `None` before the first.
    last: [Option<Endpoint>; 3],
    /// Until when a move to a pad is undone.
    watch_until: Option<Instant>,
}

impl Watcher {
    fn new(enumerator: Com, policy: Com) -> Self {
        let chosen = load();
        if let Some(e) = chosen.iter().flatten().next() {
            log!("default output: remembered {}", e.name);
        }
        Self {
            enumerator,
            policy,
            chosen,
            last: [None, None, None],
            watch_until: None,
        }
    }

    fn run(mut self, asks: &mpsc::Receiver<Ask>) {
        let mut first = true;
        loop {
            let watching = self.watch_until.is_some_and(|t| Instant::now() < t);
            let poll = if watching { POLL_FAST } else { POLL_SLOW };
            match asks.recv_timeout(poll) {
                Ok(Ask::PadComing(ready)) => {
                    self.poll(first);
                    first = false;
                    // No choice seen yet: keep what is there now.
                    for (chosen, now) in self.chosen.iter_mut().zip(&self.last) {
                        if chosen.is_none() {
                            *chosen = now.clone().filter(|e| !e.is_pad());
                        }
                    }
                    save(&self.chosen);
                    self.watch_until = Some(Instant::now() + WATCH);
                    let _ = ready.send(());
                }
                Err(RecvTimeoutError::Timeout) => {
                    self.poll(first);
                    first = false;
                }
                Err(RecvTimeoutError::Disconnected) => return,
            }
        }
    }

    /// Reads the defaults and acts on what changed since the last poll.
    /// The first poll after start only records: who made that choice is
    /// unknown.
    fn poll(&mut self, first: bool) {
        let watching = self.watch_until.is_some_and(|t| Instant::now() < t);
        let mut changed = false;
        for (i, role) in ROLES.into_iter().enumerate() {
            let Some(now) = default_output(&self.enumerator, role) else {
                continue;
            };
            let last = self.last[i].replace(now.clone());
            if first || last.as_ref() == Some(&now) {
                if first && self.chosen[i].is_none() && !now.is_pad() {
                    self.chosen[i] = Some(now);
                    changed = true;
                }
                continue;
            }
            let chosen = self.chosen[i].clone();
            if now.is_pad() {
                // Windows moved to a new pad.
                if let Some(chosen) = chosen.filter(|_| watching) {
                    self.restore(i, &chosen, &format!("{} took over", now.name));
                }
                continue;
            }
            let pad_gone = last
                .as_ref()
                .is_some_and(|l| l.is_pad() && !is_active(&self.enumerator, &l.id));
            if pad_gone {
                // Windows' fallback after the pad went away.
                if let Some(chosen) = chosen.filter(|c| c.id != now.id) {
                    self.restore(
                        i,
                        &chosen,
                        &format!("pad gone, Windows picked {}", now.name),
                    );
                }
            } else if chosen.as_ref() != Some(&now) {
                log!("default output: user picked {}", now.name);
                self.chosen[i] = Some(now);
                changed = true;
            }
        }
        if changed {
            save(&self.chosen);
        }
    }

    fn restore(&mut self, i: usize, chosen: &Endpoint, why: &str) {
        if set_default(&self.policy, &chosen.id, ROLES[i]) {
            log!("default output: {why}, back to {}", chosen.name);
            self.last[i] = Some(chosen.clone());
        } else {
            log!("default output: {why}, could not restore {}", chosen.name);
        }
    }
}

fn store_path() -> Option<PathBuf> {
    let base = std::env::var_os("LOCALAPPDATA")?;
    Some(PathBuf::from(base).join("Senso").join("default-output.txt"))
}

/// One line per role: role number, endpoint id, name, tab-separated.
fn load() -> [Option<Endpoint>; 3] {
    let mut out = [None, None, None];
    let Some(text) = store_path().and_then(|p| std::fs::read_to_string(p).ok()) else {
        return out;
    };
    for line in text.lines() {
        let mut parts = line.splitn(3, '\t');
        let (Some(role), Some(id), Some(name)) = (parts.next(), parts.next(), parts.next()) else {
            continue;
        };
        let Some(slot) = role.parse::<usize>().ok().and_then(|r| out.get_mut(r)) else {
            continue;
        };
        let mut id: Vec<u16> = id.encode_utf16().collect();
        id.push(0);
        *slot = Some(Endpoint {
            id,
            name: name.to_owned(),
        });
    }
    out
}

fn save(chosen: &[Option<Endpoint>; 3]) {
    let Some(path) = store_path() else {
        return;
    };
    let mut text = String::new();
    for (role, e) in chosen.iter().enumerate() {
        if let Some(e) = e {
            let id = String::from_utf16_lossy(&e.id[..e.id.len() - 1]);
            text.push_str(&format!("{role}\t{id}\t{}\n", e.name));
        }
    }
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if std::fs::write(&path, text).is_err() {
        log!("default output: could not save {}", path.display());
    }
}
