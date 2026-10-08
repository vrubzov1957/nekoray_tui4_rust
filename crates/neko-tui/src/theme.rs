use ratatui::style::Color;
pub const BASE: Color = Color::Rgb(30, 30, 46);
pub const MANTLE: Color = Color::Rgb(24, 24, 37);
pub const SURFACE: Color = Color::Rgb(49, 50, 68);
pub const BORDER: Color = Color::Rgb(69, 71, 90);
pub const SELECTION: Color = Color::Rgb(42, 47, 69);
pub const TEXT: Color = Color::Rgb(205, 214, 244);
pub const MUTED: Color = Color::Rgb(127, 132, 156);
pub const BLUE: Color = Color::Rgb(137, 180, 250);
pub const GREEN: Color = Color::Rgb(166, 227, 161);
pub const RED: Color = Color::Rgb(243, 139, 168);
pub const YELLOW: Color = Color::Rgb(249, 226, 175);
pub const PURPLE: Color = Color::Rgb(203, 166, 247);
pub const PEACH: Color = Color::Rgb(250, 179, 135);
pub const CYAN: Color = Color::Rgb(148, 226, 213);
pub const MAUVE: Color = Color::Rgb(203, 166, 247);
/// The `WGx` badge's colour: `WireGuard` through the Xray sidecar (`ADR-0106`).
///
/// The palette has no brown and the closest hue — [`PEACH`] — is already spoken for by Shadowsocks,
/// so this is a new entry rather than a borrow: two protocols sharing a colour would make the
/// `proto` column say two things at once. The value is a warm mid-brown chosen for contrast on
/// [`BASE`]/[`MANTLE`] rather than for its place in a scale; the badge is the only thing that uses it.
pub const BROWN: Color = Color::Rgb(180, 138, 92);

// Go-reference header palette. The entire title row changes surface so runtime ownership is
// legible at a glance: idle gray, SOCKS green, system proxy blue, TUN red.
pub const HEADER_IDLE_SURFACE: Color = Color::Rgb(43, 45, 62);
/// The header surface when an **AUX channel is up and no Primary role is held**.
///
/// A deliberate step *lighter* than [`HEADER_IDLE_SURFACE`] rather than a new hue: the state has no
/// mode colour to borrow (nothing owns the runtime), but it is also not the idle surface — a channel
/// is listening. The lighter grey is the whole of the signal, and it is why this is a surface of its
/// own instead of a reuse of the idle one with a different label.
pub const HEADER_AUX_SURFACE: Color = Color::Rgb(54, 57, 76);
pub const HEADER_SOCKS_SURFACE: Color = Color::Rgb(41, 64, 57);
pub const HEADER_SYSTEM_SURFACE: Color = Color::Rgb(41, 59, 82);
pub const HEADER_TUN_SURFACE: Color = Color::Rgb(74, 45, 56);
pub const HEADER_TEXT: Color = Color::Rgb(242, 244, 255);
pub const HEADER_MUTED: Color = Color::Rgb(190, 196, 216);
