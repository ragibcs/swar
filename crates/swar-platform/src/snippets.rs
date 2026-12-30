/// Hyprland 0.55+ Lua configuration snippet.
pub const HYPRLAND_LUA_SNIPPET: &str = r#"-- Hyprland 0.55+ Lua bindings for Swar
hl.bind("SUPER + ALT + D", hl.dsp.exec_cmd("swar toggle"))
hl.bind("SUPER + SHIFT + D", hl.dsp.exec_cmd("swar cancel"))
-- Optional push-to-talk
hl.bind("SUPER + ALT + B", hl.dsp.exec_cmd("swar start"))
hl.bind("SUPER + ALT + B", hl.dsp.exec_cmd("swar stop"), { release = true })"#;

/// Legacy `hyprland.conf` (< 0.55) binding snippet.
pub const HYPRLAND_LEGACY_SNIPPET: &str = r#"# Legacy hyprland.conf bindings for Swar (Hyprland < 0.55)
bind  = SUPER ALT, D, exec, swar toggle
bind  = SUPER SHIFT, D, exec, swar cancel
# Optional push-to-talk
bind  = SUPER ALT, B, exec, swar start
bindr = SUPER ALT, B, exec, swar stop"#;

/// Returns `true` when detected Hyprland version is >= 0.55 (Lua config era).
pub fn is_hyprland_lua_version(version: Option<&str>) -> bool {
    let Some(v) = version else {
        return true;
    };
    let mut parts = v.trim().trim_start_matches('v').split('.');
    let major: u32 = parts.next().and_then(|p| p.parse().ok()).unwrap_or(0);
    let minor: u32 = parts
        .next()
        .and_then(|p| {
            let digits: String = p.chars().take_while(|c| c.is_ascii_digit()).collect();
            digits.parse().ok()
        })
        .unwrap_or(0);
    major > 0 || minor >= 55
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_lua_version_threshold() {
        assert!(is_hyprland_lua_version(Some("0.57.2")));
        assert!(is_hyprland_lua_version(Some("0.55.0")));
        assert!(is_hyprland_lua_version(Some("1.0.0")));
        assert!(!is_hyprland_lua_version(Some("0.54.3")));
        assert!(is_hyprland_lua_version(None));
    }
}
