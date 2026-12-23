//! Colors shared by the views: Grafito, a neutral graphite with one blue
//! accent, so the state colors are the only other hues on screen.

pub const BASE: u32 = 0x17181b;
pub const MANTLE: u32 = 0x111214;
/// The row under the mouse: a step up from the base, under the surfaces.
pub const ROW_HOVER: u32 = 0x1c1e21;
pub const SURFACE: u32 = 0x1f2125;
pub const SURFACE_HOVER: u32 = 0x2a2d32;
pub const SURFACE_ACTIVE: u32 = 0x363a40;
pub const BORDER: u32 = 0x33363c;
pub const TEXT: u32 = 0xe8e9ec;
pub const SUBTEXT: u32 = 0xb4b8bf;
pub const MUTED: u32 = 0x8d929b;
pub const ACCENT: u32 = 0x6ea8fe;
/// Text on an `ACCENT` fill.
pub const ON_ACCENT: u32 = 0x0b1220;
pub const GREEN: u32 = 0x7ed69a;
pub const RED: u32 = 0xf2777a;
pub const YELLOW: u32 = 0xe8c46a;
/// Slack's mark: a review asked for there.
pub const TEAL: u32 = 0x5fd4c4;
