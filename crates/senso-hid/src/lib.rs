//! Win32 HID access for the DualSense and the DualShock 4.
//!
//! Finds DualSense collections through the HID device interface class,
//! opens them for shared overlapped I/O and exposes blocking reads with a
//! timeout, writes and feature reports. The handle is opened with full
//! sharing, so games keep access to the controller.

#![cfg(windows)]

use std::ffi::c_void;
use std::io;
use std::ptr::{null, null_mut};

use senso_proto::{Model, Transport};
use windows_sys::Win32::Devices::DeviceAndDriverInstallation::{
    CM_GET_DEVICE_INTERFACE_LIST_PRESENT, CM_Get_Device_Interface_List_SizeW,
    CM_Get_Device_Interface_ListW, CR_BUFFER_SMALL, CR_SUCCESS,
};
use windows_sys::Win32::Devices::HumanInterfaceDevice::{
    HIDD_ATTRIBUTES, HIDP_CAPS, HIDP_STATUS_SUCCESS, HidD_FreePreparsedData, HidD_GetAttributes,
    HidD_GetFeature, HidD_GetHidGuid, HidD_GetPreparsedData, HidD_GetProductString,
    HidD_GetSerialNumberString, HidD_SetNumInputBuffers, HidP_GetCaps,
};
use windows_sys::Win32::Foundation::{
    CloseHandle, ERROR_IO_PENDING, GENERIC_READ, GENERIC_WRITE, HANDLE, INVALID_HANDLE_VALUE,
    WAIT_TIMEOUT,
};
use windows_sys::Win32::Storage::FileSystem::{
    CreateFileW, FILE_FLAG_OVERLAPPED, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING, ReadFile,
    WriteFile,
};
use windows_sys::Win32::System::IO::{CancelIoEx, GetOverlappedResultEx, OVERLAPPED};
use windows_sys::Win32::System::Threading::CreateEventW;
pub use windows_sys::core::GUID;

/// Bluetooth classic HID service class id, present in Bluetooth HID paths.
const BT_HID_SERVICE: &str = "{00001124-0000-1000-8000-00805f9b34fb}";

/// Static description of one controller HID collection.
#[derive(Debug, Clone)]
pub struct DeviceInfo {
    /// Device interface path, as passed to `CreateFileW`.
    pub path: String,
    pub vendor_id: u16,
    pub product_id: u16,
    pub model: Model,
    pub transport: Transport,
    /// Input report length including the report id byte.
    pub input_len: usize,
    pub output_len: usize,
    pub feature_len: usize,
    pub product: String,
    pub serial: String,
}

/// Lists the DualSense and DualShock 4 controllers currently present.
pub fn enumerate() -> io::Result<Vec<DeviceInfo>> {
    let mut found = Vec::new();
    for path in hid_interface_paths()? {
        // Devices hidden by HidHide or held exclusively fail to open: skip.
        let Ok(handle) = Handle::open(&path, 0, false) else {
            continue;
        };
        let Some(attrs) = attributes(&handle) else {
            continue;
        };
        let Some(model) = Model::of(attrs.VendorID, attrs.ProductID) else {
            continue;
        };
        let Some(caps) = caps(&handle) else {
            continue;
        };
        // The game pad collection: Generic Desktop / Game Pad.
        if caps.UsagePage != 0x01 || caps.Usage != 0x05 {
            continue;
        }
        let transport = if path.to_ascii_lowercase().contains(BT_HID_SERVICE)
            || caps.InputReportByteLength as usize == senso_proto::input::BT_LEN
        {
            Transport::Bluetooth
        } else {
            Transport::Usb
        };
        let product = hid_string(&handle, HidD_GetProductString);
        let mut serial = hid_string(&handle, HidD_GetSerialNumberString);
        if product.is_empty() && serial.is_empty() {
            // A device that answers neither string is still starting up or
            // failing ("not functioning"): it may well be one of our own
            // virtual pads. Skip it; the next scan sees it settled.
            continue;
        }
        if serial.is_empty() {
            // Over USB the controllers report no serial string: use the
            // Bluetooth address, the serial they have over Bluetooth, so
            // per-controller settings follow the controller across links.
            // Feature reports need a handle with read/write access.
            let len = caps.FeatureReportByteLength as usize;
            serial = Handle::open(&path, GENERIC_READ | GENERIC_WRITE, false)
                .ok()
                .and_then(|h| usb_mac(&h, model, len))
                .unwrap_or_default();
        }
        found.push(DeviceInfo {
            vendor_id: attrs.VendorID,
            product_id: attrs.ProductID,
            model,
            transport,
            input_len: caps.InputReportByteLength as usize,
            output_len: caps.OutputReportByteLength as usize,
            feature_len: caps.FeatureReportByteLength as usize,
            product,
            serial,
            path,
        });
    }
    Ok(found)
}

