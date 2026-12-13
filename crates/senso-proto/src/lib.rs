//! DualSense HID protocol.
//!
//! Pure data layer: parses and serializes input, output and feature reports
//! for both USB and Bluetooth transports. It performs no I/O, so it can be
//! unit-tested against captured reports.
//!
//! Layouts are documented from public sources (the Linux `hid-playstation`
//! driver and community reverse engineering). No code is copied from them.

#![no_std]

pub mod bridge;
pub mod crc;
pub mod feature;
pub mod haptics;
pub mod input;
pub mod output;
pub mod trigger;

/// Sony Interactive Entertainment USB vendor id.
pub const VID_SONY: u16 = 0x054C;
/// DualSense Wireless Controller product id.
pub const PID_DUALSENSE: u16 = 0x0CE6;
/// DualSense Edge product id.
pub const PID_DUALSENSE_EDGE: u16 = 0x0DF2;

/// True for the product ids this crate understands.
pub const fn is_dualsense(vid: u16, pid: u16) -> bool {
    vid == VID_SONY && (pid == PID_DUALSENSE || pid == PID_DUALSENSE_EDGE)
}

/// How the physical controller is attached.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Transport {
    Usb,
    Bluetooth,
}
