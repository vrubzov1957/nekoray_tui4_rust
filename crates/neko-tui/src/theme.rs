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
/// The `proto` badge colour of a `WGx`/`MASQUEx` node (`ADR-0113`).
///
/// One colour for both variants: they are the two transports of one kind of node — a Cloudflare
/// tunnel built by a sidecar — and the badge text is what tells them apart. A second hue would be
/// spending a colour on a distinction the label already makes.
pub const BROWN: Color = Color::Rgb(180, 138, 92);

// Go-reference header palette. The entire title row changes surface so runtime ownership is
// legible at a glance: idle gray, SOCKS green, system proxy blue, TUN red.
pub const HEADER_IDLE_SURFACE: Color = Color::Rgb(43, 45, 62);
/// The header surface when **a channel is up but no proxy server holds the runtime**.
///
/// Created for the AUX-only state (`ADR-0064`, hence the old `HEADER_AUX_SURFACE` name) and widened
/// when the maintainer reserved green for proxy servers (`ADR-0173`): a runtime whose only listener
/// is a zapret exit has a channel answering and not a single catalogue node connected, which is the
/// same fact the AUX-only grey was already carrying. A deliberate step *lighter* than
/// [`HEADER_IDLE_SURFACE`] rather than a new hue: the state has no mode colour to borrow (nothing
/// owns the runtime), but it is also not the idle surface — a channel is listening. The lighter grey
/// is the whole of the signal, and it is why this is a surface of its own instead of a reuse of the
/// idle one with a different label.
pub const HEADER_CHANNEL_SURFACE: Color = Color::Rgb(54, 57, 76);
pub const HEADER_SOCKS_SURFACE: Color = Color::Rgb(41, 64, 57);
pub const HEADER_SYSTEM_SURFACE: Color = Color::Rgb(41, 59, 82);
pub const HEADER_TUN_SURFACE: Color = Color::Rgb(74, 45, 56);
/// The title bar while the mega-chain management mode is armed (`ADR-0246`).
///
/// A dark yellow rather than the palette's light [`YELLOW`]: every other header surface is a tint of
/// its mode colour (red for the TUN, blue for the system proxy, green for SOCKS), and a bright field
/// would make the white controls unreadable. The accent drawn on it is [`YELLOW`].
pub const HEADER_MEGA_SURFACE: Color = Color::Rgb(78, 69, 32);
pub const HEADER_TEXT: Color = Color::Rgb(242, 244, 255);
pub const HEADER_MUTED: Color = Color::Rgb(190, 196, 216);

// There is deliberately **no** chain footer surface any more.
//
// `CHAIN_FOOTER_SURFACE` was a dark teal the whole footer took while chain intent was on (`CD-18`).
// The maintainer asked for it gone after looking at the running mode, and the argument is the one the
// constant's own doc comment was already half-making: the footer carries the entire interface's key
// hints, so a tinted band across it fights the text it has to stay legible against, and the colour
// was never the signal anyway (`ADR-0037`). The signal moved onto the things the user actually reads —
// the key hints and the chain label are `RED` while the mode is on (`render::render_footer`).
//
// It is removed rather than left unused, so that "the footer is tinted while chain is on" cannot come
// back by accident: a future edit would have to reintroduce the constant and its call site together.