/// An open DualSense collection.
pub struct HidDevice {
    handle: Handle,
    read_event: Event,
    write_event: Event,
    pub info: DeviceInfo,
}

// The raw handles are owned and only used through &self / &mut self.
unsafe impl Send for HidDevice {}

impl HidDevice {
    /// Opens a controller for shared read/write access.
    pub fn open(info: &DeviceInfo) -> io::Result<Self> {
        let handle = Handle::open(&info.path, GENERIC_READ | GENERIC_WRITE, true)?;
        // A small queue keeps latency low: stale reports are dropped.
        unsafe { HidD_SetNumInputBuffers(handle.0, 4) };
        Ok(Self {
            handle,
            read_event: Event::new()?,
            write_event: Event::new()?,
            info: info.clone(),
        })
    }

    /// Reads one input report into `buf`. Returns `Ok(None)` on timeout.
    pub fn read_timeout(&mut self, buf: &mut [u8], timeout_ms: u32) -> io::Result<Option<usize>> {
        let mut ov = self.read_event.overlapped();
        let mut n = 0u32;
        let ok = unsafe {
            ReadFile(
                self.handle.0,
                buf.as_mut_ptr(),
                buf.len() as u32,
                &mut n,
                &mut ov,
            )
        };
        if ok == 0 {
            let err = io::Error::last_os_error();
            if err.raw_os_error() != Some(ERROR_IO_PENDING as i32) {
                return Err(err);
            }
        }
        let done = unsafe { GetOverlappedResultEx(self.handle.0, &ov, &mut n, timeout_ms, 0) };
        if done == 0 {
            let err = io::Error::last_os_error();
            if err.raw_os_error() == Some(WAIT_TIMEOUT as i32) {
                // The buffer must stay valid until the request is gone.
                unsafe {
                    CancelIoEx(self.handle.0, &ov);
                    GetOverlappedResultEx(self.handle.0, &ov, &mut n, u32::MAX, 0);
                }
                return Ok(None);
            }
            return Err(err);
        }
        Ok(Some(n as usize))
    }

    /// Sends one output report. `report` must be `info.output_len` bytes.
    pub fn write(&self, report: &[u8]) -> io::Result<()> {
        let mut ov = self.write_event.overlapped();
        let mut n = 0u32;
        let ok = unsafe {
            WriteFile(
                self.handle.0,
                report.as_ptr(),
                report.len() as u32,
                &mut n,
                &mut ov,
            )
        };
        if ok == 0 {
            let err = io::Error::last_os_error();
            if err.raw_os_error() != Some(ERROR_IO_PENDING as i32) {
                return Err(err);
            }
        }
        let done = unsafe { GetOverlappedResultEx(self.handle.0, &ov, &mut n, 1000, 0) };
        if done == 0 {
            let err = io::Error::last_os_error();
            unsafe {
                CancelIoEx(self.handle.0, &ov);
                GetOverlappedResultEx(self.handle.0, &ov, &mut n, u32::MAX, 0);
            }
            return Err(err);
        }
        Ok(())
    }

    /// Reads feature report `id`. Returns the bytes received, id included.
    pub fn get_feature(&self, id: u8) -> io::Result<Vec<u8>> {
        let mut buf = vec![0u8; self.info.feature_len.max(64)];
        buf[0] = id;
        let ok = unsafe {
            HidD_GetFeature(
                self.handle.0,
                buf.as_mut_ptr() as *mut c_void,
                buf.len() as u32,
            )
        };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(buf)
    }
}

/// Owned Win32 handle.
struct Handle(HANDLE);

impl Handle {
    fn open(path: &str, access: u32, overlapped: bool) -> io::Result<Self> {
        let wide: Vec<u16> = path.encode_utf16().chain(Some(0)).collect();
        let flags = if overlapped { FILE_FLAG_OVERLAPPED } else { 0 };
        let h = unsafe {
            CreateFileW(
                wide.as_ptr(),
                access,
                FILE_SHARE_READ | FILE_SHARE_WRITE,
                null(),
                OPEN_EXISTING,
                flags,
                null_mut(),
            )
        };
        if h == INVALID_HANDLE_VALUE {
            return Err(io::Error::last_os_error());
        }
        Ok(Self(h))
    }
}

