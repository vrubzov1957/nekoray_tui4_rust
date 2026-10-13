//! The Share-over-LAN modal's render (`nekotui-lan-share-implementation-handbook-v1.md` §9.6).
//!
//! Three screens, computed rather than stored (`D-06`): [`ShareStage`] is derived from `applied`, the
//! pending slot and the modal's own state by [`share_stage`], and this module only decides how each
//! one is drawn. That is what keeps the modal from claiming a state the runtime is not in (`R-01`) —
//! there is no field to go stale.
//!
//! # The texts are the specification
//!
//! Every sentence here is `HB` §9.6's, verbatim, and the handbook says why: part of the text is a
//! *risk statement* — "Anyone on this network who can reach the address can use this connection" — and
//! part of it is the answer to the question the user is about to have ("If it does not connect, your
//! firewall may be blocking sing-box…"). Rewording either is a product decision, not a copy edit, so
//! the strings are `const`s with the section they come from named above them and a test that pins the
//! ones a user acts on.
//!
//! # The layout
//!
//! The address and the URI are above the code and the hint is below it, in that order, because the
//! address is what the user came for: when the terminal is too short for everything, the code is
//! dropped first (with a sentence saying so) and the hint collapses before that. The order of the
//! removals is the order of importance, and it is implemented by building the lines in importance
//! order and truncating from the end — except for the command line, which is pinned because a screen
//! with no visible keys is a screen a user cannot leave.

use crate::{
    qr,
    state::{ConnectOrigin, ShareStage, ShareState, UiState, share_stage},
};
use ratatui::{
    Frame,
    layout::{Margin, Rect},
    text::Line,
    widgets::{Block, Paragraph},
};

/// `HB` §9.6, "Pick".
const PICK_HEADER: &str = "Choose a connection to share with devices on your local network.";
/// `HB` §9.6, "Pick", the key line.
const PICK_KEYS: &str = "↑↓ select   Enter share   Esc close";
/// `HB` §9.6, "Pick, нет соединений".
const PICK_EMPTY: &str = "Connect a server first, then share it.";
/// `HB` §9.6, "Ready".
const READY_HEADER: &str = "Share this address with devices on your local network:";
/// `HB` §9.6, "Ready, адреса нет".
const READY_NO_ADDRESS: [&str; 2] = [
    "No local network address was found. Connect to Wi-Fi or Ethernet,",
    "then reopen this window.",
];
/// `HB` §9.6, "Ready", the key line.
const READY_KEYS: &str = "y copy address   _ stop sharing   r refresh   Esc back";
/// `HB` §9.6, the terminal-too-short sentence.
///
/// The two numbers are `qr::QR_COLUMNS` and `qr::QR_ROWS` — the size the code is *drawn* at, which
/// moved from 37×19 to 41×21 when the URI gained its name (`ADR-0146`) and the pinned version followed
/// it to 4. `HB` §9.6 fixes the sentence's wording, not the arithmetic inside it, and a sentence that
/// named a size the code no longer is would be a false statement on the one screen where the user is
/// being told the truth about a failure. A test below parses the two numbers out of this string and
/// compares them with the constants, which is what stops the two from drifting.
const QR_TOO_SMALL: &str =
    "Terminal too small for the QR code (needs 41×21). The address is shown above.";

/// `HB` §9.6, "Enabling, PRIMARY".
const ENABLING_PRIMARY: &str =
    "Enabling LAN sharing for PRIMARY. Connections through PRIMARY restart for a moment.";
/// `HB` §9.6, "Enabling, AUX".
const ENABLING_AUX: &str = "Enabling LAN sharing restarts all AUX channels for a moment.";
/// `HB` §9.6, "Выключение", the PRIMARY half.
const DISABLING_PRIMARY: &str = "Disabling LAN sharing for PRIMARY…";
/// The AUX half of the same sentence.
///
/// `HB` §9.6 gives only the PRIMARY line for the disabling direction, while the enabling direction has
/// both. Printing "PRIMARY" over an AUX channel would be the interface naming a connection it is not
/// acting on, so the parallel form is used here and the gap is recorded in the iteration report rather
/// than papered over.
const DISABLING_AUX: &str = "Disabling LAN sharing for AUX channels…";

