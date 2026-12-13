//! Device arrival and removal through `CM_Register_Notification`.
//!
//! Watches the HID device interface class. The callback runs on a system
//! thread pool and only posts a message to the tray window, which rescans.

use std::ffi::c_void;

use windows_sys::Win32::Devices::DeviceAndDriverInstallation::{
    CM_NOTIFY_ACTION, CM_NOTIFY_EVENT_DATA, CM_NOTIFY_FILTER,
    CM_NOTIFY_FILTER_TYPE_DEVICEINTERFACE, CM_Register_Notification, CM_Unregister_Notification,
    CR_SUCCESS, HCMNOTIFICATION,
};

use crate::win::Notifier;

pub struct Hotplug {
    handle: HCMNOTIFICATION,
    // Boxed so the callback context keeps a stable address.
    _context: Box<Notifier>,
}

impl Hotplug {
    pub fn register(notify: Notifier) -> Option<Self> {
        let context = Box::new(notify);
        let mut filter = CM_NOTIFY_FILTER {
            cbSize: size_of::<CM_NOTIFY_FILTER>() as u32,
            FilterType: CM_NOTIFY_FILTER_TYPE_DEVICEINTERFACE,
            ..Default::default()
        };
        filter.u.DeviceInterface.ClassGuid = senso_hid::hid_guid();
        let mut handle: HCMNOTIFICATION = std::ptr::null_mut();
        // SAFETY: filter and context outlive the registration (dropped in
        // Drop after CM_Unregister_Notification returns).
        let cr = unsafe {
            CM_Register_Notification(
                &filter,
                &*context as *const Notifier as *const c_void,
                Some(callback),
                &mut handle,
            )
        };
        (cr == CR_SUCCESS).then_some(Self {
            handle,
            _context: context,
        })
    }
}

impl Drop for Hotplug {
    fn drop(&mut self) {
        // SAFETY: waits for running callbacks, then the context is freed.
        unsafe { CM_Unregister_Notification(self.handle) };
    }
}

unsafe extern "system" fn callback(
    _handle: HCMNOTIFICATION,
    context: *const c_void,
    _action: CM_NOTIFY_ACTION,
    _data: *const CM_NOTIFY_EVENT_DATA,
    _size: u32,
) -> u32 {
    // SAFETY: context is the boxed Notifier passed at registration.
    let notify = unsafe { *(context as *const Notifier) };
    notify.devices_changed();
    0
}