impl Drop for Handle {
    fn drop(&mut self) {
        unsafe { CloseHandle(self.0) };
    }
}

/// Manual-reset event for one overlapped request at a time.
struct Event(Handle);

impl Event {
    fn new() -> io::Result<Self> {
        let h = unsafe { CreateEventW(null(), 1, 0, null()) };
        if h.is_null() {
            return Err(io::Error::last_os_error());
        }
        Ok(Self(Handle(h)))
    }

    fn overlapped(&self) -> OVERLAPPED {
        // SAFETY: OVERLAPPED is plain data; all-zero is its documented
        // initial state.
        let mut ov: OVERLAPPED = unsafe { std::mem::zeroed() };
        ov.hEvent = self.0.0;
        ov
    }
}

/// Device interface class of HID collections, for arrival notifications.
pub fn hid_guid() -> GUID {
    // SAFETY: HidD_GetHidGuid only fills the GUID.
    unsafe {
        let mut guid: GUID = std::mem::zeroed();
        HidD_GetHidGuid(&mut guid);
        guid
    }
}

fn hid_interface_paths() -> io::Result<Vec<String>> {
    let guid = hid_guid();
    loop {
        let mut len = 0u32;
        let cr = unsafe {
            CM_Get_Device_Interface_List_SizeW(
                &mut len,
                &guid,
                null(),
                CM_GET_DEVICE_INTERFACE_LIST_PRESENT,
            )
        };
        if cr != CR_SUCCESS {
            return Err(io::Error::other(format!(
                "CM_Get_Device_Interface_List_SizeW: {cr}"
            )));
        }
        let mut buf = vec![0u16; len as usize];
        let cr = unsafe {
            CM_Get_Device_Interface_ListW(
                &guid,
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
            return Err(io::Error::other(format!(
                "CM_Get_Device_Interface_ListW: {cr}"
            )));
        }
        return Ok(buf
            .split(|&c| c == 0)
            .filter(|s| !s.is_empty())
            .map(String::from_utf16_lossy)
            .collect());
    }
}

fn attributes(h: &Handle) -> Option<HIDD_ATTRIBUTES> {
    let mut a: HIDD_ATTRIBUTES = unsafe { std::mem::zeroed() };
    a.Size = size_of::<HIDD_ATTRIBUTES>() as u32;
    (unsafe { HidD_GetAttributes(h.0, &mut a) } != 0).then_some(a)
}

fn caps(h: &Handle) -> Option<HIDP_CAPS> {
    let mut pp = 0isize;
    if unsafe { HidD_GetPreparsedData(h.0, &mut pp) } == 0 {
        return None;
    }
    let mut c: HIDP_CAPS = unsafe { std::mem::zeroed() };
    let status = unsafe { HidP_GetCaps(pp, &mut c) };
    unsafe { HidD_FreePreparsedData(pp) };
    (status == HIDP_STATUS_SUCCESS).then_some(c)
}

/// The Bluetooth address of a wired controller, from its pairing feature
/// report, in the form Windows gives over Bluetooth ("002268f83a18").
fn usb_mac(h: &Handle, model: Model, feature_len: usize) -> Option<String> {
    let id = match model {
        Model::DualSense => senso_proto::feature::PAIRING_ID,
        Model::DualShock4 => senso_proto::ds4::PAIRING_USB_ID,
    };
    let mut buf = vec![0u8; feature_len.max(64)];
    buf[0] = id;
    // SAFETY: buffer length passed matches the allocation.
    let ok = unsafe { HidD_GetFeature(h.0, buf.as_mut_ptr() as *mut c_void, buf.len() as u32) };
    if ok == 0 || buf[0] != id {
        return None;
    }
    // Both store the address least significant byte first, after the id.
    let mac: String = buf[1..7].iter().rev().map(|b| format!("{b:02x}")).collect();
    (mac != "000000000000").then_some(mac)
}

fn hid_string(h: &Handle, f: unsafe extern "system" fn(HANDLE, *mut c_void, u32) -> u8) -> String {
    let mut buf = [0u16; 128];
    if unsafe {
        f(
            h.0,
            buf.as_mut_ptr() as *mut c_void,
            size_of_val(&buf) as u32,
        )
    } == 0
    {
        return String::new();
    }
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..end])
}