/// `HB` §9.6, the "How to use this address" hint, one entry per line, in the fixed order the handbook
/// fixes.
///
/// The bullet lines are already wrapped for the modal's width, so this is not text to be re-flowed —
/// it is a list of lines to be *truncated* when the terminal is short, which is why it is an array and
/// not one string.
const HINT: [&str; 18] = [
    "How to use this address",
    "• It works only on your local network: the same Wi-Fi or router. It is not",
    "  reachable from the internet.",
    "• In your device or app, add a SOCKS5 proxy with this address. No username",
    "  or password is needed. This address has no password.",
    "• Switching the Primary server keeps this port, so devices already set up",
    "  keep working without changes. Other AUX servers use their own ports while",
    "  their connection is running.",
    "• If the address changes (for example, after you reconnect to Wi-Fi), reopen",
    "  this window and set the new address on your devices.",
    "• Anyone on this network who can reach the address can use this connection.",
    "• Traffic from devices uses your current PRIMARY or AUX server. If the chain",
    "  is on, AUX traffic goes through PRIMARY.",
    "• Some guest or hotspot networks isolate devices from each other. Sharing",
    "  will not work on those.",
    "• If it does not connect, your firewall may be blocking sing-box from accepting",
    "  incoming connections. Allow sing-box when the firewall asks. On Windows, the",
    "  Public network profile blocks incoming connections by default.",
];

/// Draw the Share modal.
///
/// `pending` is the origin of the runtime move in flight, passed in rather than read from state
/// because [`crate::app::PendingWork`] is not part of [`UiState`] and a copy of it inside the state
/// would be a second answer to "is a move running" that could drift. The render is a pure function of
/// what it is handed, which is what lets the stage be computed here at all.
pub(crate) fn render(
    frame: &mut Frame,
    area: Rect,
    block: Block<'_>,
    state: &UiState,
    share: &ShareState,
    pending: Option<ConnectOrigin>,
) {
    frame.render_widget(block.title(" Share over LAN "), area);
    let inner = area.inner(Margin {
        horizontal: 1,
        vertical: 1,
    });
    if inner.width == 0 || inner.height == 0 {
        return;
    }
    let phase = share_stage(share, &state.runtime.applied, pending.as_ref());
    let lines = match phase {
        ShareStage::Pick => pick_lines(state, share, inner),
        ShareStage::Enabling { enabled } => enabling_lines(state, share, enabled),
        ShareStage::Ready => ready_lines(state, share, inner),
    };
    // No `Wrap`: every line is composed for this width, and letting the widget re-flow them would
    // break the QR's block characters across rows.
    frame.render_widget(Paragraph::new(lines), inner);
}

/// The Pick screen: the connection list, the last refusal, and the key line.
///
/// The list is [`UiState::shareable_connections`]'s — the same call the key handler walks — so the `>`
/// marker and `Enter` cannot disagree about which row the cursor is on.
fn pick_lines(state: &UiState, share: &ShareState, inner: Rect) -> Vec<Line<'static>> {
    let mut lines = vec![Line::from(PICK_HEADER), Line::from("")];
    let connections = state.shareable_connections();
    if connections.is_empty() {
        lines.push(Line::from(PICK_EMPTY));
    } else {
        for (index, connection) in connections.iter().enumerate() {
            let marker = if index == share.cursor { ">" } else { " " };
            let role = if connection.primary { "PRIMARY" } else { "AUX" };
            // The designation is the traffic header's (`modal::slot_designation`), so a server is
            // named here the way it is named everywhere else rather than by its id.
            let designation = super::slot_designation(state, connection.server_id)
                .map_or_else(String::new, |label| format!(" → {label}"));
            let shared = if connection.share_lan { " · LAN" } else { "" };
            lines.push(Line::from(format!(
                "{marker} {role:<7} {}{designation}{shared}",
                connection.socks_addr
            )));
        }
    }
    if let Some(error) = &share.error {
        lines.push(Line::from(""));
        lines.extend(wrap(error, inner.width));
    }
    // The key line is pinned to the bottom of the modal, so the list can be as long as it likes
    // without pushing the way out off the screen — the same reason the `m` window pins its own.
    pin_keys(&mut lines, PICK_KEYS, inner);
    lines
}

