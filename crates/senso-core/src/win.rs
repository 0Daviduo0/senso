//! Small Win32 helpers shared by the engine and the tray.

use std::io;
use std::ptr::{null, null_mut};

use windows_sys::Win32::Devices::DeviceAndDriverInstallation::{
    CM_GET_DEVICE_INTERFACE_LIST_PRESENT, CM_Get_Device_IDW, CM_Get_Device_Interface_List_SizeW,
    CM_Get_Device_Interface_ListW, CM_Get_Device_Interface_PropertyW, CM_Get_Parent,
    CM_LOCATE_DEVNODE_NORMAL, CM_Locate_DevNodeW, CR_BUFFER_SMALL, CR_SUCCESS,
};
use windows_sys::Win32::Devices::Properties::DEVPROP_TYPE_STRING;
use windows_sys::Win32::Foundation::{CloseHandle, DEVPROPKEY, HANDLE, HWND, INVALID_HANDLE_VALUE};
use windows_sys::Win32::Storage::FileSystem::{
    CreateFileW, FILE_ATTRIBUTE_NORMAL, FILE_SHARE_READ, FILE_SHARE_WRITE, GetFileVersionInfoSizeW,
    GetFileVersionInfoW, OPEN_EXISTING, QueryDosDeviceW, VS_FIXEDFILEINFO, VerQueryValueW,
};
use windows_sys::Win32::System::IO::DeviceIoControl;
use windows_sys::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_APP};
use windows_sys::core::GUID;

/// Device interfaces changed: rescan soon.
pub const WM_APP_DEVICES: u32 = WM_APP + 1;
/// A controller's status changed: refresh the tray.
pub const WM_APP_STATUS: u32 = WM_APP + 2;
/// Tray icon callback.
pub const WM_APP_TRAY: u32 = WM_APP + 3;

/// NUL-terminated UTF-16 copy of `s`.
pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

/// UTF-16 buffer up to its first NUL, as a `String`.
pub fn from_wide(buf: &[u16]) -> String {
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..end])
}

/// `CTL_CODE` from winioctl.h.
pub const fn ctl_code(device: u32, function: u32, method: u32, access: u32) -> u32 {
    (device << 16) | (access << 14) | (function << 2) | method
}

/// Owned Win32 handle.
pub struct Handle(pub HANDLE);

// The handle is only used through DeviceIoControl, which is thread-safe.
unsafe impl Send for Handle {}
unsafe impl Sync for Handle {}

impl Handle {
    /// Opens a device for synchronous I/O.
    pub fn open(path: &str, access: u32) -> io::Result<Self> {
        let w = wide(path);
        // SAFETY: valid NUL-terminated path; the handle is owned by Self.
        let h = unsafe {
            CreateFileW(
                w.as_ptr(),
                access,
                FILE_SHARE_READ | FILE_SHARE_WRITE,
                null(),
                OPEN_EXISTING,
                FILE_ATTRIBUTE_NORMAL,
                null_mut(),
            )
        };
        if h.is_null() || h == INVALID_HANDLE_VALUE {
            return Err(io::Error::last_os_error());
        }
        Ok(Self(h))
    }

    /// Synchronous `DeviceIoControl`. Returns the bytes written to `output`.
    pub fn ioctl(&self, code: u32, input: &[u8], output: &mut [u8]) -> io::Result<usize> {
        let mut n = 0u32;
        // SAFETY: buffers are valid for the lengths given.
        let ok = unsafe {
            DeviceIoControl(
                self.0,
                code,
                input.as_ptr().cast(),
                input.len() as u32,
                output.as_mut_ptr().cast(),
                output.len() as u32,
                &mut n,
                null_mut(),
            )
        };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(n as usize)
    }
}

impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: the handle is owned.
        unsafe { CloseHandle(self.0) };
    }
}

/// Paths of the present device interfaces of class `guid`.
pub fn interface_paths(guid: &GUID) -> Vec<String> {
    loop {
        let mut len = 0u32;
        // SAFETY: out pointer valid.
        let cr = unsafe {
            CM_Get_Device_Interface_List_SizeW(
                &mut len,
                guid,
                null(),
                CM_GET_DEVICE_INTERFACE_LIST_PRESENT,
            )
        };
        if cr != CR_SUCCESS {
            return Vec::new();
        }
        let mut buf = vec![0u16; len as usize];
        // SAFETY: buffer holds `len` characters.
        let cr = unsafe {
            CM_Get_Device_Interface_ListW(
                guid,
                null(),
                buf.as_mut_ptr(),
                len,
                CM_GET_DEVICE_INTERFACE_LIST_PRESENT,
            )
        };
        // The list can grow between the two calls.
        if cr == CR_BUFFER_SMALL {
            continue;
        }
        if cr != CR_SUCCESS {
            return Vec::new();
        }
        return buf
            .split(|&c| c == 0)
            .filter(|s| !s.is_empty())
            .map(String::from_utf16_lossy)
            .collect();
    }
}

