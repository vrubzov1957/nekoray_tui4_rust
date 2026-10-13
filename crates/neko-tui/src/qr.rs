//! The Share modal's QR code: the matrix, and the half-block render.
//!
//! `nekotui-lan-share-implementation-handbook-v1.md` `D-10` fixes the three properties that matter,
//! and each of them is here rather than spread through the modal:
//!
//! * **error-correction level M** — chosen against the *length* of the URI rather than by taste. Since
//!   `ADR-0146` the canonical URI carries a generated name (`socks://@192.168.3.2:2081#neko-2-2081`,
//!   37 bytes), and the longest address a LAN interface can give it reaches 45 bytes; level M holds 42
//!   bytes in version 3 and 62 in version 4, so version 3 no longer covers every address and the code
//!   is built at version 4 (33 modules) — a reserved geometry of 33 + 2×4 = **41 columns** by
//!   `ceil(41 / 2)` = **21 rows**. Level L would fit one version lower but leaves a code a phone camera
//!   struggles with in a dark room; M is the standard's own default for a reason.
//! * **explicit colours** — the modules are drawn `Rgb(0,0,0)` on `Rgb(255,255,255)`, never the
//!   terminal's default foreground and background. This is the correction of a defect in the research:
//!   a QR drawn with the theme's colours is *inverted* on a dark theme — light modules on a dark
//!   ground — and many scanners refuse an inverted code. Taking the colours from the theme means the
//!   code's readability depends on which theme the user happens to run, which is not a property of the
//!   address; fixing them means a scanner sees the same image everywhere, and the modal needs no
//!   "invert" key.
//! * **half blocks** — a module is a character cell half as tall as it is wide, so two module rows
//!   share one terminal row. That is what turns a 37-module square into 19 rows instead of 37, which
//!   is the difference between a code that fits an 80×30 terminal and one that does not.
//!
//! # The version is pinned, and that is a decision rather than a detail
//!
//! The crate's `with_error_correction_level` picks the smallest version that fits, and it is *better*
//! at that than the handbook assumed: it segments the payload, so the digits of an address go in
//! **numeric** mode and `socks://@192.168.3.2:2080` fits version 2 (25 modules) rather than the
//! version 3 the handbook's byte-mode arithmetic predicted. Letting it choose would make the code's
//! size depend on how many digits the user's address happens to have, and the modal would then have to
//! print "Terminal too small for the QR code (needs 37×19)" on a terminal where the 33×17 code it
//! actually built would have fitted — a false statement to the user, about a size the handbook fixes.
//!
//! So the version is `Version::Normal(4)`: 33 modules for every address, 41×21 on screen for every
//! address, and the sentence in `HB` §9.6 true of the size that is actually drawn. The cost is a code
//! a little larger than the payload strictly needs, which is also the direction that scans more
//! reliably.
//!
//! # Why the version moved from 3 to 4
//!
//! Version 3 held the old, nameless URI (30 bytes at the very widest) with 12 bytes to spare. The
//! name `ADR-0146` adds is `#neko-` plus an octet plus a port — 12 to 16 bytes — which puts the
//! longest address a LAN interface can produce past version 3's 42-byte ceiling. A payload that does
//! not fit is not an error this module can report: [`qr_matrix`] would answer `None` and the modal
//! would draw the address with no code and no explanation, for an address the product itself had
//! just produced. So the version follows the payload, and the geometry and the sentence follow the
//! version.
//!
//! The matrix is produced by the `qrcode` crate and never by hand: writing an encoder is a project of
//! its own, and the contract below is three functions wide, so the crate is swappable (`HB` App. D, V1
//! names `qrcode-rs` 2.0 as the fallback) without touching anything else.

use ratatui::style::{Color, Style};
use ratatui::text::{Line, Span};