/// The Enabling screen: one sentence naming the direction and the cost (`HB` §9.2, §3.9).
///
/// The sentence depends on the **role** of the connection being shared, which is read from `applied`
/// rather than remembered: a Primary restart and an AUX restart are different disruptions, and the
/// handbook gives a different sentence for each. An unknown selection reads as PRIMARY, which is the
/// more cautious of the two — it promises the larger disruption rather than the smaller one.
fn enabling_lines(state: &UiState, share: &ShareState, enabled: bool) -> Vec<Line<'static>> {
    let primary = share
        .selected
        .and_then(|id| {
            state
                .runtime
                .applied
                .connections
                .iter()
                .find(|connection| connection.server_id == id)
        })
        .is_none_or(|connection| connection.primary);
    let sentence = match (enabled, primary) {
        (true, true) => ENABLING_PRIMARY,
        (true, false) => ENABLING_AUX,
        (false, true) => DISABLING_PRIMARY,
        (false, false) => DISABLING_AUX,
    };
    vec![Line::from(""), Line::from(sentence)]
}

/// The Ready screen: the URI, the interface, the code, the hint and the key line (`HB` §9.6).
///
/// # The order of the removals
///
/// Everything is composed in importance order and then truncated from the end against the real inner
/// height, with the key line pinned. So a short terminal loses the hint first, then the code (replaced
/// by the sentence that says so), and never the address — which is the one thing on the screen the
/// user cannot get anywhere else in the interface.
fn ready_lines(state: &UiState, share: &ShareState, inner: Rect) -> Vec<Line<'static>> {
    let mut lines = vec![Line::from(READY_HEADER)];
    let uri = state.share_uri_for(share);
    let address = share.current_address();
    match (&uri, address) {
        (Some(uri), Some(interface)) => {
            lines.push(Line::from(format!("  {uri}")));
            lines.push(Line::from(format!(
                "  interface: {} ({})   address {} of {}  (Tab: next)",
                interface.name,
                interface.address,
                share.address_index + 1,
                share.addresses.len(),
            )));
        }
        // No address found is a state the modal states rather than an error it reports (`HB` §9.6):
        // the connection is shared and the runtime is listening, and there is simply no LAN interface
        // to name. The key line still works — `_` stops the share from here.
        _ => lines.extend(READY_NO_ADDRESS.iter().map(|line| Line::from(*line))),
    }
    if let Some(error) = &share.error {
        lines.push(Line::from(""));
        lines.extend(wrap(error, inner.width));
    }

    // The key line is reserved before the code is considered: it is the one line that must survive,
    // so the budget for everything else is the inner height minus it.
    let reserved = 1;
    let budget = usize::from(inner.height).saturating_sub(reserved);
    let above = lines.len();
    let qr_lines = uri
        .as_deref()
        .and_then(qr::qr_matrix)
        .map(|matrix| qr::half_block_lines(&matrix));

    match qr_lines {
        // The code fits with the lines above it and the key line below: draw it, then as much of the
        // hint as is left.
        Some(qr_lines) if inner.width >= qr::QR_COLUMNS && above + 1 + qr_lines.len() <= budget => {
            lines.push(Line::from(""));
            lines.extend(qr_lines);
            // The blank line and the hint are added **only when a hint line fits**. The budget above
            // already reserved the key line, so when the code has used all of it there is nothing
            // left — and pushing the spacer anyway would make `lines.len()` equal the inner height,
            // which is exactly the case in which `pin_keys` cannot pad and the key line is lost. A
            // screen with a code and no way out is worse than a screen with no hint.
            let hint_budget = budget.saturating_sub(lines.len() + 1);
            if hint_budget > 0 {
                lines.push(Line::from(""));
                lines.extend(HINT.iter().take(hint_budget).map(|line| Line::from(*line)));
            }
        }
        // No room for the code. Said out loud rather than silently omitted, and only when there *is*
        // a code — a URI that does not encode has nothing to apologise for.
        Some(_) if above + 1 < budget => {
            lines.push(Line::from(""));
            lines.extend(wrap(QR_TOO_SMALL, inner.width));
        }
        _ => {}
    }
    pin_keys(&mut lines, READY_KEYS, inner);
    lines
}

/// Put the key line at the bottom of the inner area, padding with blank lines as needed.
///
/// The padding is what makes the line *pinned* rather than merely last: without it the keys would ride
/// up under the address on a tall terminal, and the eye would have to hunt for them on every screen.
/// When the content is already taller than the area the line simply follows it, which is the honest
/// outcome — the terminal is too small for everything and the address above is what matters.
fn pin_keys(lines: &mut Vec<Line<'static>>, keys: &'static str, inner: Rect) {
    let height = usize::from(inner.height);
    if lines.len() >= height {
        return;
    }
    while lines.len() + 1 < height {
        lines.push(Line::from(""));
    }
    lines.push(Line::from(keys));
}

