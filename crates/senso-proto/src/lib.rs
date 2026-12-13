//! DualSense HID protocol.
//!
//! Pure data layer: parses and serializes input, output and feature reports
//! for both USB and Bluetooth transports. It performs no I/O, so it can be
//! unit-tested against captured reports. Filled in during phase 1.

#![no_std]

/// Sony Interactive Entertainment USB vendor id.
pub const VID_SONY: u16 = 0x054C;
/// DualSense Wireless Controller product id.
pub const PID_DUALSENSE: u16 = 0x0CE6;
/// DualSense Edge product id.
pub const PID_DUALSENSE_EDGE: u16 = 0x0DF2;

/// How the physical controller is attached.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Transport {
    Usb,
    Bluetooth,
}