/// The QR version every code is built at (`D-10`), and the size it is.
///
/// Version 4 is 33 modules and holds 62 bytes at level M in byte mode, which covers the canonical URI
/// *with* its generated name (`ADR-0146`): the `SHARE_SCHEME` value (`socks`) plus a 15-character `IPv4`
/// address plus `:` plus five digits plus `#neko-` plus an octet plus five digits — 45 bytes at the very
/// most (the `@` of the empty userinfo is length-neutral against the old `socks5` spelling). Version 3's
/// 42 bytes did not, which is a code that silently becomes nothing for a long address.
const QR_VERSION: i16 = 4;

/// The side of a [`QR_VERSION`] code in modules: `4 × 4 + 17`.
///
/// A literal rather than arithmetic against [`QR_VERSION`] because the crate wants the version as an
/// `i16` and the geometry wants a `u16`, and a cast between them is exactly the kind of thing this
/// workspace's lint set objects to. The test below ties the two together instead, which is where a
/// disagreement is cheap to notice.
const QR_MODULES: u16 = 33;

/// The quiet zone the standard requires on every side, in modules.
///
/// Not decoration: a scanner locates a code by the contrast between the code and the surface around
/// it, and a code drawn edge-to-edge in a terminal sits against the modal's own border. Four modules is
/// the standard's minimum.
pub const QUIET_ZONE: u16 = 4;

/// The width of a rendered code in columns: [`QR_MODULES`] plus the quiet zone on both sides.
pub const QR_COLUMNS: u16 = QR_MODULES + 2 * QUIET_ZONE;

/// The height of a rendered code in terminal rows: `ceil(41 / 2)`.
pub const QR_ROWS: u16 = QR_COLUMNS.div_ceil(2);

/// The colours every module is drawn in (`D-10`, `C12`).
///
/// A function rather than a `const` because `Style` has no const builder chain on this version, and a
/// function is also the one place a reader has to look to answer "what colour is a module".
#[must_use]
pub fn module_style() -> Style {
    Style::default()
        .fg(Color::Rgb(0, 0, 0))
        .bg(Color::Rgb(255, 255, 255))
}

/// The QR matrix for `uri`, or `None` when the string cannot be encoded.
///
/// Built at [`QR_VERSION`] rather than at whatever the encoder would choose, so that the matrix is the
/// size the modal reserves and the size the too-small sentence names — see the module header for why
/// that is a product decision and not an implementation detail.
///
/// `None` is a real answer rather than an error to propagate: a payload that does not fit version 3 is
/// a URI far longer than `socks://@` plus an address, which this product cannot produce. The modal
/// treats it as "no code to draw" and keeps showing the address, which is the thing a user can act on.
///
/// The result is row-major and square — `matrix[y][x]`, `true` meaning a dark module — which is the
/// shape [`half_block_lines`] walks. The crate's own `to_colors()` is the same order flattened; the
/// re-chunking is done here so that the rest of the module never has to remember the stride.
#[must_use]
pub fn qr_matrix(uri: &str) -> Option<Vec<Vec<bool>>> {
    let code = qrcode::QrCode::with_version(
        uri.as_bytes(),
        qrcode::Version::Normal(QR_VERSION),
        qrcode::EcLevel::M,
    )
    .ok()?;
    let width = code.width();
    // `to_colors()` rather than the deprecated `to_vec()`: the crate's own `Color` is the same
    // light/dark pair the standard defines, and mapping it here is the one place that knows the
    // crate's spelling of "dark".
    let bits = code
        .to_colors()
        .into_iter()
        .map(|color| color == qrcode::Color::Dark)
        .collect::<Vec<_>>();
    Some(bits.chunks(width).map(<[bool]>::to_vec).collect())
}