/// Break `text` into lines that fit `width`, without splitting a word.
///
/// Used only for the two messages that are sentences rather than pre-wrapped prose — a refusal and the
/// terminal-too-short note. The hint is *not* wrapped: `HB` fixes its line breaks, and re-flowing it
/// would change a text the handbook owns.
///
/// A word longer than the width is emitted on its own line rather than cut, because a truncated word
/// in a refusal is worse than a line that overflows: the user has to be able to read the reason.
fn wrap(text: &str, width: u16) -> Vec<Line<'static>> {
    let width = usize::from(width).max(1);
    let mut lines: Vec<Line<'static>> = Vec::new();
    let mut current = String::new();
    for word in text.split_whitespace() {
        if current.is_empty() {
            current.push_str(word);
        } else if current.chars().count() + 1 + word.chars().count() <= width {
            current.push(' ');
            current.push_str(word);
        } else {
            lines.push(Line::from(std::mem::take(&mut current)));
            current.push_str(word);
        }
    }
    if !current.is_empty() {
        lines.push(Line::from(current));
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The refusal sentence and the too-small note wrap without losing a word.
    ///
    /// The failure this pins is a truncation, not a layout: `HB` §10.2's refusals are the *reason* a
    /// keypress did nothing, so a line that dropped the last word would leave the user with a sentence
    /// that says something else.
    #[test]
    fn a_wrapped_sentence_keeps_every_word() {
        let lines = wrap(QR_TOO_SMALL, 40);
        let joined = lines
            .iter()
            .map(|line| {
                line.spans
                    .iter()
                    .map(|span| span.content.as_ref())
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join(" ");
        assert_eq!(
            joined.split_whitespace().count(),
            QR_TOO_SMALL.split_whitespace().count()
        );
        assert!(lines.len() > 1, "the sentence is longer than 40 columns");
    }

    /// The handbook's texts are the ones in the build (`HB` §9.6).
    ///
    /// The two sentences a user acts on are pinned literally: the key line, which is how the modal is
    /// left and how the address is copied, and the too-small note, which names the size the handbook
    /// fixes. A test rather than a comment because these are the strings a copy edit would silently
    /// change.
    #[test]
    fn the_key_line_and_the_size_note_are_the_handbooks() {
        assert_eq!(
            READY_KEYS,
            "y copy address   _ stop sharing   r refresh   Esc back"
        );
        assert_eq!(
            QR_TOO_SMALL,
            "Terminal too small for the QR code (needs 41×21). The address is shown above."
        );
        assert!(PICK_KEYS.contains("Enter share"));
    }

    /// The size the sentence names is the size the code is drawn at.
    ///
    /// A user who makes the terminal taller because a sentence told them to is acting on a number,
    /// and a number that had drifted from [`qr::QR_COLUMNS`] / [`qr::QR_ROWS`] would send them to a
    /// height that still does not fit. Parsing the string is the only way to assert the link: the
    /// sentence is a `const` the handbook owns, so it cannot be composed from the constants.
    #[test]
    fn the_too_small_sentence_names_the_size_the_code_is_drawn_at() {
        let numbers = QR_TOO_SMALL
            .split_once("needs ")
            .and_then(|(_, rest)| rest.split_once(')'))
            .and_then(|(pair, _)| pair.split_once('×'))
            .expect("the sentence names a size");
        let (columns, rows): (u16, u16) = (
            numbers.0.parse().expect("the width is a number"),
            numbers.1.parse().expect("the height is a number"),
        );
        assert_eq!(columns, qr::QR_COLUMNS);
        assert_eq!(rows, qr::QR_ROWS);
    }

    /// The hint keeps the handbook's order and its fixed line breaks.
    ///
    /// Order is the point: the first line names the section and the second says the address works only
    /// on the local network — the one fact a user who is about to type it into a phone in another city
    /// needs first.
    #[test]
    fn the_hint_starts_with_the_local_network_rule() {
        assert_eq!(HINT[0], "How to use this address");
        assert!(HINT[1].contains("only on your local network"));
        assert!(HINT.iter().any(|line| line.contains("no password")));
        assert!(HINT.iter().any(|line| line.contains("firewall")));
    }
}
