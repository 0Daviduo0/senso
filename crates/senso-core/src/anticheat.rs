//! Kernel anti-cheats that force passthrough.
//!
//! These may refuse virtual devices or HidHide, or flag the game. They are
//! detected by a process that runs only while a protected game runs: the
//! anti-cheat service or, where the service is always on (Vanguard), the
//! game itself. A profile can opt out with `anticheat = ignore`.

/// Lower-case process name and the anti-cheat it belongs to.
const PROCESSES: [(&str, &str); 9] = [
    ("easyanticheat.exe", "Easy Anti-Cheat"),
    ("easyanticheat_eos.exe", "Easy Anti-Cheat"),
    ("beservice.exe", "BattlEye"),
    ("beservice_x64.exe", "BattlEye"),
    ("valorant-win64-shipping.exe", "Vanguard"),
    ("eaanticheat.gameservice.exe", "EA Javelin"),
    ("gamemon.des", "nProtect GameGuard"),
    ("gamemon64.des", "nProtect GameGuard"),
    ("faceitservice.exe", "FACEIT"),
];

/// The first anti-cheat process among `names` (lower case).
pub fn detect<'a>(names: impl IntoIterator<Item = &'a str>) -> Option<&'static str> {
    names
        .into_iter()
        .find_map(|n| PROCESSES.iter().find(|(p, _)| *p == n).map(|(p, _)| *p))
}

/// Display name of the anti-cheat behind a process from [`detect`].
pub fn product(process: &str) -> &'static str {
    PROCESSES
        .iter()
        .find(|(p, _)| *p == process)
        .map_or("anti-cheat", |(_, name)| name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_known_processes() {
        assert_eq!(
            detect(["explorer.exe", "beservice.exe"]),
            Some("beservice.exe")
        );
        assert_eq!(detect(["explorer.exe"]), None);
        assert_eq!(product("beservice.exe"), "BattlEye");
    }
}