/// The QR as terminal lines, one per half-block row, quiet zone included.
///
/// Each character cell covers **two** module rows, so the number of lines is `ceil(side / 2)` where
/// `side` is the matrix plus the quiet zone on both sides. The last line of an odd-height code has no
/// bottom module, and [`module_at`] answers `false` there — which draws the background, i.e. the quiet
/// zone, and is the same colour the missing module would have had.
///
/// Every span carries [`module_style`], including the quiet zone and the empty cells: the whole
/// rectangle is painted, so no character of the modal's own background shows through the code.
#[must_use]
pub fn half_block_lines(matrix: &[Vec<bool>]) -> Vec<Line<'static>> {
    let side = matrix.len() + 2 * usize::from(QUIET_ZONE);
    let mut lines = Vec::with_capacity(side.div_ceil(2));
    for row in 0..side.div_ceil(2) {
        let mut text = String::with_capacity(side);
        for column in 0..side {
            let top = module_at(matrix, column, row * 2);
            let bottom = module_at(matrix, column, row * 2 + 1);
            text.push(match (top, bottom) {
                (true, true) => '█',
                (true, false) => '▀',
                (false, true) => '▄',
                (false, false) => ' ',
            });
        }
        lines.push(Line::from(Span::styled(text, module_style())));
    }
    lines
}

