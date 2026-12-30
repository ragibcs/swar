pub mod delivery;
pub mod hyprland;
pub mod snippets;

pub use delivery::{DeliveryOutcome, DeliveryPlan, PasteChord, Platform, deliver_text};
pub use hyprland::{ActiveWindow, HyprlandPlatform, PlatformDiagnostics, diagnose_platform};
pub use snippets::{HYPRLAND_LEGACY_SNIPPET, HYPRLAND_LUA_SNIPPET, is_hyprland_lua_version};
