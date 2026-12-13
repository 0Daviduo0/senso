//! Senso engine. Runs in the user session as a tray process.
//! Phase 2 adds device I/O; phase 3 adds the virtual controller.

fn main() {
    println!(
        "senso-core {} (DualSense {:04x}:{:04x})",
        env!("CARGO_PKG_VERSION"),
        senso_proto::VID_SONY,
        senso_proto::PID_DUALSENSE
    );
}