/// The module at `(column, row)` of the **padded** code: `false` in the quiet zone and off the bottom.
///
/// One function for the two boundaries because they are the same answer. `checked_sub` is what makes
/// the quiet zone and the odd-height tail fall out without a branch each, and an index past the
/// matrix's own edge — which cannot happen for a square matrix but would be a panic if it did — reads
/// as light rather than as a crash on a draw path.
fn module_at(matrix: &[Vec<bool>], column: usize, row: usize) -> bool {
    let zone = usize::from(QUIET_ZONE);
    let (Some(x), Some(y)) = (column.checked_sub(zone), row.checked_sub(zone)) else {
        return false;
    };
    matrix
        .get(y)
        .and_then(|line| line.get(x))
        .copied()
        .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The geometry the modal reserves, pinned as arithmetic rather than as literals (`HB` §9.5).
    ///
    /// 33 modules for a URI that is 37–45 bytes with its name (`ADR-0146`), four modules of quiet
    /// zone a side, and half the columns in rows. Written out here so that a change to `QUIET_ZONE`
    /// or to the level has to disagree with a number rather than quietly resize the modal's
    /// threshold — and the first assertion ties the reserved side to the version that is pinned, so
    /// the two cannot drift apart unnoticed.
    #[test]
    fn the_reserved_geometry_is_the_widest_code_plus_its_quiet_zone() {
        let version = u16::try_from(QR_VERSION).expect("a QR version is positive");
        assert_eq!(version * 4 + 17, QR_MODULES, "the side follows the version");
        assert_eq!(QUIET_ZONE, 4);
        assert_eq!(QR_COLUMNS, 41);
        assert_eq!(QR_ROWS, 21);
    }

    /// A realistic address encodes, and its matrix is the size the reserved geometry assumes.
    ///
    /// `socks://@192.168.3.2:2081#neko-2-2081` is 37 bytes, and this is the measurement `D-10` rests
    /// on, taken from the crate rather than from the standard's table.
    #[test]
    fn a_realistic_uri_encodes_at_the_pinned_version() {
        let matrix =
            qr_matrix("socks://@192.168.3.2:2081#neko-2-2081").expect("a 37-byte URI encodes");
        assert_eq!(matrix.len(), usize::from(QR_MODULES));
        assert!(
            matrix
                .iter()
                .all(|row| row.len() == usize::from(QR_MODULES)),
            "square"
        );
        assert!(
            matrix.iter().flatten().any(|module| *module),
            "a matrix of nothing is not a code"
        );
    }

    /// Every URI the product can build encodes, including the widest one (`ADR-0146`).
    ///
    /// This is the test that pinned version 4. The name adds up to 16 bytes to a URI that was already
    /// at version 3's ceiling, so `255.255.255.255:65535` — 45 bytes — no longer fits in 42, and
    /// [`qr_matrix`] would answer `None` for an address the product itself had just produced: a modal
    /// with the address and no code and no explanation.
    #[test]
    fn the_longest_uri_a_lan_address_can_produce_still_encodes() {
        let uri = neko_domain::lan::share_uri(std::net::Ipv4Addr::new(192, 168, 255, 255), 65535);
        assert_eq!(uri.len(), 45, "the widest URI the signature allows");
        let matrix = qr_matrix(&uri).unwrap_or_else(|| panic!("{uri} encodes"));
        assert_eq!(matrix.len(), usize::from(QR_MODULES));
    }

    /// The version is **pinned**, so a short address produces the same size as a long one.
    ///
    /// The crate would size each of these differently (its segmenter puts the digits in numeric
    /// mode). All are drawn at the pinned version here, and this is the test that keeps a future
    /// "let the encoder decide" from silently changing the modal's geometry — and, with it, the
    /// truth of the too-small sentence.
    #[test]
    fn the_version_is_pinned_so_every_address_renders_the_same_size() {
        for uri in [
            "socks://@10.0.0.5:2080#neko-5-2080",
            "socks://@192.168.3.2:2081#neko-2-2081",
            "socks://@255.255.255.255:65535#neko-255-65535",
        ] {
            let matrix = qr_matrix(uri).unwrap_or_else(|| panic!("{uri} encodes"));
            assert_eq!(
                matrix.len(),
                usize::from(QR_MODULES),
                "{uri} is drawn at the pinned version"
            );
        }
    }

    /// The half-block render is `ceil(side / 2)` lines of exactly `side` columns.
    ///
    /// The two numbers are the modal's threshold and the terminal's budget, so they are asserted
    /// together: a render that produced one line per module would be twice as tall as the modal
    /// reserves and would be dropped by its own check.
    #[test]
    fn the_render_is_half_as_tall_as_the_padded_code() {
        let matrix = qr_matrix("socks://@192.168.3.2:2081#neko-2-2081").expect("encodes");
        let lines = half_block_lines(&matrix);
        assert_eq!(lines.len(), usize::from(QR_ROWS));
        for line in &lines {
            let width: usize = line
                .spans
                .iter()
                .map(|span| span.content.chars().count())
                .sum();
            assert_eq!(width, usize::from(QR_COLUMNS));
        }
    }

    /// The quiet zone is background, and the colours are explicit and not the terminal's (`C12`).
    ///
    /// Three facts in one test because they are one decision: the first character is a space (the
    /// quiet zone), it carries the **white background** and the **black foreground** rather than a
    /// reset, and a corner of a real code is dark. A render that left the quiet zone unstyled would
    /// draw the modal's own background inside the code's margin, which is the same defect as an
    /// inverted code seen from the other side.
    #[test]
    fn the_quiet_zone_is_white_and_the_modules_are_black() {
        let matrix = qr_matrix("socks://@192.168.3.2:2081#neko-2-2081").expect("encodes");
        let lines = half_block_lines(&matrix);
        let first = &lines[0];
        assert_eq!(
            first.spans[0].content.chars().next(),
            Some(' '),
            "the top-left cell is inside the quiet zone"
        );
        assert_eq!(first.spans[0].style.fg, Some(Color::Rgb(0, 0, 0)));
        assert_eq!(first.spans[0].style.bg, Some(Color::Rgb(255, 255, 255)));

        let dark = lines
            .iter()
            .flat_map(|line| line.spans.iter())
            .any(|span| span.content.contains('█') || span.content.contains('▀'));
        assert!(dark, "a real code has dark modules");
    }

    /// A payload the encoder refuses is `None`, not a panic.
    ///
    /// The modal is a draw path, so this is the "must not crash on any input" half of the contract —
    /// the same rule `lan_interface` follows on the `m` window's draw path.
    #[test]
    fn an_unencodable_payload_is_none() {
        assert!(qr_matrix(&"x".repeat(5000)).is_none());
    }
}