/// `DEVPKEY_Device_InstanceId`.
const DEVPKEY_DEVICE_INSTANCE_ID: DEVPROPKEY = DEVPROPKEY {
    fmtid: GUID::from_u128(0x78c34fc8_104a_4aca_9ea4_524d52996e57),
    pid: 256,
};

/// Device instance id of the device that exposes interface `path`.
pub fn interface_instance_id(path: &str) -> Option<String> {
    let w = wide(path);
    let mut buf = [0u16; 512];
    let mut size = size_of_val(&buf) as u32;
    let mut ty = 0u32;
    // SAFETY: buffer and size match.
    let cr = unsafe {
        CM_Get_Device_Interface_PropertyW(
            w.as_ptr(),
            &DEVPKEY_DEVICE_INSTANCE_ID,
            &mut ty,
            buf.as_mut_ptr().cast(),
            &mut size,
            0,
        )
    };
    (cr == CR_SUCCESS && ty == DEVPROP_TYPE_STRING).then(|| from_wide(&buf))
}

/// Instance id of the parent of device `instance_id`.
pub fn parent_instance_id(instance_id: &str) -> Option<String> {
    let w = wide(instance_id);
    let mut node = 0u32;
    let mut parent = 0u32;
    let mut buf = [0u16; 512];
    // SAFETY: out pointers and buffer valid.
    unsafe {
        if CM_Locate_DevNodeW(&mut node, w.as_ptr(), CM_LOCATE_DEVNODE_NORMAL) != CR_SUCCESS
            || CM_Get_Parent(&mut parent, node, 0) != CR_SUCCESS
            || CM_Get_Device_IDW(parent, buf.as_mut_ptr(), buf.len() as u32, 0) != CR_SUCCESS
        {
            return None;
        }
    }
    Some(from_wide(&buf))
}

/// `C:\dir\file` as `\Device\HarddiskVolumeN\dir\file`, the form HidHide
/// keeps in its application list.
pub fn dos_device_path(path: &str) -> Option<String> {
    let drive = path.get(..2).filter(|d| d.ends_with(':'))?;
    let mut buf = [0u16; 512];
    // SAFETY: buffer length given in characters.
    let n = unsafe { QueryDosDeviceW(wide(drive).as_ptr(), buf.as_mut_ptr(), buf.len() as u32) };
    (n != 0).then(|| format!("{}{}", from_wide(&buf), &path[2..]))
}

/// File version of `path` as (major, minor, build, revision).
pub fn file_version(path: &str) -> Option<[u16; 4]> {
    let w = wide(path);
    // SAFETY: sizes come from the API; the block outlives the query.
    unsafe {
        let size = GetFileVersionInfoSizeW(w.as_ptr(), null_mut());
        if size == 0 {
            return None;
        }
        let mut block = vec![0u8; size as usize];
        if GetFileVersionInfoW(w.as_ptr(), 0, size, block.as_mut_ptr().cast()) == 0 {
            return None;
        }
        let mut info: *mut VS_FIXEDFILEINFO = null_mut();
        let mut len = 0u32;
        let root = wide("\\");
        if VerQueryValueW(
            block.as_ptr().cast(),
            root.as_ptr(),
            (&raw mut info).cast(),
            &mut len,
        ) == 0
            || info.is_null()
        {
            return None;
        }
        let i = &*info;
        Some([
            (i.dwFileVersionMS >> 16) as u16,
            i.dwFileVersionMS as u16,
            (i.dwFileVersionLS >> 16) as u16,
            i.dwFileVersionLS as u16,
        ])
    }
}

/// Posts messages to the tray window from any thread.
#[derive(Clone, Copy)]
pub struct Notifier(usize);

impl Notifier {
    pub fn new(hwnd: HWND) -> Self {
        Self(hwnd as usize)
    }

    pub fn status_changed(self) {
        self.post(WM_APP_STATUS);
    }

    pub fn devices_changed(self) {
        self.post(WM_APP_DEVICES);
    }

    fn post(self, msg: u32) {
        // SAFETY: PostMessageW is thread-safe; a stale handle only fails.
        unsafe { PostMessageW(self.0 as HWND, msg, 0, 0) };
    }
}
