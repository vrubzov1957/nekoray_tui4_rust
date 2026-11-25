use crate::{
    action::{HotkeyContext, bindings},
    layout::centered,
    state::{ConnectOrigin, ModalState, UiState},
    theme, traffic,
};
/// The Share-over-LAN modal's own render (`nekotui-lan-share-implementation-handbook-v1.md` §9.6).
///
/// A child module rather than another arm of the match below, because the modal is three screens with
/// their own texts and its own geometry rules; the arm that dispatches to it is two lines, which is
/// what a child module is for.
mod share;
#[cfg(feature = "warp")]
use neko_domain::WarpTunnelKind;
use ratatui::{
    Frame,
    layout::{Constraint, Layout, Margin},
    style::{Modifier, Style},
    text::{Line, Span, Text},
    widgets::{Block, Borders, Clear, Paragraph, Wrap},
};
use std::net::Ipv4Addr;

/// Pad an ASCII row to the panel's inner width so an inverted selection covers the whole line.
///
/// The selector is the main table's idiom (`ADR-0217`): a highlighted row, not a `>` marker. A
/// highlight that stops at the last glyph is a chip, which reads as a button; the user asked for the
/// row.
fn fill_row(text: String, width: usize) -> String {
    let length = text.chars().count();
    if length >= width {
        return text;
    }
    let mut row = text;
    row.push_str(&" ".repeat(width - length));
    row
}

/// One row of the `Groups` modal: the plain text the wrapping/scroll arithmetic measures, and the
/// styled spans the draw uses.
///
/// The text is stored rather than re-derived because two callers need bytes, not style: the modal
/// counts wrapped rows from it, and the tests read the sentence without caring which span says it.
/// `Deref<Target = str>` keeps `contains`/`starts_with` on the row itself.
#[derive(Debug)]
pub(crate) struct GroupRow {
    pub(crate) text: String,
    spans: Vec<Span<'static>>,
    pub(crate) selected: bool,
}

impl GroupRow {
    /// The row as ratatui draws it.
    ///
    /// A selected row gets [`theme::SELECTION`] behind **every** span and is padded to a whole
    /// number of viewport lines. Padding to a multiple of the width rather than to one width is what
    /// makes a wrapped cursor cover its continuation too, instead of a background that stops in the
    /// middle of a name. The foregrounds stay: the yellow count and the white name are information,
    /// and a selection that repainted them all one colour would hide what the row is saying.
    pub(crate) fn line(&self, width: u16) -> Line<'static> {
        let selected_style =
            |span: &Span<'static>| span.style.bg(theme::SELECTION).add_modifier(Modifier::BOLD);
        let mut spans: Vec<Span<'static>> = self
            .spans
            .iter()
            .map(|span| {
                let style = if self.selected {
                    selected_style(span)
                } else {
                    span.style
                };
                Span::styled(span.content.to_string(), style)
            })
            .collect();
        if self.selected {
            let width = usize::from(width).max(1);
            let length = unicode_width::UnicodeWidthStr::width(self.text.as_str());
            let target = length.div_ceil(width).max(1) * width;
            let pad = target.saturating_sub(length);
            if pad > 0 {
                spans.push(Span::styled(
                    " ".repeat(pad),
                    Style::default().bg(theme::SELECTION),
                ));
            }
        }
        Line::from(spans)
    }
}

impl std::ops::Deref for GroupRow {
    type Target = str;

    fn deref(&self) -> &Self::Target {
        &self.text
    }
}

impl std::fmt::Display for GroupRow {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.text)
    }
}

/// Accumulates a row's plain text and styled spans in one pass, so the two cannot disagree about
/// what the row says.
#[derive(Default)]
struct RowText {
    text: String,
    spans: Vec<Span<'static>>,
}

impl RowText {
    fn push(&mut self, value: impl Into<String>, style: Style) {
        let value = value.into();
        self.text.push_str(&value);
        self.spans.push(Span::styled(value, style));
    }
}

/// The rows of the `Groups` modal, in the order `[`/`]` walks: the virtual `Zapret` entry first,
/// while the raw tier is enabled, then every group the user manages in the order `state.group_sort`
/// asks for.
///
/// One function rather than an inline `map`, because the offset it introduces is a contract shared
/// with the input handler (`app.rs`, `ModalState::GroupManager`): that handler moves `index` over the
/// SAME range this renders, so position 0 means one thing in both files — the virtual entry when it
/// is present, the first managed group otherwise. A row list computed here and a cursor computed
/// there is exactly the kind of drift that makes the highlight sit on one row while Enter acts on
/// another.
///
/// The order is `state.group_order()`'s, which is also `group_ref_at`'s and the group bar's: the
/// sort is a property of the *view*, so every surface that numbers or walks the list has to read the
/// same permutation or the modal would list rows the `]` key does not visit.
///
/// # What a row says, and in which colour
///
/// The cursor is the background of the selected row (`GroupRow::line`), so there is no `>` glyph.
/// `*` still marks what the main table is showing right now — `status.current_group_id` for a
/// managed group, `zapret_view` for the virtual one — in green. Everything else except the name and
/// the count is muted: the position, the kind (`Manual`/`Subscription`), `srv`, `rev`, and the
/// tester mark. The name is the one white value, and the server **count** is yellow, because it is
/// the number the eye scans for.
///
/// # There is exactly one `Zapret` row, and it is the virtual one
///
/// `state.groups` holds only groups the user manages — [`UiState::set_groups`] drops the raw tier's
/// storage partition on the way in, and the field's documentation argues why. So this modal shows the
/// catalog of strategies **once**, as the virtual entry the raw tier owns; the partition is a row
/// `zapret_strategies.group_id` hangs from, not a second group, and it is not listed here. That is
/// the fix for the reported defect, where the same catalog appeared twice and the manageable-looking
/// half of it read as empty because it counted servers.
///
/// The virtual row carries the type `Zapret` (where a managed row prints `Manual`/`Subscription`)
/// because the modal's job is to say what kind of entry each line is.
pub(crate) fn group_manager_rows(state: &UiState, index: usize) -> Vec<GroupRow> {
    let muted = Style::default().fg(theme::MUTED);
    let name = Style::default().fg(theme::TEXT);
    let count = Style::default().fg(theme::YELLOW);
    let current = Style::default()
        .fg(theme::GREEN)
        .add_modifier(Modifier::BOLD);
    let mut rows = Vec::new();
    let offset = usize::from(state.zapret_entry_present());
    if offset > 0 {
        let mut row = RowText::default();
        // The `*` is a fact about the table, not about the cursor; the cursor is the background.
        row.push(
            if state.zapret_view { "*" } else { " " },
            if state.zapret_view { current } else { muted },
        );
        row.push(format!(" {:>2}. ", 1), muted);
        row.push("Zapret", name);
        // The strategy count is the row's number, and every other row's count is yellow: the eye
        // scans this column, and a grey number here read as a property of the view rather than as
        // the size of the catalogue.
        row.push(" · Zapret · ", muted);
        row.push(state.zapret_strategies().len().to_string(), count);
        row.push(" strategies · virtual", muted);
        rows.push(GroupRow {
            text: row.text,
            spans: row.spans,
            selected: index == 0,
        });
    }
    let current_id = state.status.current_group_id;
    rows.extend(state.group_order().iter().enumerate().map(|(i, &group)| {
        let position = i + offset;
        let g = &state.groups[group];
        let is_current = Some(g.id) == current_id;
        let mut row = RowText::default();
        row.push(
            if is_current { "*" } else { " " },
            if is_current { current } else { muted },
        );
        row.push(format!(" {:>2}. ", position + 1), muted);
        row.push(g.name.clone(), name);
        row.push(" · ", muted);
        // `0032`: a subscription's last refresh produced a number, and the row keeps it beside the
        // kind because that is where the reader already looks for "what is this group". The
        // surviving `srv` count follows on the same line, and the pair is the whole comparison.
        if let Some(valid) = g.subscription_valid {
            row.push("Subscription", muted);
            // The number of nodes the subscription produced is a **fact about the last refresh**, not
            // the size of the group: grey, like the rest of the row's metadata. Only the live count
            // below is yellow, because it is the number the eye scans for (iteration 95).
            row.push(format!(" ({valid})"), muted);
        } else {
            row.push(format!("{:?}", g.kind), muted);
        }
        row.push(" · ", muted);
        row.push(g.server_count.to_string(), count);
        row.push(" srv · ", muted);
        row.push(format!("rev {}", g.revision), muted);
        push_test_mark(
            &mut row,
            state,
            g.id,
            g.last_test_at_ms,
            g.last_test_kind,
            g.last_opened_at_ms,
            muted,
            count,
        );
        GroupRow {
            text: row.text,
            spans: row.spans,
            selected: position == index,
        }
    }));
    rows
}

/// The rows of the `P` window: the routers (`ADR-0247`).
///
/// Row `0` is the fixed **Off** entry and is never stored or deletable: selecting it parks the
/// active router, and the `*` leaves every router row. The stored routers follow in creation order,
/// which is the store's order — selecting one marks it and never moves it.
///
/// A stored row says what the router's default output is, how many channels it serves and how many
/// rules it holds. A router whose active self names a port nothing is listening on is **red**
/// (`ADR-0247`): routing keeps working for every other destination, and the colour is the one place
/// the window can say that one rule cannot be honoured. The name is green for the router in use and
/// white otherwise; red wins over both, because a broken active router is the thing to fix.
pub(crate) fn profile_manager_rows(state: &UiState, index: usize) -> Vec<GroupRow> {
    let muted = Style::default().fg(theme::MUTED);
    let name = Style::default().fg(theme::TEXT);
    let active = Style::default()
        .fg(theme::GREEN)
        .add_modifier(Modifier::BOLD);
    let broken = Style::default().fg(theme::RED).add_modifier(Modifier::BOLD);
    let count = Style::default().fg(theme::YELLOW);
    // Position `0` is the virtual **Off** entry (`ADR-0247`): it is always there, it is the base
    // state, and selecting it drops the `*` from every router. The stored routers follow in creation
    // order — a fixed list, so selecting one never moves a row under the cursor.
    let mut rows = Vec::with_capacity(state.profiles.len() + 1);
    let off = state.routing_off() || state.status.active_profile_id.is_none();
    let mut row = RowText::default();
    row.push(
        if off { "*" } else { " " },
        if off { active } else { muted },
    );
    row.push(format!(" {:>2}. ", 0), if off { active } else { muted });
    row.push(format!("{:<22}", "Off"), if off { active } else { name });
    row.push(format!("{:<9}", "—"), muted);
    row.push("no shuffling is applied", muted);
    rows.push(GroupRow {
        text: row.text,
        spans: row.spans,
        selected: index == 0,
    });
    for (position, profile) in state.profiles.iter().enumerate() {
        // "In use" is the same predicate the header uses: the flag must not mark a parked router as
        // the one whose rules are on the wire.
        let current = profile.active && !state.routing_off();
        let missing = if current {
            state.router_missing_ports(profile)
        } else {
            Vec::new()
        };
        let rules = state.profile_rules.get(&profile.id).map_or(0, Vec::len);
        let ports = profile.ports.len();
        let mut row = RowText::default();
        row.push(
            if current { "*" } else { " " },
            if current { active } else { muted },
        );
        row.push(
            format!(" {:>2}. ", position + 1),
            if current { active } else { muted },
        );
        row.push(
            format!("{:<22}", profile.name),
            if !missing.is_empty() {
                broken
            } else if current {
                active
            } else {
                name
            },
        );
        row.push(
            format!("{:<9}", format!("{ports} inbound")),
            if ports == 0 { muted } else { count },
        );
        row.push(
            format!("{rules} rule{}", if rules == 1 { "" } else { "s" }),
            muted,
        );
        if !missing.is_empty() {
            row.push(
                format!(
                    " · missing {}",
                    missing
                        .iter()
                        .map(|port| format!(":{port}"))
                        .collect::<Vec<_>>()
                        .join(" ")
                ),
                broken,
            );
        }
        rows.push(GroupRow {
            text: row.text,
            spans: row.spans,
            selected: position + 1 == index,
        });
    }
    rows
}

/// The channel behind a local SOCKS port: its role and the node it dials.
///
/// The port list's whole question is "what is on 2081?", and a bare number cannot answer it. The
/// facts come from the **applied** runtime (that is the only place a listener is a fact) — the
/// second-level channels from `applied.connections`, a third-level one from the chain snapshot
/// (`ADR-0242`) — and the catalogue, which is the current group's names. A port the plan offers but
/// no channel holds is `None`, and the row says so instead of pretending a listener exists.
fn channel_of(state: &UiState, port: u16) -> Option<(&'static str, String)> {
    if let Some(connection) = state
        .runtime
        .applied
        .connections
        .iter()
        .find(|connection| connection.socks_addr.port() == port)
    {
        let role = if connection.primary { "primary" } else { "aux" };
        return Some((
            role,
            state.catalog.row(connection.server_id).map_or_else(
                || "a node outside this group".to_owned(),
                |row| row.name.to_string(),
            ),
        ));
    }
    let child = state
        .runtime
        .chain
        .mega
        .iter()
        .find(|child| child.port == port)?;
    Some((
        "third level",
        state.catalog.row(child.server).map_or_else(
            || "a node outside this group".to_owned(),
            |row| row.name.to_string(),
        ),
    ))
}

/// The tester mark on a group row: the type icon, then either the run in flight or the last run's
/// absolute local time.
///
/// The icon is **always** drawn, so a row never has to be read twice to know which tester it is
/// talking about. While an operation holds the group, the icon is that operation's kind followed by
/// yellow `testing...` and the operation's own progress `(done/total)`; the running half is read
/// from `state.status.operations` and disappears with the operation, never persisted. The counts
/// are the same snapshot the footer prints (`latency 42/324`): a sweep over thousands of nodes owes
/// the user how far it has got, not only that it is still running. Otherwise the icon is the last
/// measurement's kind (the clock as the neutral default when the database predates kinds) followed
/// by either `never` or the local wall-clock time of that measurement — `YYYY-MM-DD HH:MM`, not an
/// age, so it lines up with the user's other records rather than with the instant they happened to
/// open the modal.
fn push_test_mark(
    row: &mut RowText,
    state: &UiState,
    group_id: neko_domain::GroupId,
    last_at_ms: Option<i64>,
    last_kind: Option<neko_domain::GroupTestKind>,
    last_opened_at_ms: Option<i64>,
    muted: Style,
    active: Style,
) {
    use neko_domain::{GroupTestKind, OperationKind, OperationState};

    let scope = format!("group:{group_id}");
    let running = state.status.operations.iter().find(|operation| {
        matches!(
            operation.state,
            OperationState::Pending | OperationState::Running
        ) && matches!(
            operation.kind,
            OperationKind::LatencyTest | OperationKind::SpeedTest
        ) && operation
            .scope
            .as_deref()
            .is_some_and(|value| value == scope || value == "all-groups")
    });
    let kind = running
        .map(|operation| match operation.kind {
            OperationKind::SpeedTest => GroupTestKind::Speed,
            _ => GroupTestKind::Latency,
        })
        .or(last_kind)
        .unwrap_or(GroupTestKind::Latency);
    row.push(" · ", muted);
    row.push(
        test_icon(kind),
        if running.is_some() { active } else { muted },
    );
    if let Some(operation) = running {
        row.push(" testing...", active);
        if let Some(total) = operation.total {
            row.push(format!(" ({}/{})", operation.completed, total), active);
        }
    } else if let Some(at) = last_at_ms {
        row.push(
            format!(" {}", crate::local_time::format_local_datetime(at)),
            muted,
        );
        // `0032`: a measurement newer than the last opening is a result the user has not read. The
        // glyph is the separator dot the row already uses, painted in the count's yellow, so the mark
        // reads as "there is a number here" rather than as a fourth tester.
        if last_opened_at_ms.is_none_or(|opened| at > opened) {
            row.push(" •", active);
        }
    } else {
        row.push(" never", muted);
    }
}

/// The glyph the interface already uses for each tester: a clock for latency, up/down arrows for
/// speed.
///
/// `pub(crate)` because the footer's compact test entries (`ADR-0250`) print the same two glyphs: two
/// copies of the same mark would drift the first time one looked wrong.
pub(crate) fn test_icon(kind: neko_domain::GroupTestKind) -> &'static str {
    match kind {
        neko_domain::GroupTestKind::Latency => "⏱",
        neko_domain::GroupTestKind::Speed => "⇅",
    }
}

/// The first visible line of the `G` list.
///
/// The cursor is followed only when it would leave the window: `↑` inside an already-scrolled list
/// moves the highlight, not the rows. The previous rule anchored the window to the cursor's bottom
/// (`cursor_end - height`), which glued the highlight to the last visible line — every press
/// scrolled the whole list under a cursor that appeared not to move, the opposite of the server
/// table and of every other list in the interface. Wrapping still works because the visibility rule
/// runs against the wrapped position: a jump from the first row to the last lands on the last page,
/// and the presses after it move the cursor up through it.
///
/// `stored` is what the previous draw wrote back; the draw is the only place that knows
/// `view_height`. `total_lines` bounds the offset so the list cannot scroll past its end.
fn group_list_offset(
    stored: u16,
    cursor_start: u16,
    cursor_height: u16,
    view_height: u16,
    total_lines: u16,
) -> u16 {
    let max_offset = total_lines.saturating_sub(view_height);
    let mut offset = stored.min(max_offset);
    let cursor_end = cursor_start.saturating_add(cursor_height);
    // Down past the bottom edge: bring the cursor's last line into view.
    if cursor_end > offset.saturating_add(view_height) {
        offset = cursor_end.saturating_sub(view_height);
    }
    // Up past the top edge: the cursor becomes the first visible line.
    if offset > cursor_start {
        offset = cursor_start;
    }
    offset.min(max_offset)
}

/// Draw the modal, if one is open.
///
/// Takes `&mut UiState` for exactly one reason, and it is worth stating because every other arm
/// ignores it: the scroll offset of the `m` window, the help screen and the group manager is
/// **clamped here and written back**. The render is the only place that knows how tall the view is,
/// and the alternative — clamping only for display while the stored value stays beyond the end —
/// would make the first several `↑` presses look dead after a list shrank. For the group manager
/// the same write-back is what lets the cursor move inside a scrolled window instead of the list
/// scrolling under it (`group_list_offset`). This is the same shape as
/// `rows_formatted_this_frame`: a measurement only the draw can make, recorded for the code that has
/// to act on it.
///
/// `share_pending` is the origin of the runtime move in flight, or `None`. It is passed rather than
/// stored: the Share modal's stage is computed from it (`HB` §6.5, `D-06`), and the pending slot lives
/// in [`crate::app::PendingWork`], which is deliberately not part of the state — a copy inside
/// `UiState` would be a second answer to "is a move running" that could disagree with the first.
pub fn render(frame: &mut Frame, state: &mut UiState, share_pending: Option<ConnectOrigin>) {
    let Some(modal) = &state.modal else {
        return;
    };
    let (px, py) = match modal {
        ModalState::Help { .. } => (82, 86),
        ModalState::ServerDetails { .. } => (82, 82),
        // The snapshot modals are text, so they take the default width and a height that fits the
        // longest body — a partial restore lists one line per skipped element.
        ModalState::LayerNoSnapshot | ModalState::LayerRefused { .. } => (74, 50),
        ModalState::LayerSaveConfirm { .. } | ModalState::LayerRestoreConfirm { .. } => (74, 60),
        // `shift+t`'s three prompts are a heading, a dozen lines of prose and one pinned key row —
        // the default height would draw three quarters of an empty box around them.
        ModalState::TunAuxConfirm { .. }
        | ModalState::TunAuxNeedsAux { .. }
        | ModalState::TunAuxZapret { .. }
        | ModalState::SystemProxyAuxConfirm { .. }
        | ModalState::SystemProxyAuxNeedsAux { .. }
        // `shift+m`'s warning and its one confirmation (`ADR-0243`) are the same shape: a heading, a
        // paragraph or two and one pinned key row.
        | ModalState::MegaWarning { .. }
        | ModalState::MegaConfirm { .. } => (74, 50),
        // A preview is a report before it is an action: the rejected entry's reason is a sentence or
        // two, and a default-height box would cut the footer off the one screen that has to explain
        // why nothing will be imported.
        ModalState::ImportPreview { .. } => (74, 86),
        // The Share modal is the tallest: its Ready screen carries the address, the URI, a 19-row code
        // and an eighteen-line hint, and `HB` §9.5 fixes 96 % of the terminal as the height it may use.
        // The default `(74, 72)` would cut the code off at 30 rows, which is the size the handbook
        // recommends for exactly this screen.
        ModalState::Share(_) => (74, 96),
        // The endpoint table and its five columns need the room; at 74 % the address column was the
        // first thing to shrink (`ADR-0217`).
        #[cfg(feature = "warp")]
        ModalState::WarpAdd { .. } => (88, 80),
        // The router settings screen is a form, a port list and a live rule table; the table needs
        // the room, and the default 72 % cuts the footer (`ADR-0247`).
        ModalState::ProfileEdit { .. } => (88, 88),
        ModalState::ProfileManager { .. } => (78, 70),
        _ => (74, 72),
    };
    let area = centered(px, py, frame.area());
    frame.render_widget(Clear, area);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(Style::default().fg(theme::BLUE))
        .style(Style::default().bg(theme::MANTLE).fg(theme::TEXT));
    // Set by the arms whose content scrolls; consumed after the match, once the borrow of
    // `state.modal` this match holds has ended.
    let mut clamped_scroll: Option<u16> = None;
    match modal {
        ModalState::Help { scroll } => {
            let mut lines = Vec::new();
            for context in [HotkeyContext::Global, HotkeyContext::Servers, HotkeyContext::Runtime, HotkeyContext::Groups, HotkeyContext::Shuffle, HotkeyContext::Modal] {
                lines.push(Line::from(Span::styled(format!(" {} ", context.title()), Style::default().fg(theme::PURPLE).add_modifier(Modifier::BOLD))));
                for b in bindings().filter(|b| b.context == context) {
                    lines.push(Line::from(vec![
                        Span::styled(format!("{:>12}", b.key), Style::default().fg(theme::BLUE).add_modifier(Modifier::BOLD)),
                        Span::raw("  "), Span::raw(b.label),
                    ]));
                }
            }
            // The list is taller than the window, so it scrolls — and the hint that says so is a
            // **pinned footer**, the shape `GroupManager` and the `m` window already use. Folding it
            // into the scrolling text would let it ride off the bottom edge, which is the failure the
            // other two fixed.
            let hint = "\n ↑↓ / jk scroll · PgUp/PgDn page · Home/End · Esc close";
            let inner = area.inner(Margin {
                horizontal: 1,
                vertical: 1,
            });
            if inner.width == 0 || inner.height == 0 {
                return;
            }
            let footer_height = wrapped_line_count(hint, inner.width)
                .min(inner.height.saturating_sub(1).max(1));
            let chunks = Layout::vertical([Constraint::Min(1), Constraint::Length(footer_height)])
                .split(inner);
            let view = chunks[0];
            // Measured the way the paragraph draws: one wrapped row per logical line, so a key row
            // whose label pushes it past the width counts as the two rows it occupies. A total that
            // ignored wrapping would stop the scroll a few rows short of the last context.
            let total = lines
                .iter()
                .map(|line| {
                    let text: String = line
                        .spans
                        .iter()
                        .map(|span| span.content.as_ref())
                        .collect();
                    wrapped_line_count(&text, view.width)
                })
                .fold(0u16, u16::saturating_add);
            // Clamped here and written back after the match, for the reason the `m` window's offset
            // is: the draw is the only place that knows the view height, and `End` stores a sentinel
            // rather than a maximum.
            let offset = (*scroll).min(total.saturating_sub(view.height));
            clamped_scroll = Some(offset);
            frame.render_widget(block.title(" Help / hotkeys "), area);
            frame.render_widget(
                Paragraph::new(lines)
                    .wrap(Wrap { trim: false })
                    .scroll((offset, 0)),
                view,
            );
            frame.render_widget(Paragraph::new(hint).wrap(Wrap { trim: false }), chunks[1]);
        }
        ModalState::AddServers { input, title, .. } => {
            // An empty `a` drew an empty box, which reads as a broken modal rather than as "waiting
            // for a paste" (iteration 93, item 5). The input already goes through the one
            // import → normalize → parse path; the body only has to say what that path accepts, so
            // this is a hint and no second mechanism (`ADR-0245`).
            let body = if input.trim().is_empty() {
                Text::from(vec![
                    Line::from(" Paste one share link, or a list with one link per line."),
                    Line::from(""),
                    Line::from(Span::styled(
                        " Links",
                        Style::default().fg(theme::BLUE).add_modifier(Modifier::BOLD),
                    )),
                    Line::from(
                        "   vless · vmess · trojan · ss · hysteria · hysteria2 · tuic",
                    ),
                    Line::from("   anytls · naive · socks · http(s) · wireguard"),
                    Line::from("   also: base64 subscription, Clash YAML, sing-box/Xray JSON, .conf file"),
                    Line::from(""),
                    Line::from(Span::styled(
                        " Keys",
                        Style::default().fg(theme::BLUE).add_modifier(Modifier::BOLD),
                    )),
                    Line::from("   Ctrl+V paste clipboard · Ctrl+Enter/F2 preview and import · Esc cancel"),
                ])
            } else {
                Text::from(input.as_str())
            };
            frame.render_widget(
                Paragraph::new(body)
                    .block(block.title(format!(
                        " {title} · Ctrl+Enter/F2 preview · Esc cancel "
                    )))
                    .wrap(Wrap { trim: false }),
                area,
            );
        }
        ModalState::ServerDetails {
            title,
            body,
            amnezia_conf,
            ..
        } => {
            // `C copy .conf` appears only on the node kind that has one (ADR-0206): a title that
            // promises an export the key then refuses is worse than a shorter title.
            let keys = if amnezia_conf.is_some() {
                " Y copy URI · C copy .conf · E edit · D delete · Esc close "
            } else {
                " Y copy URI · E edit · D delete · Esc close "
            };
            frame.render_widget(
                Paragraph::new(body.as_str())
                    .block(block.title(format!(" {title} ·{keys}")))
                    .wrap(Wrap { trim: false }),
                area,
            );
        }
        ModalState::EditServer { input, .. } => frame.render_widget(
            Paragraph::new(input.as_str()).block(block.title(" Edit server · one URI/config · Ctrl+Enter/F2 save · Esc cancel ")).wrap(Wrap { trim: false }), area),
        ModalState::ConfirmDelete => frame.render_widget(Paragraph::new("Delete cursor server? Enter confirms, Esc cancels.").block(block.title(" Confirm delete ")), area),
        ModalState::NewGroup { name, subscription, url, field, error, manager_index, .. } => {
            let active = match *field { 0 => "name", 1 => "kind", _ => "url" };
            let error_line = error.as_deref().map_or(String::new(), |value| format!("\n\nError: {value}"));
            let back = if manager_index.is_some() { "back to groups" } else { "cancel" };
            frame.render_widget(
                Paragraph::new(format!(
                    "{} Name: {name}\n{} Kind: {}\n{} URL: {}{}\n\nField: {active} · Tab/Shift+Tab switches · ←/→/Space toggles kind · Ctrl+Enter/F2 saves · Esc {back}{error_line}",
                    if *field == 0 { ">" } else { " " },
                    if *field == 1 { ">" } else { " " },
                    if *subscription { "subscription" } else { "manual" },
                    if *field == 2 { ">" } else { " " },
                    if *subscription { url.as_str() } else { "(disabled for manual group)" },
                    if *subscription && url.trim().is_empty() { "  [required]" } else { "" },
                ))
                .block(block.title(" New group "))
                .wrap(Wrap { trim: false }),
                area,
            );
        }
        ModalState::EditGroup { name, subscription, url, field, error, manager_index, .. } => {
            let active = match *field { 0 => "name", 1 => "kind", _ => "url" };
            let error_line = error.as_deref().map_or(String::new(), |value| format!("\n\nError: {value}"));
            let back = if manager_index.is_some() { "back to groups" } else { "cancel" };
            frame.render_widget(
                Paragraph::new(format!(
                    "{} Name: {name}\n{} Kind: {}\n{} URL: {}{}\n\nField: {active} · Tab/Shift+Tab switches · ←/→/Space toggles kind · Ctrl+Enter/F2 saves · Esc {back}{error_line}",
                    if *field == 0 { ">" } else { " " },
                    if *field == 1 { ">" } else { " " },
                    if *subscription { "subscription" } else { "manual" },
                    if *field == 2 { ">" } else { " " },
                    if *subscription { url.as_str() } else { "(disabled for manual group)" },
                    if *subscription && url.trim().is_empty() { "  [required]" } else { "" },
                ))
                .block(block.title(" Edit group "))
                .wrap(Wrap { trim: false }),
                area,
            );
        }
        ModalState::GroupDeleteConfirm { name, error, .. } => {
            let error_line = error.as_deref().map_or(String::new(), |value| format!("\n\nError: {value}"));
            frame.render_widget(
                Paragraph::new(format!(
                    "Delete group '{name}'?\n\nThis keeps the store/runtime invariants: the last group and an actively used group cannot be removed.\n\nEnter confirms · Esc returns to group manager{error_line}"
                ))
                .block(block.title(" Delete group "))
                .wrap(Wrap { trim: false }),
                area,
            );
        }
        ModalState::GroupDeleteRefused { title, body, .. } => frame.render_widget(
            Paragraph::new(body.as_str())
                .block(block.title(title.clone()))
                .wrap(Wrap { trim: false }),
            area,
        ),
        ModalState::GroupClose {
            group_id,
            name,
            cursor,
        } => {
            // A live group can be closed or merely hidden, and the difference is the whole point of
            // the question (`ADR-0252`): closing disconnects, hiding only takes the row away. The
            // `zapret` arm names the key that brings each back, because the reported defect was a
            // hidden group nobody could find again.
            let subject = if group_id.is_some() {
                format!("group '{name}'")
            } else {
                "the zapret tier".to_owned()
            };
            let marker = |row: u8| if *cursor == row { ">" } else { " " };
            let close = if group_id.is_some() {
                "Close the group and disconnect its nodes (and anything chained through them)"
            } else {
                "Stop the zapret tier"
            };
            let hide = if group_id.is_some() {
                "Hide only — keep connections running, `w` brings the group back"
            } else {
                "Hide only — keep packets steered, `z` brings the entry back"
            };
            frame.render_widget(
                Paragraph::new(format!(
                    "{subject} is live.\n\n{marker0} 1. {close}\n{marker1} 2. {hide}\n{marker2} 3. Cancel\n\nUp/Down select · Enter confirms · Esc cancels",
                    subject = subject,
                    marker0 = marker(0),
                    close = close,
                    marker1 = marker(1),
                    hide = hide,
                    marker2 = marker(2),
                ))
                .block(block.title(" Close live group? "))
                .wrap(Wrap { trim: false }),
                area,
            );
        }
        ModalState::GroupManager {
            index,
            scroll,
            error,
        } => {
            let rows = group_manager_rows(state, *index);
            let error_line = error.as_deref().map_or(String::new(), |value| format!("\n\nError: {value}"));
            let hint = format!("* current · ↑↓ select (wraps) · s sort · Shift+↑↓ / KJ reorder · Enter switch · N new · e edit · D delete · r reload · Esc close{error_line}");
            // The hotkey hint has to stay pinned to the bottom of the modal. Folding it into the
            // same scrolling paragraph let it ride along with the row list and disappear off the
            // bottom edge as soon as the cursor moved down a list taller than the viewport — the
            // regression this restores. Splitting the modal into a scrolling row area plus a
            // fixed footer keeps the hints visible wherever the (now wrapping) selection sits.
            let inner = area.inner(Margin { horizontal: 1, vertical: 1 });
            if inner.width == 0 || inner.height == 0 {
                return;
            }
            let footer = format!("\n{hint}");
            // Keep at least one row for the list so the footer never swallows the whole body.
            let footer_height = wrapped_line_count(&footer, inner.width)
                .min(inner.height.saturating_sub(1).max(1));
            let chunks = Layout::vertical([Constraint::Min(1), Constraint::Length(footer_height)]).split(inner);
            let list = chunks[0];
            let line_counts: Vec<u16> = if rows.is_empty() {
                vec![wrapped_line_count("(no groups)", list.width)]
            } else {
                rows.iter().map(|row| wrapped_line_count(row, list.width)).collect()
            };
            let cursor_start = line_counts.iter().take(*index).fold(0u16, |acc, &n| acc.saturating_add(n));
            let cursor_height = line_counts.get(*index).copied().unwrap_or(1);
            let total_lines = line_counts.iter().fold(0u16, |acc, &n| acc.saturating_add(n));
            let offset = group_list_offset(
                *scroll,
                cursor_start,
                cursor_height,
                list.height,
                total_lines,
            );
            clamped_scroll = Some(offset);
            // The active sort is in the *title* rather than only in the flash: the flash expires, and
            // a list that is visibly in an order the user did not arrange needs to keep saying so.
            // `added` is the name for `GroupSort::Original` — "the order they were added in", which
            // is what it is until a group is dragged.
            frame.render_widget(
                block.title(format!(" Groups · sort: {} ", state.group_sort.label())),
                area,
            );
            if rows.is_empty() {
                frame.render_widget(
                    Paragraph::new("(no groups)").wrap(Wrap { trim: false }),
                    list,
                );
            } else {
                // The selected row carries its own background (see `GroupRow::line`), so there is no
                // `>` glyph to draw and no separate highlight pass to disagree with the content.
                let lines: Vec<Line> = rows.iter().map(|row| row.line(list.width)).collect();
                frame.render_widget(
                    Paragraph::new(Text::from(lines))
                        .wrap(Wrap { trim: false })
                        .scroll((offset, 0)),
                    list,
                );
            }
            frame.render_widget(
                Paragraph::new(footer).wrap(Wrap { trim: false }),
                chunks[1],
            );
        }
        ModalState::ProfileManager {
            index,
            scroll,
            error,
        } => {
            let rows = profile_manager_rows(state, *index);
            let error_line = error
                .as_deref()
                .map_or(String::new(), |value| format!("\n! {value}"));
            let hint = format!(
                " * active · ↑↓ select · Enter apply · N new · e edit · D delete · Esc close{error_line}"
            );
            let inner = area.inner(Margin {
                horizontal: 1,
                vertical: 1,
            });
            if inner.width == 0 || inner.height == 0 {
                return;
            }
            let footer = format!("\n{hint}");
            let footer_height = wrapped_line_count(&footer, inner.width)
                .min(inner.height.saturating_sub(2).max(1));
            let chunks = Layout::vertical([
                Constraint::Length(1),
                Constraint::Min(1),
                Constraint::Length(footer_height),
            ])
            .split(inner);
            frame.render_widget(block.title(" Router shuffling "), area);
            frame.render_widget(
                Paragraph::new(Line::from(Span::styled(
                    format!(
                        "   #  {:<22} {:<9} {}",
                        "router", "inbound", "rules"
                    ),
                    Style::default().fg(theme::MUTED),
                ))),
                chunks[0],
            );
            let list = chunks[1];
            let line_counts: Vec<u16> = rows
                .iter()
                .map(|row| wrapped_line_count(row, list.width))
                .collect();
            let cursor_start = line_counts
                .iter()
                .take(*index)
                .fold(0u16, |acc, &n| acc.saturating_add(n));
            let cursor_height = line_counts.get(*index).copied().unwrap_or(1);
            let total_lines = line_counts.iter().fold(0u16, |acc, &n| acc.saturating_add(n));
            let offset = group_list_offset(
                *scroll,
                cursor_start,
                cursor_height,
                list.height,
                total_lines,
            );
            clamped_scroll = Some(offset);
            let lines: Vec<Line> = rows.iter().map(|row| row.line(list.width)).collect();
            frame.render_widget(
                Paragraph::new(Text::from(lines))
                    .wrap(Wrap { trim: false })
                    .scroll((offset, 0)),
                list,
            );
            frame.render_widget(
                Paragraph::new(footer).wrap(Wrap { trim: false }),
                chunks[2],
            );
        }
        ModalState::ProfileEdit {
            profile_id,
            name,
            candidates,
            served,
            ports_index,
            rules,
            rules_index,
            section,
            field,
            scroll: _scroll,
            error,
        } => {
            let title = if profile_id.is_some() {
                " Router shuffling · settings "
            } else {
                " Router shuffling · new "
            };
            frame.render_widget(block.title(title), area);
            let inner = area.inner(Margin {
                horizontal: 1,
                vertical: 1,
            });
            if inner.width == 0 || inner.height == 0 {
                return;
            }
            let width = usize::from(inner.width);
            let live = state.listening_ports();
            let muted = Style::default().fg(theme::MUTED);
            let plain = Style::default().fg(theme::TEXT);
            let invert = Style::default()
                .bg(theme::SELECTION)
                .fg(theme::TEXT)
                .add_modifier(Modifier::BOLD);
            // Full-width rows, the WARP panel's cursor (`ADR-0217`): a `>` marker next to a value
            // says nothing about which row the arrows are about to change. The background is the
            // cursor.
            let row = |text: String, focused: bool, base: Style| {
                Line::from(Span::styled(
                    fill_row(text, width),
                    if focused {
                        invert
                    } else if *section == 0 {
                        base
                    } else {
                        muted
                    },
                ))
            };
            let footer = match *section {
                1 => " ↑↓ port · Space/Enter in/out · Esc back · Ctrl+Enter/F2 save".to_owned(),
                2 => {
                    " ↑↓ rule · Space on/off · a add · Enter edit · d delete · J/K order · Esc back"
                        .to_owned()
                }
                _ => " ↑↓ row · Enter open · Ctrl+Enter/F2 save · Esc back".to_owned(),
            };
            let footer = match error {
                Some(value) => format!("! {value}\n{footer}"),
                None => footer,
            };
            let footer_height = wrapped_line_count(&footer, inner.width).clamp(1, 4);
            let ports_visible = candidates.len().clamp(1, 6);
            let chunks = Layout::vertical([
                Constraint::Length(5),
                Constraint::Length(u16::try_from(ports_visible + 1).unwrap_or(7)),
                Constraint::Min(4),
                Constraint::Length(footer_height),
            ])
            .split(inner);

            // The form. `Inbound ports` and `Shuffle rules` are **doors**, drawn as rows of the same
            // cursor: `Enter` on one enters that table, and `Esc` there comes back to the same row
            // (`ADR-0247`). There is no mode and no default target: the whole router is this pair.
            let general = Text::from(vec![
                row(
                    format!(" Name           [ {name:<44} ]"),
                    *section == 0 && *field == 0,
                    plain,
                ),
                Line::from(""),
                row(
                    format!(
                        " Inbound ports  {} of {} · Enter to choose   rules apply to traffic arriving here",
                        served.len(),
                        candidates.len()
                    ),
                    *section == 0 && *field == 1,
                    if served.is_empty() {
                        Style::default().fg(theme::YELLOW)
                    } else {
                        plain
                    },
                ),
                row(
                    format!(
                        " Shuffle rules  {} rule{} · Enter to edit   match a domain, leave through another port",
                        rules.len(),
                        if rules.len() == 1 { "" } else { "s" }
                    ),
                    *section == 0 && *field == 2,
                    plain,
                ),
                row(
                    " Save           Ctrl+Enter / F2".to_owned(),
                    *section == 0 && *field == 3,
                    muted,
                ),
            ]);
            frame.render_widget(Paragraph::new(general), chunks[0]);

            // The inbound ports. A port the plan no longer offers is still listed (it is in
            // `served`), so a router that outlived a channel can be repaired rather than silently
            // losing a port.
            let ports_title = if *section == 1 {
                " Inbound ports · Space in/out · Esc back"
            } else {
                " Inbound ports"
            };
            let port_offset = ports_index
                .saturating_sub(ports_visible.saturating_sub(1))
                .min(candidates.len().saturating_sub(ports_visible));
            let mut port_lines = vec![Line::from(Span::styled(
                format!(" {ports_title}"),
                muted,
            ))];
            if candidates.is_empty() {
                port_lines.push(Line::from(Span::styled(
                    "   (no channels in the plan)",
                    muted,
                )));
            } else {
                for (position, port) in candidates
                    .iter()
                    .enumerate()
                    .skip(port_offset)
                    .take(ports_visible)
                {
                    let on = served.contains(port);
                    let focused = *section == 1 && position == *ports_index;
                    let channel = channel_of(state, *port).map_or_else(
                        || "not connected".to_owned(),
                        |(role, name)| format!("{role} · {name}"),
                    );
                    let listening = if live.contains(port) {
                        "listening"
                    } else {
                        "offline"
                    };
                    port_lines.push(Line::from(Span::styled(
                        fill_row(
                            format!(
                                "   [{}] :{port}  {channel:<34} {listening}",
                                if on { "x" } else { " " }
                            ),
                            width,
                        ),
                        if focused {
                            invert
                        } else if on {
                            Style::default().fg(theme::GREEN)
                        } else {
                            muted
                        },
                    )));
                }
            }
            frame.render_widget(Paragraph::new(port_lines), chunks[1]);

            // The shuffle table is always visible, in both sections: the user must be able to read
            // the rules while choosing ports (`ADR-0247`). Order is priority, and there is no
            // fallback row: a flow no rule matches keeps the channel it dialled.
            let table_title = " Shuffle rules · first match wins";
            let mut rule_lines = vec![
                Line::from(Span::styled(format!(" {table_title}"), muted)),
                Line::from(Span::styled(
                    format!(
                        "   #  {:<4} {:<28} → {:<7} on",
                        "match", "domain pattern", "target"
                    ),
                    muted,
                )),
            ];
            let visible = usize::from(chunks[2].height.saturating_sub(3)).max(1);
            let offset = rules_index
                .saturating_sub(visible.saturating_sub(1))
                .min(rules.len().saturating_sub(visible));
            clamped_scroll = Some(u16::try_from(offset).unwrap_or(0));
            if rules.is_empty() {
                rule_lines.push(Line::from(Span::styled(
                    "   (no rules — every port keeps its own channel)",
                    muted,
                )));
            } else {
                for (position, rule) in rules.iter().enumerate().skip(offset).take(visible) {
                    let focused = *section == 2 && position == *rules_index;
                    // A target on an inbound port is a normal rule: it moves the **other**
                    // inbounds and keeps its own listener unchanged (`ADR-0247`). Only a port
                    // nothing listens on is marked.
                    let missing =
                        rule.enabled && !live.is_empty() && !live.contains(&rule.target_port);
                    let text = format!(
                        "   {:>2} {:<4} {:<28} → :{:<6} {}{}",
                        position + 1,
                        if rule.negate { "not" } else { "has" },
                        rule.value,
                        rule.target_port,
                        if rule.enabled { "x" } else { " " },
                        if missing { "  ! missing" } else { "" },
                    );
                    let style = if focused {
                        invert
                    } else if missing {
                        Style::default().fg(theme::RED)
                    } else if rule.enabled {
                        plain
                    } else {
                        muted
                    };
                    rule_lines.push(Line::from(Span::styled(
                        if focused {
                            fill_row(text, width)
                        } else {
                            text
                        },
                        style,
                    )));
                }
            }
            rule_lines.push(Line::from(Span::styled(
                "   no match → the port that was dialled keeps its own channel",
                muted,
            )));
            frame.render_widget(Paragraph::new(rule_lines), chunks[2]);
            frame.render_widget(
                Paragraph::new(footer).wrap(Wrap { trim: false }),
                chunks[3],
            );
        }
        ModalState::SplitRuleEdit {
            rule_id,
            value,
            negate,
            target_port,
            enabled,
            allowed,
            field,
            ..
        } => {
            let title = if rule_id.is_some() {
                " Shuffle rule · edit "
            } else {
                " Shuffle rule · new "
            };
            let field_style = |index: u8| {
                if *field == index {
                    Style::default()
                        .fg(theme::BLUE)
                        .add_modifier(Modifier::BOLD)
                } else {
                    Style::default().fg(theme::TEXT)
                }
            };
            let marker = |index: u8| if *field == index { ">" } else { " " };
            let target = if *target_port == 0 {
                "(no channel)".to_owned()
            } else {
                format!(":{}", target_port)
            };
            let mut lines = vec![
                Line::from(vec![
                    Span::styled(format!("{} Condition  ", marker(0)), field_style(0)),
                    Span::styled(
                        if *negate { "not" } else { "has" },
                        Style::default().fg(if *negate { theme::YELLOW } else { theme::GREEN }),
                    ),
                    Span::styled("  ←/→ · has / not", Style::default().fg(theme::MUTED)),
                ]),
            ];
            // `not` is the catch-all of the table: it matches every domain the earlier rules left
            // alone, so it belongs at the bottom (`ADR-0247`). Said only when it is chosen — the
            // `has` line stays one line wide.
            if *negate {
                lines.push(Line::from(Span::styled(
                    "    `not` matches every other domain — keep it last",
                    Style::default().fg(theme::MUTED),
                )));
            }
            lines.extend([
                Line::from(vec![
                    Span::styled(format!("{} Domain     ", marker(1)), field_style(1)),
                    Span::styled(value.clone(), Style::default().fg(theme::TEXT)),
                ]),
                Line::from(Span::styled(
                    "    yandex.ru · .yandex.ru · *.yandex.ru · ru · .ru · *.ru",
                    Style::default().fg(theme::MUTED),
                )),
                Line::from(vec![
                    Span::styled(format!("{} Target     ", marker(2)), field_style(2)),
                    Span::styled(target, Style::default().fg(theme::TEXT)),
                    Span::styled(
                        if allowed.is_empty() {
                            "  no channel in the plan — add one first"
                        } else {
                            "  ←/→ · any active channel"
                        },
                        Style::default().fg(if allowed.is_empty() {
                            theme::RED
                        } else {
                            theme::MUTED
                        }),
                    ),
                ]),
            ]);
            lines.push(Line::from(Span::styled(
                "    an inbound target moves the other inbounds; its own listener keeps its channel",
                Style::default().fg(theme::MUTED),
            )));
            lines.extend([
                Line::from(vec![
                    Span::styled(format!("{} Enabled    ", marker(3)), field_style(3)),
                    Span::styled(
                        if *enabled { "yes" } else { "no" },
                        Style::default().fg(if *enabled { theme::GREEN } else { theme::MUTED }),
                    ),
                    Span::styled("  Space", Style::default().fg(theme::MUTED)),
                ]),
                Line::from(""),
                Line::from(Span::styled(
                    " Tab field · ↑↓ field · Enter save · Esc back to settings",
                    Style::default().fg(theme::MUTED),
                )),
            ]);
            frame.render_widget(
                Paragraph::new(Text::from(lines)).block(block.title(title)),
                area,
            );
        }
        ModalState::Connections { error, scroll } => {
            // The machine's own LAN address, shown once at the top and substituted into every
            // LAN-shared row below — **with the interface it was found on**. The address alone is not
            // auditable: `192.168.3.2` on `en0` is the LAN, the same address on a bridge would be a
            // virtual machine's network, and on a machine running this product's TUN plane the
            // address a route lookup returns is the tunnel's (`neko_platform::net` documents why).
            // Printing the name is what lets a user check the answer against `ifconfig`.
            //
            // The value is **read from the state**, not computed here: enumerating the machine's
            // interfaces is a syscall, and a draw path that ran one per frame was the freeze the
            // maintainer reported. It is sampled when the window opens and on `r`
            // (`app::Action::Connections`, and the modal's own refresh), which is the same policy
            // `zapret_exits` already follows and for the same reason — the list changes when the user
            // acts, not between frames.
            let lan = state.lan_interface.clone();
            let lan_ip = lan.as_ref().map(|interface| interface.address);
            let lan_line = match &lan {
                Some(interface) => format!(
                    "This machine on the LAN: {} ({})  (another device points here)",
                    interface.address, interface.name
                ),
                None => "This machine's LAN address could not be determined; LAN-shared rows show a local endpoint".to_owned(),
            };
            let slots = connection_rows(state, lan_ip);
            // The zapret exits belong in this list because they *are* AUX channels: a strategy is a
            // way out of the machine, and a way out of the machine that only some traffic takes is
            // exactly what an AUX channel is. Each row names the **local** endpoint a client dials —
            // `127.0.0.1:<published port>` — because that is the string a user pastes into a client,
            // and it is the one address-shaped thing an exit legitimately has. It is not the *remote*
            // address a server row carries: an exit's traffic leaves through its own container, so
            // there is no remote endpoint to name and printing one would be the lie.
            // A TUN that captures the container's traffic turns an exit into a tunnel path: the host's
            // TUN terminates the connection, so the desync the container applied to it stops at the
            // tunnel and the traffic is carried by the connection instead of by the strategy
            // (`neko_runtime::singbox::bypass`). Where the mechanism that would keep the container out
            // of the capture is not in force, the rows say so — a running exit that is steering nothing
            // is exactly the claim `ADR-0037` and `ADR-0052` forbid this interface to make. The reason
            // is named rather than reduced to a boolean, because "this platform has no mechanism" and
            // "the mechanism is there and did not take effect" are different things to go and fix.
            let capture_reason = exit_capture_reason(crate::state::runtime_slot_ready(
                &state.runtime,
                neko_domain::RuntimeSlot::Tun,
            ));
            let exits = state
                .zapret_exits
                .as_ref()
                .map(|status| zapret_exit_rows(status, lan_ip, capture_reason.is_some()));
            // Three distinct states, kept distinct: not read yet, read and empty, and read with
            // rows. Collapsing the first into the second would have this window claim "no exits" on
            // a machine whose container daemon is simply stopped — which is the one reading a user
            // would act on by rebuilding something that was never broken.
            //
            // The **empty** state is now silent, and the maintainer's screenshot is the argument: on a
            // machine that does not use zapret at all, `(no exits)` is a claim about a subsystem nobody
            // asked about, wedged between two sections that do have content. "Nothing to show" needs no
            // announcement; "nothing was *read*" does, and that is a different branch.
            let exit_block = match (
                &exits,
                state
                    .zapret_exits
                    .as_ref()
                    .and_then(|status| status.guidance.as_deref()),
            ) {
                (Some(rows), _) if !rows.is_empty() => {
                    let capture = match capture_reason {
                        Some(reason) => format!(
                            "\nthe TUN captures these exits ({reason}): the desync stops at the tunnel, so what leaves is the connection's traffic"
                        ),
                        None => String::new(),
                    };
                    section(&format!("{rows}{capture}"))
                }
                (Some(_), Some(guidance)) => section(guidance),
                (Some(_), None) => String::new(),
                (None, _) => section("(exits not read — open this window again)"),
            };
            // What the probe has to say about itself, which is the part the rows cannot express.
            let router_block = match router_note(state) {
                note if note.is_empty() => String::new(),
                note => format!("\n{}", indent(note.trim_start_matches('\n'))),
            };
            let exit_block = format!("{exit_block}{router_block}");
            // The chain map (`§7.4`), when there is a chain. Built from the snapshot's own
            // `ChainSnapshot.members` rather than from the live flow list below it: the map describes
            // the **plan**, so a member whose sockets happen to be idle right now is still a member,
            // and one that is configured but not yet dialled must not vanish from its own map. Each
            // hop is named by its **endpoint** — `host:port` — rather than by its name, because a chain
            // is a path and two hops a subscription gave the same name would be indistinguishable.
            //
            // The lookup is `UiState::server_endpoint`, not `catalog.row`: the catalogue holds the
            // **current group's** rows, and a WARP node lives in a group of its own (`ADR-0112`), so a
            // chain whose Primary is a WARP node printed `unknown` while the user was looking at a
            // subscription group. `server_endpoint` falls back to what this session has already seen.
            //
            // No `Chain map:` heading of its own: the map's first line already is one (`Chain: active`,
            // `Chain: waiting for a primary`), and a heading above a heading is a third of the window's
            // vertical budget spent saying the same thing twice.
            let chain_block = crate::chain_view::ChainMap::of(&state.runtime, &|id| {
                state.server_endpoint(id)
            })
            .map_or(String::new(), |map| section(&map.lines().join("\n")));
            // The flows are read from the **state**, not from the modal. The read is issued off the
            // render thread and lands in `UiState::live_flows` (`app::apply_pending_flows`), so the
            // value has to outlive a window that can be closed and reopened while a read is still in
            // flight — and a field on the modal would either lose that answer or need a second copy.
            //
            // `None` is "we have not looked", said out loud rather than rendered as `(none)`: with a
            // slow clash controller the difference is a second, and a window that printed `(none)`
            // during it would be claiming there are no flows out of a read it had not got.
            let live = match &state.live_flows {
                None => "reading…".to_owned(),
                Some(flows) if flows.is_empty() => "(none)".to_owned(),
                Some(flows) => flows
                    .iter()
                    .take(80)
                    .map(|flow| {
                        let target = flow
                            .host
                            .as_deref()
                            .or(flow.destination.as_deref())
                            .unwrap_or("-");
                        let process = flow
                            .process
                            .as_deref()
                            .map_or(String::new(), |value| format!(" · {value}"));
                        // The **rule** is shown only when it says something. `final` is the default
                        // outbound — the rule every connection that matched nothing more specific
                        // takes — so printing it on almost every row spends the widest part of the line
                        // on the one value the reader already assumes, and it is what pushed these rows
                        // past the modal's width and into a wrap. A named rule is kept: that is the
                        // interesting case, and the one a user opens this window to see.
                        let rule = match flow.rule.as_deref() {
                            None | Some("final") => String::new(),
                            Some(value) => format!(" · rule={value}"),
                        };
                        format!(
                            "{:?} {:<4}{} -> {} · ↑{} ↓{}{}{}",
                            flow.slot,
                            flow.network.as_deref().unwrap_or("-"),
                            flow.source.as_deref().unwrap_or("-"),
                            target,
                            flow.upload,
                            flow.download,
                            process,
                            rule
                        )
                    })
                    .collect::<Vec<_>>()
                    .join("\n"),
            };
            let error_block = error
                .as_deref()
                .map_or(String::new(), |value| section(&format!("Controller: {value}")));
            // One paragraph, five sections, one level of indentation under each heading. The whole of
            // the treatment is a blank line and two spaces: enough for the eye to see where a section
            // starts and which rows belong to it, little enough to keep the flow list's columns where
            // they were. A table, a box per section or a nested list would all be more chrome than a
            // window that exists to answer "what is going through the machine right now" can carry.
            let body = format!(
                "{lan_line}\n\nRuntime slots / AUX channels:\n{}{exit_block}{chain_block}{error_block}\n\nLive sing-box flows (refresh 1s):\n{}",
                indent(if slots.is_empty() { "(none)" } else { &slots }),
                indent(&live),
            );
            // The hint is **pinned**, not part of the scrolling body: folding it in let it ride the
            // rows off the bottom edge, which is the regression `ModalState::GroupManager` already
            // fixed one modal over. `↑↓` is what makes a long flow list reachable at all — the
            // maintainer's report was that a list taller than the window could not be read.
            let hint = "\n n share · r refresh · ↑↓ scroll · Esc close";
            let inner = area.inner(Margin {
                horizontal: 1,
                vertical: 1,
            });
            if inner.width == 0 || inner.height == 0 {
                return;
            }
            let footer_height = wrapped_line_count(hint, inner.width)
                .min(inner.height.saturating_sub(1).max(1));
            let chunks = Layout::vertical([Constraint::Min(1), Constraint::Length(footer_height)])
                .split(inner);
            let view = chunks[0];
            // The offset is clamped **here** and written back after the match: the render is the only
            // place that knows the view height, and a stored offset left beyond the end would make the
            // first few `↑` presses look dead the moment the flow list shrank.
            let total = wrapped_line_count(&body, view.width);
            let offset = (*scroll).min(total.saturating_sub(view.height));
            clamped_scroll = Some(offset);
            frame.render_widget(block.title(" Active connections / live flows "), area);
            frame.render_widget(
                Paragraph::new(body)
                    .wrap(Wrap { trim: false })
                    .scroll((offset, 0)),
                view,
            );
            frame.render_widget(Paragraph::new(hint).wrap(Wrap { trim: false }), chunks[1]);
        }
        ModalState::Info { body } => frame.render_widget(Paragraph::new(body.as_str()).block(block.title(" Runtime / backend info ")).wrap(Wrap { trim: false }), area),
        // The `a` modal (`ADR-0104`): two catalogues, device above and endpoint below (`ADR-0217`).
        //
        // The top half is the *account*: a stored device, or the three settings that obtain one. The
        // bottom half is the *tunnel address*: measured endpoints of the selected device, ordered so
        // that a colo the configuration calls undesirable sits below every other one. The two halves
        // are separate because the laboratory measured them as separate: one account works through
        // any endpoint, and the endpoint chooses the colo.
        //
        // The selector is the main table's idiom — an inverted full-width row, not a `>` marker —
        // because a panel that is two lists should look like the lists the user already reads. Both
        // halves keep every row on screen for every device: a stored device shows its own transport
        // and `—` for via rather than hiding them, and the endpoint table keeps its header even when
        // it has no rows, so the panel never looks like it lost a control.
        #[cfg(feature = "warp")]
        ModalState::WarpAdd {
            transport,
            via,
            field,
            error,
            section,
            devices,
            device_index,
            devices_loaded,
            endpoints,
            endpoint_index,
            bottom_row,
            picking,
            busy,
            ..
        } => {
            let inner = area.inner(Margin {
                horizontal: 1,
                vertical: 1,
            });
            if inner.width == 0 || inner.height == 0 {
                return;
            }
            let selected = devices.get(*device_index);
            let is_new = selected.is_none();
            let creating = matches!(busy, crate::state::WarpBusy::CreatingDevice);
            let scanning = matches!(busy, crate::state::WarpBusy::Scanning { .. });
            let scan_budget = match busy {
                crate::state::WarpBusy::Scanning { budget, .. } => *budget,
                _ => 0,
            };
            let accepting = matches!(busy, crate::state::WarpBusy::Accepting);
            let cancelling = matches!(busy, crate::state::WarpBusy::Cancelling);
            // Four rows, a blank, and the terms line; the busy sentence takes one more.
            let top_height = if creating { 7 } else { 6 };
            let chunks = Layout::vertical([
                Constraint::Length(top_height),
                Constraint::Length(1),
                Constraint::Min(1),
                // Create, a separator, the hotkey hints, the navigation hint and an error.
                Constraint::Length(5),
            ])
            .split(inner);
            frame.render_widget(block.title(" WARP — device + endpoint "), area);

            let invert = Style::default()
                .bg(theme::SELECTION)
                .fg(theme::TEXT)
                .add_modifier(Modifier::BOLD);
            let muted = Style::default().fg(theme::MUTED);
            let plain = Style::default().fg(theme::TEXT);
            let top_style = if creating { muted } else { plain };
            let bottom_style = if scanning || accepting || cancelling {
                muted
            } else {
                plain
            };
            // `Create device` is the action that still has work to do; `Selected` is a statement
            // about a stored device, so it is green rather than the blue of a pending action.
            let action_style = |active: bool| {
                if active {
                    invert
                } else {
                    Style::default()
                        .fg(if is_new { theme::BLUE } else { theme::GREEN })
                        .add_modifier(Modifier::BOLD)
                }
            };

            let width = usize::from(inner.width);
            let mut top: Vec<Line> = Vec::new();
            let device_value = selected
                .map_or_else(|| "New".to_owned(), |device| device.name.clone());
            let device_row = format!("Device      [ < {device_value:<40} > ]");
            top.push(Line::from(Span::styled(
                fill_row(device_row, width),
                if *section == 0 && *field == 0 {
                    invert
                } else {
                    top_style
                },
            )));
            // The transport of a stored device is a fact about its credential, not a setting. The row
            // stays — a form that drops two rows when the selection moves reads as a different form.
            let transport_value = match selected.map_or(*transport, |device| device.kind) {
                WarpTunnelKind::WireGuard => "WireGuard (xray)",
                WarpTunnelKind::Masque => "MASQUE (xray)",
            };
            let transport_row = format!("Transport   [ < {transport_value:<40} > ]");
            top.push(Line::from(Span::styled(
                fill_row(transport_row, width),
                if *section == 0 && *field == 1 && is_new {
                    invert
                } else if is_new {
                    top_style
                } else {
                    muted
                },
            )));
            let via_value = if is_new {
                state
                    .warp_via_selected(*via)
                    .map_or_else(|| "— (direct)".to_owned(), |port| format!(":{port}"))
            } else {
                // An existing device was obtained earlier; this panel is not fetching it again.
                "—".to_owned()
            };
            let via_row = format!("Get Via     [ < {via_value:<40} > ]");
            top.push(Line::from(Span::styled(
                fill_row(via_row, width),
                if *section == 0 && *field == 2 && is_new {
                    invert
                } else if is_new {
                    top_style
                } else {
                    muted
                },
            )));
            top.push(Line::from(""));
            let action = if is_new {
                " Create device "
            } else {
                " Selected "
            };
            top.push(Line::from(Span::styled(
                fill_row(action.to_owned(), width),
                action_style(*section == 0 && *field == 3),
            )));
            top.push(Line::from(Span::styled(
                if is_new {
                    "  pressing Create accepts Cloudflare's terms of service"
                } else {
                    "  using Cloudflare's services means accepting its terms of service"
                },
                muted,
            )));
            if creating {
                top.push(Line::from(Span::styled(
                    "  obtaining a device from Cloudflare…   Esc cancels",
                    muted,
                )));
            }
            frame.render_widget(Paragraph::new(Text::from(top)), chunks[0]);

            frame.render_widget(
                Paragraph::new(Line::from(Span::styled(
                    "─".repeat(usize::from(chunks[1].width)),
                    muted,
                ))),
                chunks[1],
            );

            // The endpoint half. `Scan`, `Select node` and `Create` are rows of the same cursor as
            // the device form, drawn as full-width buttons (`ADR-0109`, `ADR-0217`): blue when
            // available, inverted when the cursor is on them, grey when the action cannot run. The
            // table header is drawn **before** any row exists (or any device is chosen), because an
            // empty table with no headings reads as a broken one.
            let bottom_selected = *section == 1;
            let accept_row = 2;
            let scan_style = if scanning || cancelling {
                muted
            } else if bottom_selected && *bottom_row == 0 {
                invert
            } else {
                Style::default()
                    .fg(theme::BLUE)
                    .add_modifier(Modifier::BOLD)
            };
            // Create needs **both** halves: a stored device and one of its measured endpoints. Grey
            // is the panel saying "this cannot run yet", not a hidden key; the row is still on the
            // navigation ring so `Enter` can explain what is missing.
            let accept_ready = selected.is_some() && endpoints.get(*endpoint_index).is_some();
            let accept_style = if scanning || accepting || cancelling {
                muted
            } else if !accept_ready {
                // Grey says the button cannot run yet, but the cursor still has to be visible on it:
                // the background marks focus while the text stays muted.
                if bottom_selected && *bottom_row == accept_row {
                    Style::default()
                        .bg(theme::SELECTION)
                        .fg(theme::MUTED)
                } else {
                    muted
                }
            } else if bottom_selected && *bottom_row == accept_row {
                invert
            } else {
                Style::default()
                    .fg(theme::BLUE)
                    .add_modifier(Modifier::BOLD)
            };
            // Scan, its hint, `Select node` and the table. `Create` lives in the footer, under this
            // half and above the hotkey hints.
            let bottom = Layout::vertical([
                Constraint::Length(1),
                Constraint::Length(1),
                Constraint::Length(1),
                Constraint::Min(1),
            ])
            .split(chunks[2]);
            // A batch can take seconds, so the row that started it says so: the dots cycle without
            // touching anything else on the panel, because a frozen button reads as a lost keypress.
            let scan_label = match busy {
                crate::state::WarpBusy::Scanning { started, .. } => {
                    format!(" [n] Scan {}", scan_dots(started.elapsed()))
                }
                crate::state::WarpBusy::Cancelling => " [n] Scan · cancelling…".to_owned(),
                _ => " [n] Scan ".to_owned(),
            };
            frame.render_widget(
                Paragraph::new(Line::from(Span::styled(
                    fill_row(scan_label, width),
                    scan_style,
                ))),
                bottom[0],
            );
            frame.render_widget(
                Paragraph::new(Line::from(Span::styled(
                    "  measure a small batch, then open the list with Select node",
                    muted,
                ))),
                bottom[1],
            );
            // `Select node` is the only way into the list. While the mode is on, the same row is
            // the hint that says how to leave it — the button *becomes* the mode's instructions.
            let select_style = if scanning || cancelling {
                muted
            } else if *picking {
                Style::default()
                    .fg(theme::YELLOW)
                    .add_modifier(Modifier::BOLD)
            } else if bottom_selected && *bottom_row == 1 {
                if endpoints.is_empty() { muted } else { invert }
            } else if endpoints.is_empty() {
                muted
            } else {
                Style::default()
                    .fg(theme::BLUE)
                    .add_modifier(Modifier::BOLD)
            };
            frame.render_widget(
                Paragraph::new(Line::from(Span::styled(
                    if *picking {
                        fill_row(
                            "  [Enter] chooses the highlighted node   [Esc] leaves the list"
                                .to_owned(),
                            width,
                        )
                    } else {
                        fill_row(" [s] Select node ".to_owned(), width)
                    },
                    select_style,
                ))),
                bottom[2],
            );

            let mut rows: Vec<Line> = Vec::new();
            let ep_width = width.saturating_sub(24).max(12);
            let header = format!(
                " {:>2} {}  {:<ep_width$} {:>4} {:>7}",
                "#", "S", "endpoint", "colo", "ping",
            );
            rows.push(Line::from(Span::styled(
                header,
                Style::default()
                    .fg(theme::MUTED)
                    .add_modifier(Modifier::BOLD),
            )));
            if !*devices_loaded {
                rows.push(Line::from(Span::styled("  reading devices…", muted)));
            } else if is_new {
                rows.push(Line::from(Span::styled(
                    "  create or select a device to measure endpoints",
                    muted,
                )));
            } else if endpoints.is_empty() {
                rows.push(Line::from(Span::styled(
                    "  no measured endpoints yet — choose Scan above",
                    muted,
                )));
            } else {
                let view_height = usize::from(bottom[3].height).saturating_sub(1).max(1);
                // The window follows whichever row the user is looking at: the star outside the
                // selection mode, the cursor inside it.
                let focus = if *picking { *bottom_row } else { *endpoint_index };
                let start = focus.saturating_sub(view_height.saturating_sub(1));
                for (index, endpoint) in endpoints.iter().enumerate().skip(start).take(view_height) {
                    // The row's backdrop follows the **cursor**, and only exists in the selection
                    // mode. The star follows the chosen endpoint and moves only on `Enter`, so a
                    // row the cursor passed over is not chosen.
                    let on_cursor = *picking && *bottom_row == index;
                    let star = if index == *endpoint_index { "*" } else { " " };
                    let colo = endpoint.colo.as_deref().unwrap_or("—");
                    let ping = endpoint
                        .latency_ms
                        .map_or_else(|| "—".to_owned(), |ms| format!("{ms}ms"));
                    let unwanted = endpoint
                        .colo
                        .as_deref()
                        .is_some_and(|code| state.colo_is_unwanted(code));
                    let base = if on_cursor { invert } else { bottom_style };
                    let colo_style = if on_cursor {
                        invert
                    } else if unwanted {
                        Style::default().fg(theme::RED)
                    } else {
                        bottom_style
                    };
                    let head = format!(
                        "{:>3} {}  {:<ep_width$} ",
                        index + 1,
                        star,
                        endpoint.label(),
                    );
                    let colo_text = format!("{colo:>4} ");
                    let used = head.chars().count() + colo_text.chars().count();
                    let tail = fill_row(ping, width.saturating_sub(used));
                    rows.push(Line::from(vec![
                        Span::styled(head, base),
                        Span::styled(colo_text, colo_style),
                        Span::styled(tail, base),
                    ]));
                }
            }
            frame.render_widget(Paragraph::new(Text::from(rows)), bottom[3]);


            let mut footer: Vec<Line> = Vec::new();
            // The pair the button would build is a note **on** the button, not a separate
            // `Selected:` row: the panel's last action is also its statement about what is chosen.
            // A missing half is a `?` in its place, so the note says *what* is missing rather than
            // disappearing when the form is incomplete.
            let account = selected
                .map(|device| device.name.clone())
                .unwrap_or_else(|| "?".to_owned());
            let node = endpoints
                .get(*endpoint_index)
                .map_or_else(|| "?".to_owned(), neko_domain::WarpEndpointSummary::label);
            let create_label = format!(" [y] Create WARP-node  [{account} + {node}] ");
            footer.push(Line::from(Span::styled(
                fill_row(create_label, width),
                accept_style,
            )));
            footer.push(Line::from(""));
            if creating {
                footer.push(Line::from(Span::styled(
                    "obtaining a device…   Esc cancels",
                    muted,
                )));
            } else if scanning {
                footer.push(Line::from(Span::styled(
                    format!("measuring up to {scan_budget} endpoints…   Esc cancels"),
                    muted,
                )));
            } else if cancelling {
                footer.push(Line::from(Span::styled(
                    "cancelling the scan…   Esc waits; nothing is closed over live tunnels",
                    muted,
                )));
            } else if accepting {
                footer.push(Line::from(Span::styled("creating the node…", muted)));
            } else {
                footer.push(Line::from("[r] erase list and rescan   [Esc] close"));
            }
            footer.push(Line::from(Span::styled(
                "↑/↓ one ring · ←/→ or [ ] walk devices · Enter activates the row",
                muted,
            )));
            if let Some(value) = error {
                footer.push(Line::from(Span::styled(
                    format!("Error: {value}"),
                    Style::default().fg(theme::RED),
                )));
            }
            frame.render_widget(Paragraph::new(Text::from(footer)).wrap(Wrap { trim: false }), chunks[3]);
        }
        #[cfg(feature = "warp")]
        ModalState::WarpNotice {
            title,
            message,
            // The panel is the place to fix this, so the notice says so and returns to it. What it
            // must not do is decide for the user: `previous` is the whole `WarpAdd`, cursor and
            // measured rows included (`ADR-0217`); it is not drawn here.
            previous: _,
        } => {
            frame.render_widget(
                Paragraph::new(format!(
                    "{message}\n\nEnter / Esc returns to the panel; nothing was written."
                ))
                .block(block.title(format!(" {title} ")))
                .wrap(Wrap { trim: false }),
                area,
            );
        }
        ModalState::ZapretAuxOnly { strategy } => {
            // The two things a refusal owes the user: why, and what to press instead. Naming the
            // strategy makes it clear the key landed on a row rather than nowhere.
            //
            // The hotkeys are named by *what they do* rather than as "the AUX hotkeys", because on a
            // strategy row they do not fill a 208x slot — they start a container exit and publish it
            // on a local port. A user who pressed Enter and is told to use a key they cannot find
            // because the wording assumed the server view is worse off than before the modal.
            frame.render_widget(
                Paragraph::new(format!(
                    "{strategy} is a zapret strategy, and a zapret exit is AUX-only: it can never be the Primary connection.\n\nThe Primary is what everything points at, so making one depend on a container would take the whole machine down with it — and `Enter` promoting an AUX member is one keystroke away (ADR-0042 decision 1).\n\nTo start or stop it, use the AUX keys on this row:\n\n  +          start it, on the next free local port\n  shift+<n>  start it, pinned to the n-th exit port\n  +          again stops it\n\nThe exit is published on a loopback port — `127.0.0.1:<port>` — and that is the address a SOCKS client is pointed at. `m` lists the running exits with their endpoints.\n\nEsc closes this message."
                ))
                .block(block.title(" A zapret strategy cannot be Primary "))
                .wrap(Wrap { trim: false }),
                area,
            );
        }
        ModalState::TunAuxConfirm { title, body, hint, .. }
        | ModalState::TunAuxNeedsAux { title, body, hint, .. }
        | ModalState::TunAuxZapret { title, body, hint, .. }
        | ModalState::SystemProxyAuxConfirm { title, body, hint, .. }
        | ModalState::SystemProxyAuxNeedsAux { title, body, hint, .. }
        // The mega-chain mode's two prompts (`ADR-0243`): one warning and one confirmation, both
        // with the verdict in the contour and the keys on a pinned line.
        | ModalState::MegaWarning { title, body, hint }
        | ModalState::MegaConfirm { title, body, hint, .. } => {
            // One arm for the three, because they are one **shape** — and the shape is the one every
            // other modal in this file has: the verdict is the **border title** (`AUX TUN:
            // Confirmation`, like `Restore the snapshot?` and `Active connections / live flows`), the
            // body opens with the line that says what is being attempted, and the keys are a footer
            // pinned to the bottom (`GroupManager`, `m`).
            //
            // The heading spent one revision as a line *inside* the box, which was wrong in the way
            // that matters for a family of modals: every other window puts its subject in the
            // contour, so a heading that sat in the body read as content and made this one look like
            // a different kind of screen. The keys stay pinned — that half of the change was right,
            // and it is what separates the action from the prose.
            let inner = area.inner(Margin {
                horizontal: 1,
                vertical: 1,
            });
            if inner.width == 0 || inner.height == 0 {
                return;
            }
            let footer = format!("\n{hint}");
            let footer_height = wrapped_line_count(&footer, inner.width)
                .min(inner.height.saturating_sub(1).max(1));
            let chunks =
                Layout::vertical([Constraint::Min(1), Constraint::Length(footer_height)]).split(inner);
            frame.render_widget(block.title(title.clone()), area);
            frame.render_widget(
                Paragraph::new(body.as_str()).wrap(Wrap { trim: false }),
                chunks[0],
            );
            frame.render_widget(Paragraph::new(footer).wrap(Wrap { trim: false }), chunks[1]);
        }
        ModalState::ZapretEngineUnavailable { message } => {
            // The one message this subsystem owes at the moment it cannot do anything: what is wrong
            // and which commands bring the ecosystem back. A table of strategies is not the place to
            // say "none of these can start", because every row looks startable.
            frame.render_widget(
                Paragraph::new(format!(
                    "{message}\n\nThe strategies are listed, but none can start until the container router is back.\n\nEnter / Esc closes this message; `z` turns the raw tier off."
                ))
                .block(block.title(" The container router is unavailable "))
                .wrap(Wrap { trim: false }),
                area,
            );
        }
        ModalState::ImportPreview { format, valid, invalid, duplicates, warnings, invalid_reasons, .. } => {
            let warning_text = if warnings.is_empty() { "none".into() } else { warnings.iter().take(8).map(|x| format!("• {x}")).collect::<Vec<_>>().join("\n") };
            // A count alone cannot be acted on. The importer's reason is the difference between
            // "this file is broken" and "this file is a server installation, export a client".
            let invalid_text = if invalid_reasons.is_empty() {
                if *invalid == 0 { "none".into() } else { "no reason was reported".into() }
            } else {
                let shown = invalid_reasons.iter().take(4).map(|x| format!("• {x}")).collect::<Vec<_>>().join("\n");
                if invalid_reasons.len() > 4 {
                    format!("{shown}\n• … and {} more rejected entries", invalid_reasons.len() - 4)
                } else {
                    shown
                }
            };
            let footer = if *valid == 0 {
                "Nothing to import · Esc close"
            } else {
                "Enter applies atomically · Esc cancels"
            };
            frame.render_widget(Paragraph::new(format!(
                "Detected: {format}\nValid: {valid} · Duplicates: {duplicates} · Invalid: {invalid}\n\nRejected entries:\n{invalid_text}\n\nMapping / repair warnings:\n{warning_text}\n\n{footer}"
            )).block(block.title(" Import preview ")).wrap(Wrap { trim: false }), area);
        }
        ModalState::ConfigImportConfirm { source, bytes, .. } => {
            frame.render_widget(
                Paragraph::new(format!(
                    "Source: {source}\nSize: {bytes} bytes\n\nThis is a FULL configuration restore. Groups, servers, subscriptions, profiles, split rules and app settings will replace the current configuration. Runtime must be stopped.\n\nThe backup contains proxy credentials. Its raw JSON is intentionally not shown in this dialog.\n\nEnter / Ctrl+S  restore configuration\nEsc             cancel"
                ))
                .block(block.title(" Restore full JSON configuration "))
                .wrap(Wrap { trim: false }),
                area,
            );
        }
        ModalState::TunAuthorization { message } => frame.render_widget(Paragraph::new(format!("{message}\n\nThe normal daemon stays unprivileged; only the privileged helper may elevate, and it is the same helper for the TUN sidecar and the system resolver.\nEsc closes this message.")).block(block.title(" Authorization required ")).wrap(Wrap { trim: false }), area),
        ModalState::BackendTransition { target, uninstall_service } => {
            let target_name = match target {
                neko_domain::BackendMode::Embedded => "Temporary (embedded)",
                neko_domain::BackendMode::Daemon => "Background (service)",
            };
            let title = if *uninstall_service {
                " Remove background service "
            } else {
                " Switch engine "
            };
            let action = if *uninstall_service {
                "The installed background service will be removed and the Temporary engine will be opened."
            } else {
                "The backend engine will be switched."
            };
            frame.render_widget(
                Paragraph::new(format!(
                    "{action}\n\nTarget: {target_name}\n\nThe current proxy/TUN connection will be disconnected. After the switch, connect to the desired server again.\n\nEnter / Ctrl+S  confirm\nEsc             cancel"
                ))
                .block(block.title(title))
                .wrap(Wrap { trim: false }),
                area,
            );
        }
        ModalState::ResetRuntimeConfirm { body } => frame.render_widget(
            Paragraph::new(body.as_str())
                .block(block.title(" Reset the whole runtime "))
                .wrap(Wrap { trim: false }),
            area,
        ),
        // The chain confirmation (handbook §7.5 M-1…M-3). The body was composed when the key was
        // pressed, from the snapshot the press was made against, and it is printed verbatim: this arm
        // decides nothing about chain, which is what `R8` asks of the interface. The title carries the
        // verb because the same key means enable in one state and disable in the other, and a modal
        // whose title did not say which would leave the user to infer it from the body's tense.
        ModalState::Chain(prompt) => frame.render_widget(
            Paragraph::new(format!(
                "{}\n\nEnter / Ctrl+S  {}\nEsc             cancel",
                prompt.body,
                if prompt.enable { "enable" } else { "disable" }
            ))
            .block(block.title(prompt.title))
            .wrap(Wrap { trim: false }),
            area,
        ),
        // The six intercepts (`§7.5` M-4…M-10). The last line is the one thing a value-level test
        // cannot see: which of the two shapes this modal is. A confirmation names the verb `Enter`
        // will perform; a refusal has no verb, because the daemon already refused and a button that
        // looked like a retry would promise something the interface cannot do.
        ModalState::ChainIntercept(intercept) => frame.render_widget(
            Paragraph::new(match intercept.confirm_label() {
                Some(verb) => format!(
                    "{}\n\nEnter / Ctrl+S  {verb}\nEsc             cancel",
                    intercept.body()
                ),
                None => format!("{}\n\nEnter / Esc  close", intercept.body()),
            })
            .block(block.title(intercept.title()))
            .wrap(Wrap { trim: false }),
            area,
        ),
        ModalState::DnsEnableConfirm => frame.render_widget(
            Paragraph::new(
                "This turns on the local AdGuard Home resolver and points the system resolver at it.\n\n\
                 Continue only if:\n\
                 • Docker is installed and the extra-modules subsystem has been initialised \
                 (`just net-ctr-setup` / `nekotui dns setup`).\n\
                 • You are working OUTSIDE any active tunnel, and want a little extra system protection.\n\n\
                 Warning: the program writes the system DNS setting. If NekoTUI terminates unexpectedly, \
                 that setting can remain in the network configuration, and you will have to remove it \
                 manually or restore your previous DNS servers.\n\n\
                 Enter / Ctrl+S  enable\n\
                 Esc             cancel",
            )
            .block(block.title(" Enable DNS resolver? "))
            .wrap(Wrap { trim: false }),
            area,
        ),
        // The snapshot layer's four modals (snapshot handbook §13.5). The bodies were composed by
        // `layer_view` when the key was pressed, so nothing here re-reads state — the text cannot
        // change under the cursor.
        ModalState::LayerNoSnapshot => frame.render_widget(
            Paragraph::new(crate::layer_view::no_snapshot_body())
                .block(block.title(crate::layer_view::NO_SNAPSHOT_TITLE))
                .wrap(Wrap { trim: false }),
            area,
        ),
        ModalState::LayerSaveConfirm { body } => frame.render_widget(
            Paragraph::new(body.as_str())
                .block(block.title(crate::layer_view::SAVE_CONFIRM_TITLE))
                .wrap(Wrap { trim: false }),
            area,
        ),
        ModalState::LayerRestoreConfirm { body, .. } => frame.render_widget(
            Paragraph::new(body.as_str())
                .block(block.title(crate::layer_view::RESTORE_CONFIRM_TITLE))
                .wrap(Wrap { trim: false }),
            area,
        ),
        ModalState::LayerRefused { body } => frame.render_widget(
            Paragraph::new(body.as_str())
                .block(block.title(crate::layer_view::REFUSED_TITLE))
                .wrap(Wrap { trim: false }),
            area,
        ),
        ModalState::QuitRuntime => frame.render_widget(Paragraph::new("Embedded mode owns every running plane: the sing-box processes and, when it is live, the zapret raw tier.\n\nEnter / Ctrl+S  stop runtime and quit safely\nEsc             cancel\n\nLeaving runtime behind is intentionally unavailable without a successful daemon handoff.").block(block.title(" Runtime is active ")).wrap(Wrap { trim: false }), area),
        ModalState::Error { message } => frame.render_widget(Paragraph::new(message.as_str()).block(block.title(" Error ")).wrap(Wrap { trim: false }), area),
        // The Share modal draws itself (`HB` §9.6). The block is handed over rather than re-built so
        // that the modal's border, colours and title style are the same object every other modal gets.
        ModalState::Share(share) => share::render(frame, area, block, state, share, share_pending),
    }
    // The one piece of state a draw is allowed to write back. `clamped_scroll` is `Some` only from the
    // three scrolling arms (`m`, the help screen and the group manager), and the borrow of
    // `state.modal` the match held has ended by here. One pattern for all of them because the
    // variants carry the offset under the same name: a second copy of `*scroll = offset` would be the
    // same statement written twice.
    if let (
        Some(offset),
        Some(
            ModalState::Connections { scroll, .. }
            | ModalState::Help { scroll }
            | ModalState::GroupManager { scroll, .. }
            | ModalState::ProfileEdit { scroll, .. },
        ),
    ) = (clamped_scroll, state.modal.as_mut())
    {
        *scroll = offset;
    }
}

/// Indent every line of a block by two spaces, for the rows under a section heading.
///
/// The `m` window is one paragraph of five sections, and without a level for the rows the headings and
/// their content read as a single wall — the maintainer's complaint about it. Two spaces is the whole of
/// the treatment: enough for the eye to see the hierarchy, little enough that the flow list's columns do
/// not move. Blank lines are left blank rather than turned into two spaces, so the separator between
/// sections stays a separator.
fn indent(block: &str) -> String {
    block
        .lines()
        .map(|line| {
            if line.is_empty() {
                String::new()
            } else {
                format!("  {line}")
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// A block of rows under its heading: indented, and separated from the section above by a blank line.
///
/// Used for the sections that may be **absent** — the exits and the chain map — so that the separator
/// travels with the content. A caller that emitted the blank line itself would leave a gap in the
/// middle of the window whenever the section below it had nothing to say.
fn section(block: &str) -> String {
    format!("\n\n{}", indent(block))
}

/// Upper bound on the terminal rows `text` needs at `width`, counting explicit newlines.
///
/// The word wrapping [`Wrap`] performs never needs more rows than a hard character wrap, so
/// `ceil(display_width / width)` per logical line is a safe (occasionally one row generous)
/// estimate. We can't call `Paragraph::line_count` here because it is gated behind ratatui's
/// `unstable-rendered-line-info` feature, which this crate does not enable.
fn wrapped_line_count(text: &str, width: u16) -> u16 {
    let width = usize::from(width).max(1);
    text.split('\n')
        .map(|line| {
            let display = unicode_width::UnicodeWidthStr::width(line);
            u16::try_from(display.div_ceil(width))
                .unwrap_or(u16::MAX)
                .max(1)
        })
        .fold(0, u16::saturating_add)
        .max(1)
}

/// The `Runtime slots / AUX channels:` rows: the local endpoint a client dials, then the server the
/// way the traffic graph's header names it.
///
/// `PRIMARY 01a0ad59-… • 127.0.0.1:2080` was what this block used to print, and the UUID is exactly
/// the string a user cannot act on: stable, unique, and naming nothing they recognise from anywhere
/// else in the interface. The designation is the header's — `endpoint [country, city] (group)` — so
/// the modal and the graph agree about which server is which without the reader having to work it out
/// (`crate::traffic::connection_designation`, one composer for both).
///
/// The zapret exits keep their own shape (`zapret_exit_rows`): their "name" is the strategy that runs
/// in them, because a strategy is what an exit *is*.
fn connection_rows(state: &UiState, lan_ip: Option<Ipv4Addr>) -> String {
    // The channel the TUN exits through, if any (`ADR-0169`). Resolved once, because the answer is
    // one row: an AUX TUN names its own channel, and a Primary TUN names the Primary. The maintainer's
    // ask was to be able to see *which server* the capture leaves through, and this window is where
    // the endpoints are — a second line elsewhere would make the user match two lists by eye.
    let carrier = state.tun_carrier().map(|connection| connection.server_id);
    state
        .runtime
        .applied
        .connections
        .iter()
        .filter(|connection| state.effective_connection(connection.server_id).is_some())
        .map(|connection| {
            // The third level gets its own label (`ADR-0243`): a user looking for the port a
            // third-level exit answers on must be able to tell it from an AUX channel at a glance,
            // and the two differ by exactly that — one enters *through* the other.
            let parent_port = state.mega_parent_port(connection.server_id);
            let role = if connection.primary {
                "PRIMARY"
            } else if parent_port.is_some() {
                "MEGA"
            } else {
                "AUX"
            };
            let endpoint = dialable(&connection.socks_addr, lan_ip);
            let designation = slot_designation(state, connection.server_id)
                .map_or_else(String::new, |label| format!(" → {label}"));
            let shared = if connection.share_lan { " · LAN" } else { "" };
            // Where a third-level chain enters: the AUX channel it hops through. The public port is
            // what the user recognises from the chain map, and it is the identity the plan uses
            // (`ADR-0237`).
            let via = parent_port.map_or_else(String::new, |port| format!(" · via {port}"));
            // `TUN` marks the **channel**, not the port the kernel dials: for a Primary TUN that is
            // the bridge, which is an internal number the user never types. What the row has to
            // answer is "which of these exits is the machine's traffic leaving through".
            let tun = if carrier == Some(connection.server_id) {
                " · TUN"
            } else {
                ""
            };
            format!("{role} {endpoint}{via}{designation}{shared}{tun}")
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// The graph header's designation for a server, or `None` when nothing on hand knows the server.
///
/// The catalog answers first, because it is the same list the table is built from and it carries the
/// geo the header prints. Then the **session's memory** of labels
/// ([`UiState::seen_labels`]) — which is what names a server whose group is not the one on screen,
/// including one a restored snapshot put into the plan before its group had ever been opened. The
/// primary's live snapshot is the last fallback — `traffic_connection` is the metadata the graph
/// header renders from, so a primary whose group is not the one on screen is still named the way the
/// header names it instead of falling back to an id.
///
/// `None` is a real answer and is printed as "no designation": a server nothing on hand knows is a
/// server this window has no name for, and inventing one from its address would be the same lie the
/// UUID was.
fn slot_designation(state: &UiState, server_id: neko_domain::ServerId) -> Option<String> {
    if let Some(summary) = state
        .catalog
        .summaries
        .iter()
        .find(|summary| summary.id == server_id)
    {
        let group = state
            .groups
            .iter()
            .find(|group| group.id == summary.group_id)
            .map(|group| group.name.trim())
            .filter(|name| !name.is_empty());
        return Some(traffic::connection_designation(
            traffic::ConnectionLabel {
                // The header prefers the address and falls back to the name, and this is the same
                // choice: an address is what a user checks against the exit they are pointed at.
                endpoint: if summary.address.trim().is_empty() {
                    summary.name.trim()
                } else {
                    summary.address.trim()
                },
                country: summary.geo_country_code.as_deref(),
                city: summary.geo_city.as_deref(),
                group,
            },
            None,
        ));
    }
    // The session's memory of what it has resolved: a server from a group the user is not looking at
    // — the state after a snapshot restore, and the maintainer's report. A host and a port are not a
    // label, which is why `seen_endpoints` cannot answer this and `seen_labels` exists beside it.
    let remembered = state.seen_labels.get(&server_id).map(|meta| {
        traffic::connection_designation(
            traffic::ConnectionLabel {
                endpoint: &meta.endpoint,
                country: meta.country.as_deref(),
                city: meta.city.as_deref(),
                group: Some(meta.group_label.as_str()),
            },
            None,
        )
    });
    remembered.or_else(|| {
        state
            .traffic_connection
            .as_ref()
            .filter(|meta| meta.server_id == server_id)
            .map(|meta| {
                traffic::connection_designation(
                    traffic::ConnectionLabel {
                        endpoint: &meta.endpoint,
                        country: meta.country.as_deref(),
                        city: meta.city.as_deref(),
                        group: Some(meta.group_label.as_str()),
                    },
                    None,
                )
            })
    })
}

/// The zapret exits, one row each, as the `m` window's AUX list shows them.
///
/// `AUX <local endpoint> → <strategy>`, where the endpoint is `127.0.0.1:<published port>` — the whole
/// string a user pastes into a universal SOCKS client, which is the one thing this row has to answer.
///
/// # The address that is shown, and the address that is not
///
/// An exit has no **outbound** address: its traffic leaves through its own container, so the
/// address-shaped column a *server* row carries — the remote host:port — would be a lie here. What it
/// does have is a **local listener**, and that is what this row prints. The two were once conflated
/// and the row showed only the bare port, on the reasoning that any address here would be invented;
/// the user's answer was that a bare `2081` is not something a client can be pointed at, and they are
/// right — `127.0.0.1` is not invented, it is the address the port is actually published on.
///
/// Two shapes are handled rather than assumed away. A container can carry no port label, in which
/// case there is no local endpoint to name and the row says so instead of printing the container's own
/// 1080, which is inside its netns and unreachable from the host. And a container can be stopped, in
/// which case the runtime's own status word is appended — a row that looked identical whether or not
/// the exit was running would make the list useless at exactly the moment it matters.
///
/// A third shape is *labelled* rather than hidden: an exit a measurement started is a real container
/// and belongs in a list of what is running, but it is not a channel the user established, and a row
/// that did not say so would read as one. The word is the user's, not the field's — "probe" is what
/// this code calls it internally.
///
/// # The fourth label, and the only one that is about the datapath
///
/// `captured` says that a TUN is holding this exit's egress, which makes the row a **tunnel** row: the
/// connection terminates at the tunnel and a new one leaves from the host, so the desync the container
/// applied stops there. The strategy is running and steering nothing, which is a claim this interface
/// must not make by omission (`ADR-0037`, `ADR-0052`). It is passed in rather than derived here
/// because the answer is a property of the platform and the TUN plane, not of the exit.
/// Why a running exit's traffic is entering the TUN, or `None` when it is not.
///
/// The question is asked in two halves and both are needed. The **TUN plane** must be up: with no
/// tunnel there is nothing to capture an exit, and an exit is direct for the trivial reason that
/// nothing is in its way. And the **mechanism** must be in force: `neko_control::is_in_force` is the
/// datapath's own answer, and it is `false` on a platform that has no mechanism and on a machine whose
/// mechanism exists but did not take effect this run.
///
/// # Why the reason is a string and not a `bool`
///
/// The two ways to be captured call for different actions, and a boolean throws that away. A platform
/// with no mechanism is a fact about the machine — nothing the user can press will change it, and the
/// honest thing is to say so and let them decide what the exit is for. A mechanism that is present and
/// not in force is a fact about **this run** — the rule is installed by the TUN slot, so the answer is
/// "start the TUN again and watch it", which is a thing the user can act on. Printing one sentence for
/// both would tell half the users to go and look for something that is not there.
fn exit_capture_reason(tun_ready: bool) -> Option<&'static str> {
    if !tun_ready || neko_control::is_in_force() {
        return None;
    }
    Some(match neko_control::mechanism() {
        neko_control::BypassMechanism::Unsupported => {
            "this platform has no way to keep the container's traffic out of the TUN"
        }
        neko_control::BypassMechanism::PacketFilterRoute => {
            "the packet-filter rule is not installed for this run"
        }
        neko_control::BypassMechanism::TunInterfaceRules => {
            "the TUN was started without the container's interfaces excluded"
        }
    })
}

fn zapret_exit_rows(
    status: &neko_control::ZapretExitStatus,
    lan_ip: Option<Ipv4Addr>,
    captured: bool,
) -> String {
    status
        .exits
        .iter()
        .map(|row| {
            let endpoint = row.dial_endpoint(lan_ip).unwrap_or_else(|| "—".to_owned());
            let strategy = row.strategy.clone().unwrap_or_else(|| row.name.clone());
            let note = if row.running {
                String::new()
            } else {
                format!(" · {}", row.state)
            };
            let role = if row.probe { " · test probe" } else { "" };
            let tunnel = if captured { " · through TUN" } else { "" };
            format!("AUX {endpoint} → {strategy}{note}{role}{tunnel}")
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// The note the `m` window owes about the router's **own** health, or an empty string.
///
/// # Why the rows are not enough
///
/// The exit list this window shows is the last **corroborated** answer — `UiState::record_router_probe`
/// keeps it through a failure rather than blanking it, which is what stops the recipes appearing for a
/// couple of seconds on a machine whose router never moved. That fix creates this obligation: rows
/// carried over from a read that has since stopped working are no longer a live report, and a window
/// that showed them without saying so would be the same lie it was fixed for, just a quieter one.
///
/// # Two wordings, because there are two states
///
/// A **doubt** is not news and must not read as an alarm: one failed probe is one failed probe, the
/// rows above it are almost certainly still true, and the header's control deliberately has not moved.
/// Saying so is what makes the count auditable rather than magic. The **verdict** is the state the
/// header turns red for, and it says the rows are a last report in as many words.
///
/// The counts are printed rather than the threshold alone, because "3 of 3" is the whole of what the
/// user needs to judge whether to go and look — and it is the number `record_router_probe` uses.
fn router_note(state: &crate::state::UiState) -> String {
    if state.zapret_router_unavailable() {
        format!(
            "\nthe container router has not answered {} times in a row — the rows above are the last ones it reported",
            state.zapret_router_strikes
        )
    } else if state.zapret_router_strikes > 0 {
        format!(
            "\nthe container router did not answer ({} of {} before it counts as gone) — the rows above are the last ones it reported",
            state.zapret_router_strikes,
            crate::state::ROUTER_UNAVAILABLE_STRIKES
        )
    } else {
        String::new()
    }
}

/// The address to print for a connection, substituting the machine's LAN address for the wildcard.
///
/// A LAN-shared runtime listener is bound on `0.0.0.0`, and `0.0.0.0:<port>` is a bind address, not
/// something a user can dial from another machine. When the LAN address is known it takes the
/// wildcard's place; when it is not, the wildcard is printed as-is rather than fabricated, because a
/// wrong address is worse than an obviously-unresolved one.
fn dialable(addr: &std::net::SocketAddr, lan_ip: Option<Ipv4Addr>) -> String {
    if addr.ip().is_unspecified()
        && let Some(ip) = lan_ip
    {
        return format!("{ip}:{}", addr.port());
    }
    addr.to_string()
}

#[cfg(test)]
mod tests {
    use super::{
        connection_rows, group_list_offset, group_manager_rows, router_note, wrapped_line_count,
        zapret_exit_rows,
    };
    use crate::state::{ROUTER_UNAVAILABLE_STRIKES, RouterProbe, test_state, test_zapret_catalog};
    use crate::theme;
    use std::net::Ipv4Addr;

    /// `ADR-0169`: the window says **which** channel the TUN leaves through.
    ///
    /// The maintainer's ask was to be able to see the node *and* its local SOCKS port — and to have
    /// that work for the Primary too, which is why the mark is on the row rather than a separate
    /// line that only appears for an AUX target. Both states are asserted here because the failure
    /// that matters is the marker staying put when the target moves.
    #[test]
    fn the_row_carrying_the_tun_says_so() {
        use neko_domain::{DesiredRuntime, ObservedSlot, ProfileId, RuntimeSlot, RuntimeStatus};
        let mut state = with_slots();
        state.runtime.applied.slots.tun = RuntimeStatus::Running;
        state.runtime.observed.slots.push(ObservedSlot {
            slot: RuntimeSlot::Tun,
            pid: Some(42),
            ready: true,
        });
        let aux_id = state.runtime.applied.connections[1].server_id;

        // A Primary TUN: the mark is on the PRIMARY row, and only there.
        let rows = connection_rows(&state, None);
        let primary = rows
            .lines()
            .find(|line| line.starts_with("PRIMARY"))
            .expect("a primary row");
        let aux = rows
            .lines()
            .find(|line| line.starts_with("AUX"))
            .expect("an aux row");
        assert!(primary.ends_with("· TUN"), "{rows}");
        assert!(!aux.contains("· TUN"), "{rows}");

        // An AUX TUN: the mark moves to the channel it dials, and the Primary's row loses it.
        state.runtime.desired = Some(DesiredRuntime {
            generation: 1,
            profile_id: ProfileId::new(),
            socks_enabled: true,
            tun_enabled: true,
            tun_aux_port: Some(2081),
            connections: vec![neko_domain::RuntimeConnection {
                group_id: state.catalog.summaries[1].group_id,
                server_id: aux_id,
                profile_id: ProfileId::new(),
                socks_port: Some(2081),
                primary: false,
                share_lan: true,
                parent_port: None,
            }],
            chain: None,
        });
        let rows = connection_rows(&state, None);
        let primary = rows
            .lines()
            .find(|line| line.starts_with("PRIMARY"))
            .expect("a primary row");
        let aux = rows
            .lines()
            .find(|line| line.starts_with("AUX"))
            .expect("an aux row");
        assert!(!primary.contains("· TUN"), "{rows}");
        assert!(aux.ends_with("· TUN"), "{rows}");
        assert_eq!(
            state.tun_carrier().map(|connection| connection.server_id),
            Some(aux_id),
            "and the carrier is the AUX, not the Primary"
        );
    }

    /// A TUN that is down marks nothing, whatever the plan says — the mark is about the datapath.
    #[test]
    fn a_tun_that_is_not_running_marks_no_row() {
        let state = with_slots();
        assert!(!connection_rows(&state, None).contains("· TUN"));
    }

    /// A catalog row. The `name` is deliberately not the address: the row proves the window prints
    /// the **address** the header prints, so a test that made them equal would pass either way.
    fn summary(
        id: neko_domain::ServerId,
        group: neko_domain::GroupId,
        address: &str,
        country: &str,
        city: Option<&str>,
    ) -> neko_domain::ServerSummary {
        use std::sync::Arc;
        neko_domain::ServerSummary {
            id,
            group_id: group,
            protocol: neko_domain::ProtocolKind::Socks,
            required_backend: neko_domain::RequiredBackend::SingBox,
            address: Arc::from(address),
            port: 443,
            name: Arc::from("a-name-that-is-not-the-address"),
            geo_country_code: Some(Arc::from(country)),
            geo_city: city.map(Arc::from),
            test_status: neko_domain::TestStatus::Unknown,
            latency_ms: None,
            speed_down_mbps: None,
            speed_up_mbps: None,
            traffic_up_total: 0,
            traffic_down_total: 0,
            sort_order: 0,
            search_key: Arc::from("key"),
            update_rev: 1,
            measured_via_chain: false,
            unencrypted: false,
            test_degree: None,
            colo: None,
        }
    }

    /// A third-level exit is a row of its own (`ADR-0243`): `MEGA`, its own local port — the one a
    /// client dials — and the AUX channel it enters through. All three are asserted together, because
    /// the row is what tells the user which of two indistinguishable listeners is the far end.
    #[test]
    fn a_third_level_row_names_its_own_port_and_the_channel_it_enters_through() {
        use neko_domain::{
            AppliedConnection, DesiredRuntime, ObservedSlot, ProfileId, RuntimeConnection,
            RuntimeSlot, RuntimeStatus, ServerId,
        };
        let mut state = with_slots();
        let parent = state.runtime.applied.connections[1].server_id;
        let exit = ServerId::new();
        state.runtime.applied.slots.mega = RuntimeStatus::Running;
        state.runtime.observed.slots.push(ObservedSlot {
            slot: RuntimeSlot::Mega,
            pid: Some(43),
            ready: true,
        });
        state.runtime.applied.connections.push(AppliedConnection {
            server_id: exit,
            socks_addr: "127.0.0.1:3081".parse().expect("a literal address"),
            primary: false,
            share_lan: false,
        });
        state.runtime.desired = Some(DesiredRuntime {
            generation: 2,
            profile_id: ProfileId::new(),
            socks_enabled: true,
            tun_enabled: false,
            tun_aux_port: None,
            connections: vec![RuntimeConnection {
                group_id: neko_domain::GroupId::new(),
                server_id: exit,
                profile_id: ProfileId::new(),
                socks_port: Some(3081),
                primary: false,
                share_lan: false,
                parent_port: Some(2081),
            }],
            chain: None,
        });
        // The row is drawn from the **per-chain** fact, not the aggregate (`ADR-0243`): a child is
        // connected when its own chain started, which is what `ChainSnapshot.mega` names.
        state.runtime.chain = neko_domain::ChainSnapshot {
            intent: true,
            applied: true,
            primary: Some(state.runtime.applied.connections[0].server_id),
            members: vec![neko_domain::ChainMember {
                server: parent,
                port: 2081,
            }],
            mega: vec![neko_domain::ChainMegaMember {
                parent,
                parent_port: 2081,
                server: exit,
                port: 3081,
            }],
        };

        let rows = connection_rows(&state, None);
        let mega = rows
            .lines()
            .find(|line| line.starts_with("MEGA"))
            .expect("a MEGA row");
        assert!(mega.contains("127.0.0.1:3081"), "{rows}");
        assert!(mega.contains("· via 2081"), "{rows}");
    }

    /// A state with one primary and one LAN-shared AUX channel, both ready, and the catalog that
    /// names them.
    ///
    /// Ready is both halves — the slot applied `Running` *and* observed ready (`runtime_slot_ready`)
    /// — because the modal filters on `effective_connection`, so a test that set only one half would
    /// render no rows at all and assert nothing.
    ///
    /// Order is part of the fixture: `connections[0]` is the primary and `summaries[0]` is its row, so
    /// a test that needs the ids reads them back rather than the helper returning a four-tuple.
    ///
    /// `pub(super)` so the Share modal's own render tests can build on the same fixture rather than
    /// restating it: a second two-connection plan would be a second answer to "what does a ready slot
    /// look like", and the two would drift the first time either changed.
    pub(super) fn with_slots() -> crate::state::UiState {
        use neko_domain::{AppliedConnection, ObservedSlot, RuntimeSlot, RuntimeStatus};
        let group = neko_domain::GroupId::new();
        let primary = neko_domain::ServerId::new();
        let aux = neko_domain::ServerId::new();
        let mut state = test_state();
        state.groups = vec![neko_domain::GroupSummary {
            id: group,
            name: "All Config Premium".to_owned(),
            kind: neko_domain::GroupKind::Manual,
            revision: 0,
            server_count: 2,
            zapret_strategy_count: 0,
            traffic_up_total: 0,
            traffic_down_total: 0,
            last_update_at_ms: None,
            last_error: None,
            warp_label: false,
            last_test_at_ms: None,
            last_test_kind: None,
            subscription_valid: None,
            last_opened_at_ms: None,
        }];
        state.catalog.summaries = vec![
            summary(primary, group, "edge.example.com", "PL", Some("Warsaw")),
            summary(aux, group, "edge2.example.com", "NL", None),
        ];
        state.runtime.applied.slots.primary = RuntimeStatus::Running;
        state.runtime.applied.slots.aux = RuntimeStatus::Running;
        state.runtime.applied.connections = vec![
            AppliedConnection {
                server_id: primary,
                socks_addr: "127.0.0.1:2080".parse().expect("a literal address"),
                primary: true,
                share_lan: false,
            },
            AppliedConnection {
                server_id: aux,
                // The wildcard, because that is what the runtime applies for a LAN-shared listener
                // (`coordinator.rs` builds `AppliedConnection::socks_addr` from `share_lan`), and
                // because it is the value `dialable` exists to substitute. A fixture that put
                // `127.0.0.1` here would assert the substitution away.
                socks_addr: "0.0.0.0:2081".parse().expect("a literal address"),
                primary: false,
                share_lan: true,
            },
        ];
        for slot in [RuntimeSlot::Primary, RuntimeSlot::Aux] {
            state.runtime.observed.slots.push(ObservedSlot {
                slot,
                pid: Some(42),
                ready: true,
            });
        }
        state
    }

    /// A slot is named the way the graph header names it, and never by its UUID.
    ///
    /// The report was `PRIMARY 01a0ad59-… • 127.0.0.1:2080`: a row whose second half is a stable,
    /// unique string that names nothing a user recognises, in a window whose top half already names
    /// connections a different way. The contract is now that both halves of the window spell a server
    /// the same way — the header's `endpoint [geo] (group)` — and the UUID appears nowhere.
    #[test]
    fn a_runtime_slot_is_named_the_way_the_graph_header_names_it() {
        let state = with_slots();
        let rows = connection_rows(&state, Some(Ipv4Addr::new(192, 168, 3, 2)));
        assert_eq!(
            rows,
            "PRIMARY 127.0.0.1:2080 → edge.example.com [PL, Warsaw] (All Config Premium)\n\
             AUX 192.168.3.2:2081 → edge2.example.com [NL] (All Config Premium) · LAN"
        );
        for connection in &state.runtime.applied.connections {
            assert!(
                !rows.contains(&connection.server_id.to_string()),
                "the UUID is what this row stopped printing: {rows}"
            );
        }
    }

    /// A server nothing on hand can name is left unnamed rather than given a made-up name.
    ///
    /// The LAN-shared row still shows the wildcard it is bound on, because no address was discovered
    /// to substitute into it: `dialable`'s contract is that an unresolved wildcard is printed as-is
    /// rather than fabricated, and `0.0.0.0:2081` is at least an honest reading of "this listener has
    /// no dialable address of its own".
    #[test]
    fn a_slot_without_a_catalog_row_prints_only_its_endpoint() {
        let mut state = with_slots();
        state.catalog.summaries.clear();
        state.clear_traffic_connection();
        assert_eq!(
            connection_rows(&state, None),
            "PRIMARY 127.0.0.1:2080\nAUX 0.0.0.0:2081 · LAN"
        );
    }

    /// The primary is named from the header's own snapshot when the catalog has moved on.
    ///
    /// `traffic_connection` is what the graph header renders from, and it survives a group switch
    /// because it is keyed by server id. Without the fallback the modal would stop naming the primary
    /// the moment the user browsed to another group — and would disagree with the header above it.
    #[test]
    fn the_primary_is_named_from_the_headers_snapshot_when_the_catalog_moved_on() {
        let mut state = with_slots();
        let primary = state.runtime.applied.connections[0].server_id;
        let group = state.catalog.summaries[0].group_id;
        state.catalog.summaries.clear();
        state.set_traffic_connection_summary(&summary(
            primary,
            group,
            "edge.example.com",
            "PL",
            Some("Warsaw"),
        ));
        let rows = connection_rows(&state, None);
        assert!(
            rows.starts_with(
                "PRIMARY 127.0.0.1:2080 → edge.example.com [PL, Warsaw] (All Config Premium)"
            ),
            "{rows}"
        );
        assert!(rows.ends_with("AUX 0.0.0.0:2081 · LAN"), "{rows}");
    }

    /// A restored snapshot's AUX is named once the session has resolved it — the maintainer's report.
    ///
    /// `f` restores a plan of **ids**, and the groups those ids belong to may never have been opened
    /// in this session: the catalogue holds the group on screen, the session's memory was never
    /// filled, and the window printed `AUX 127.0.0.1:2081` with nothing after it while the connection
    /// was carrying traffic correctly (the same hole read `unknown` in the chain map above it).
    ///
    /// The fixture is that state exactly, including the asymmetry that made the report confusing: the
    /// Primary resolves because `traffic_connection` names it, the AUX does not because nothing does.
    /// The second half is what `app::resolve_runtime_servers` does with the row it read back — one
    /// call, and both memories are filled.
    #[test]
    fn a_restored_aux_is_named_once_the_session_has_resolved_it() {
        let mut state = with_slots();
        let primary = state.runtime.applied.connections[0].server_id;
        let aux = state.runtime.applied.connections[1].server_id;
        let group = state.catalog.summaries[0].group_id;
        let aux_row = summary(aux, group, "edge2.example.com", "NL", None);

        // The state after a restore: the catalogue holds another group's rows, the memories are
        // empty, and the header's snapshot carries the Primary alone.
        state.catalog.summaries.clear();
        state.seen_endpoints.clear();
        state.seen_labels.clear();
        state.set_traffic_connection_summary(&summary(
            primary,
            group,
            "edge.example.com",
            "PL",
            Some("Warsaw"),
        ));

        let before = connection_rows(&state, None);
        assert!(
            before.contains(
                "PRIMARY 127.0.0.1:2080 → edge.example.com [PL, Warsaw] (All Config Premium)"
            ),
            "the Primary is the row that did resolve: {before}"
        );
        assert!(
            before.contains("AUX 0.0.0.0:2081 · LAN"),
            "and the AUX is the hole the report names: {before}"
        );

        state.remember_endpoint(&aux_row);
        let after = connection_rows(&state, None);
        assert!(
            after.contains("AUX 0.0.0.0:2081 → edge2.example.com [NL] (All Config Premium) · LAN"),
            "{after}"
        );
    }

    /// The exit rows say the local endpoint and the strategy, and nothing else.
    ///
    /// The contract the user named, pinned twice over: the row must carry the **dialable** string —
    /// `127.0.0.1:2081`, not a bare port, because a bare port is not something a client can be given —
    /// and it must not grow a *remote* address, which is the thing this list was asked not to show and
    /// the thing an exit genuinely does not have.
    #[test]
    fn an_exit_row_names_the_local_endpoint_and_the_strategy() {
        let status = neko_control::ZapretExitStatus {
            runtime: Some("docker".into()),
            daemon: true,
            image: "nekotui-zapret-exit:latest".into(),
            image_present: true,
            exits: vec![
                neko_control::ZapretExitRow {
                    name: "nekotui-zapret-exit-2081".into(),
                    host_port: Some(2081),
                    strategy: Some("alt9".into()),
                    engine: Some(neko_control::EngineFamily::Nfqws1),
                    share_lan: false,
                    running: true,
                    probe: false,
                    state: "running".into(),
                    lan_endpoint: None,
                    lan_error: None,
                },
                neko_control::ZapretExitRow {
                    name: "nekotui-zapret-exit-2082".into(),
                    host_port: Some(2082),
                    strategy: Some("alt11".into()),
                    engine: Some(neko_control::EngineFamily::Nfqws1),
                    share_lan: false,
                    running: false,
                    probe: false,
                    state: "exited".into(),
                    lan_endpoint: None,
                    lan_error: None,
                },
                neko_control::ZapretExitRow {
                    name: "nekotui-zapret-exit-2083".into(),
                    host_port: None,
                    strategy: Some("alt12".into()),
                    engine: Some(neko_control::EngineFamily::Nfqws1),
                    share_lan: false,
                    running: true,
                    probe: false,
                    state: "running".into(),
                    lan_endpoint: None,
                    lan_error: None,
                },
                // A measurement's instrument. It is a real container, so it is listed — but it is
                // not a channel the user established, and the row has to say so.
                neko_control::ZapretExitRow {
                    name: "nekotui-zapret-exit-2084".into(),
                    host_port: Some(2084),
                    strategy: Some("alt13".into()),
                    engine: Some(neko_control::EngineFamily::Nfqws1),
                    share_lan: false,
                    running: true,
                    probe: true,
                    state: "running".into(),
                    lan_endpoint: None,
                    lan_error: None,
                },
            ],
            guidance: None,
        };
        let rows = zapret_exit_rows(&status, None, false);
        assert_eq!(
            rows,
            "AUX 127.0.0.1:2081 → alt9\nAUX 127.0.0.1:2082 → alt11 · exited\nAUX — → alt12\n\
             AUX 127.0.0.1:2084 → alt13 · test probe"
        );
        assert!(
            !rows.contains("1080"),
            "the container's own port is unreachable from the host and must never be shown as the \
             local one"
        );
        assert!(
            !rows.contains(":443") && !rows.contains("://"),
            "the row names a loopback listener, never a remote endpoint"
        );
    }

    /// A TUN holding the exit's egress is labelled, because the row otherwise claims a datapath that
    /// is not there.
    ///
    /// The strategy is running in both calls and the rows differ by one word, which is the point: the
    /// marker is about *where the traffic goes*, not about the container's state. `ADR-0037` and
    /// `ADR-0052` are the records this pins — a running exit whose traffic a TUN captures is steering
    /// nothing, and the surface that lists it may not leave that unsaid.
    #[test]
    fn an_exit_whose_traffic_a_tun_captures_says_so() {
        let status = neko_control::ZapretExitStatus {
            runtime: Some("docker".into()),
            daemon: true,
            image: "nekotui-zapret-exit:latest".into(),
            image_present: true,
            exits: vec![neko_control::ZapretExitRow {
                name: "nekotui-zapret-exit-2081".into(),
                host_port: Some(2081),
                strategy: Some("alt9".into()),
                engine: Some(neko_control::EngineFamily::Nfqws1),
                share_lan: false,
                running: true,
                probe: false,
                state: "running".into(),
                lan_endpoint: None,
                lan_error: None,
            }],
            guidance: None,
        };
        assert_eq!(
            zapret_exit_rows(&status, None, false),
            "AUX 127.0.0.1:2081 → alt9"
        );
        assert_eq!(
            zapret_exit_rows(&status, None, true),
            "AUX 127.0.0.1:2081 → alt9 · through TUN"
        );
    }

    /// The router's own health is stated in the window whose rows it decides.
    ///
    /// The report was a window that printed the install recipes for a couple of seconds on a machine
    /// whose router never moved; the fix is that the rows survive a failure, and this is the other half
    /// of it. Rows that outlive the read that produced them are no longer a live report, so the window
    /// says which they are — and it says nothing at all while the router is answering, because a note
    /// that is always there is a note nobody reads.
    #[test]
    fn the_window_says_when_the_rows_are_a_last_report() {
        let mut state = test_state();
        assert_eq!(
            router_note(&state),
            "",
            "a healthy router owes the window no note at all"
        );

        // One failed probe: a doubt, stated as a count, with nothing painted red.
        state.record_router_probe(RouterProbe::Silent);
        let note = router_note(&state);
        assert!(
            note.contains(&format!("1 of {ROUTER_UNAVAILABLE_STRIKES}")),
            "a doubt names its count so the threshold is auditable: {note}"
        );
        assert!(
            note.contains("last ones it reported"),
            "and it still says the rows are not live: {note}"
        );

        // The verdict, which is the same strike count the header's colour reads.
        while state.zapret_router_strikes < ROUTER_UNAVAILABLE_STRIKES {
            state.record_router_probe(RouterProbe::Silent);
        }
        let note = router_note(&state);
        assert!(
            note.contains("has not answered 3 times in a row"),
            "the verdict is a sentence, not a ratio: {note}"
        );

        // And a healthy answer takes the note away, because the rows are live again.
        state.record_router_probe(RouterProbe::Answered(neko_control::ZapretExitStatus {
            runtime: Some("docker".into()),
            daemon: true,
            image: "nekotui-zapret-exit:latest".into(),
            image_present: true,
            exits: Vec::new(),
            guidance: None,
        }));
        assert_eq!(router_note(&state), "");
    }

    /// A LAN-shared exit prints the address the product **published**, not the wildcard the container
    /// was bound on, and not an address it only meant to publish on.
    ///
    /// The container's `-p 0.0.0.0:<port>:1080` is a bind address, and on Windows it is inside the
    /// WSL2 VM where no other device can reach it. Since `ADR-0159` the row carries the host-side
    /// publication, and that is the string a user pastes into a client on another machine — the whole
    /// reason the LAN address is displayed at the top of this window.
    #[test]
    fn a_lan_shared_exit_names_the_published_address() {
        let row =
            |lan_endpoint: Option<&str>, lan_error: Option<&str>| neko_control::ZapretExitRow {
                name: "nekotui-zapret-exit-2081".into(),
                host_port: Some(2081),
                strategy: Some("alt9".into()),
                engine: Some(neko_control::EngineFamily::Nfqws1),
                share_lan: true,
                running: true,
                probe: false,
                state: "running".into(),
                lan_endpoint: lan_endpoint.map(str::to_owned),
                lan_error: lan_error.map(str::to_owned),
            };
        let status = |row: neko_control::ZapretExitRow| neko_control::ZapretExitStatus {
            runtime: Some("docker".into()),
            daemon: true,
            image: "nekotui-zapret-exit:latest".into(),
            image_present: true,
            exits: vec![row],
            guidance: None,
        };

        // The published endpoint wins, and it is the one the reconciler produced rather than the LAN
        // address this function was handed.
        let rows = zapret_exit_rows(
            &status(row(Some("192.168.1.44:2081"), None)),
            Some(Ipv4Addr::new(192, 168, 1, 45)),
            false,
        );
        assert_eq!(rows, "AUX 192.168.1.44:2081 → alt9");

        // A share that produced no listener reads as loopback: the m window does not repeat the
        // container's intent after the machine has just said it could not publish it.
        let rows = zapret_exit_rows(
            &status(row(None, Some("could not publish"))),
            Some(Ipv4Addr::new(192, 168, 1, 44)),
            false,
        );
        assert_eq!(rows, "AUX 127.0.0.1:2081 → alt9");

        // Without a discovered address the loopback endpoint is printed rather than the wildcard.
        let rows = zapret_exit_rows(&status(row(Some("192.168.1.44:2081"), None)), None, false);
        assert_eq!(rows, "AUX 192.168.1.44:2081 → alt9");
    }

    #[test]
    fn wrapped_line_count_tracks_newlines_and_wrapping() {
        assert_eq!(wrapped_line_count("", 10), 1);
        assert_eq!(wrapped_line_count("short", 10), 1);
        // 20 display columns at width 10 needs two rows.
        assert_eq!(wrapped_line_count("12345678901234567890", 10), 2);
        // A blank separator plus a hint line is two rows.
        assert_eq!(wrapped_line_count("\nhint", 10), 2);
        // An error block contributes its own blank line and text line.
        assert_eq!(wrapped_line_count("\nhint\n\nError: nope", 80), 4);
        // Zero width must not panic; it degrades to one row per logical line.
        assert_eq!(wrapped_line_count("a\nb", 0), 2);
    }

    /// A stored group, so the offset the virtual entry introduces is visible in the rows.
    fn with_group() -> crate::state::UiState {
        let mut state = test_state();
        state.groups = vec![neko_domain::GroupSummary {
            id: neko_domain::GroupId::new(),
            name: "g0".to_owned(),
            kind: neko_domain::GroupKind::Manual,
            revision: 0,
            server_count: 0,
            zapret_strategy_count: 0,
            traffic_up_total: 0,
            traffic_down_total: 0,
            last_update_at_ms: None,
            last_error: None,
            warp_label: false,
            last_test_at_ms: None,
            last_test_kind: None,
            subscription_valid: None,
            last_opened_at_ms: None,
        }];
        state.status.current_group_id = state.groups.first().map(|group| group.id);
        state
    }

    /// A state with the raw tier enabled — `z` was pressed, so the virtual group exists.
    fn armed(mut state: crate::state::UiState) -> crate::state::UiState {
        state.zapret.status = neko_domain::ZapretEngineStatus::Armed;
        state.zapret_catalog = test_zapret_catalog(&[("general-alt9", false)]);
        state
    }

    /// The virtual group is a row of the `G` modal while the tier is enabled: first, typed
    /// `Zapret`, and carrying the strategy count — the report was that it was missing entirely.
    ///
    /// Position 0 is load-bearing: it is the same position `[`/`]` walks, so the cursor and Enter
    /// act on the row the user reads (`app.rs` moves `index` over this very order).
    #[test]
    fn the_virtual_group_is_a_row_of_the_modal_while_the_tier_is_enabled() {
        let state = armed(with_group());
        let rows = group_manager_rows(&state, 0);
        assert_eq!(rows.len(), 2, "one virtual row plus one stored group");
        assert!(
            rows[0].contains("Zapret · Zapret · 1 strategies · virtual"),
            "{}",
            rows[0]
        );
        assert!(rows[0].selected, "the cursor sits on it at index 0");
        // The stored group keeps its own row, shifted down and renumbered — nothing was displaced.
        assert!(rows[1].contains(" 2. g0 · Manual"), "{}", rows[1]);
        assert!(!rows[1].contains("Zapret"));

        // The cursor moves off the virtual row without the row leaving: `index` covers both.
        let rows = group_manager_rows(&state, 1);
        assert!(!rows[0].selected, "{}", rows[0]);
        assert!(rows[1].selected, "{}", rows[1]);
    }

    /// With the tier off the modal is exactly what it was: stored groups only, numbered from 1.
    #[test]
    fn the_modal_lists_only_stored_groups_while_the_tier_is_off() {
        let rows = group_manager_rows(&with_group(), 0);
        assert_eq!(rows.len(), 1);
        assert!(rows[0].contains(" 1. g0 · Manual"), "{}", rows[0]);
        assert!(!rows[0].contains("virtual"));
    }

    /// A stored group with a name and a size, in the order the database returns it.
    fn named(name: &str, server_count: u32) -> neko_domain::GroupSummary {
        neko_domain::GroupSummary {
            id: neko_domain::GroupId::new(),
            name: name.to_owned(),
            kind: neko_domain::GroupKind::Manual,
            revision: 0,
            server_count,
            zapret_strategy_count: 0,
            traffic_up_total: 0,
            traffic_down_total: 0,
            last_update_at_ms: None,
            last_error: None,
            warp_label: false,
            last_test_at_ms: None,
            last_test_kind: None,
            subscription_valid: None,
            last_opened_at_ms: None,
        }
    }

    /// The raw tier's **storage partition**, which is what `zapret-ctr-setup` creates: strategies and
    /// no servers, because `zapret_strategies` and `servers` are different tables.
    fn zapret_partition(name: &str, strategies: u32) -> neko_domain::GroupSummary {
        neko_domain::GroupSummary {
            id: neko_domain::GroupId::new(),
            name: name.to_owned(),
            kind: neko_domain::GroupKind::Zapret,
            revision: 0,
            // Zero by construction: a zapret partition never carries a `servers` row.
            server_count: 0,
            zapret_strategy_count: strategies,
            traffic_up_total: 0,
            traffic_down_total: 0,
            last_update_at_ms: None,
            last_error: None,
            warp_label: false,
            last_test_at_ms: None,
            last_test_kind: None,
            subscription_valid: None,
            last_opened_at_ms: None,
        }
    }

    /// The reported defect, as an assertion: the recipe's partition is stored, and it is not a row.
    ///
    /// `zapret-ctr-setup` creates a `GroupKind::Zapret` row so that `zapret_strategies.group_id` has
    /// something to point at, and the modal used to list it beside the user's own groups — the same
    /// catalog twice, once under a name that looked manageable and once as the view that actually is.
    /// The manageable-looking half read as empty, because a partition holds strategies rather than
    /// servers, and it was believed and deleted; `ON DELETE CASCADE` then took the catalog with it.
    ///
    /// The list now holds the groups the user manages and nothing else, so the strategies appear
    /// exactly once, under the virtual entry the raw tier owns.
    #[test]
    fn the_stored_zapret_partition_is_not_a_row_of_the_modal() {
        let mut state = armed(with_group());
        let mut stored = state.groups.clone();
        stored.push(zapret_partition("zapret", 22));
        state.set_groups(stored);

        assert_eq!(state.groups.len(), 1, "a partition is not a group");
        assert_eq!(state.groups[0].name, "g0");

        let rows = group_manager_rows(&state, 0);
        assert_eq!(rows.len(), 2, "the virtual row plus the one managed group");
        assert!(
            rows[0].contains("1. Zapret · Zapret · 1 strategies · virtual"),
            "{}",
            rows[0]
        );
        assert!(rows[1].contains(" 2. g0 · Manual"), "{}", rows[1]);
        assert!(
            !rows.iter().any(|row| row.contains("22 strategies")),
            "the catalog is not counted a second time by a stored row: {rows:?}"
        );
    }

    /// The virtual row's strategy count is the row's number, so it wears the count's yellow — the
    /// same colour every stored group's `srv` count already had.
    #[test]
    fn the_virtual_rows_strategy_count_is_yellow_like_every_other_count() {
        let state = armed(with_group());
        let rows = group_manager_rows(&state, 0);
        let count = rows[0]
            .spans
            .iter()
            .find(|span| span.content.as_ref() == "1")
            .expect("the strategy count is its own span");
        assert_eq!(count.style.fg, Some(theme::YELLOW), "{:?}", rows[0].spans);
    }

    /// A subscription's last refresh produced a number, and the row keeps it beside the kind
    /// (`0032`): `Subscription (325)` is the denominator the surviving `srv` count is read against.
    #[test]
    fn a_subscription_row_names_the_count_its_last_refresh_offered() {
        let mut state = armed(with_group());
        let mut group = named("sub", 190);
        group.kind = neko_domain::GroupKind::Subscription;
        group.subscription_valid = Some(325);
        state.set_groups(vec![group]);

        let rows = group_manager_rows(&state, 0);
        assert!(
            rows[1].contains("Subscription (325) · 190 srv"),
            "{}",
            rows[1]
        );
        let count = rows[1]
            .spans
            .iter()
            .find(|span| span.content.as_ref() == " (325)")
            .expect("the offered count is its own span");
        // Grey, like the rest of the metadata: the number belongs to the last refresh, not to the
        // group's current size. The live `190` below is the yellow one (iteration 95).
        assert_eq!(count.style.fg, Some(theme::MUTED), "{:?}", rows[1].spans);
        let live = rows[1]
            .spans
            .iter()
            .find(|span| span.content.as_ref() == "190")
            .expect("the live count is its own span");
        assert_eq!(live.style.fg, Some(theme::YELLOW));
    }

    /// A measurement newer than the group's last opening is a result the user has not read, and the
    /// row says so with the separator dot in the count's yellow (`0032`).
    #[test]
    fn a_group_tested_and_not_opened_since_wears_the_yellow_dot() {
        let mut state = armed(with_group());
        let mut group = named("late", 3);
        group.last_test_at_ms = Some(1_800_000);
        group.last_opened_at_ms = Some(1_700_000);
        state.set_groups(vec![group]);
        let rows = group_manager_rows(&state, 0);
        assert!(rows[1].ends_with(" •"), "{}", rows[1]);
        let dot = rows[1].spans.last().expect("a trailing span");
        assert_eq!(dot.content.as_ref(), " •");
        assert_eq!(dot.style.fg, Some(theme::YELLOW), "{:?}", rows[1].spans);

        // Opening the group after the measurement is what clears it.
        let mut group = named("read", 3);
        group.last_test_at_ms = Some(1_800_000);
        group.last_opened_at_ms = Some(1_900_000);
        state.set_groups(vec![group]);
        let rows = group_manager_rows(&state, 0);
        assert!(!rows[1].contains(" •"), "{}", rows[1]);
    }

    /// A group that has never been measured has no dot, and neither has one opened before the
    /// column existed (`None`): the mark is about an unread **result**, and nothing was measured.
    #[test]
    fn the_dot_needs_a_measurement_to_point_at() {
        let state = armed(with_group());
        let rows = group_manager_rows(&state, 0);
        assert!(!rows[1].contains(" •"), "{}", rows[1]);

        let mut state = armed(with_group());
        let mut group = named("open", 3);
        group.last_test_at_ms = Some(1_800_000);
        group.last_opened_at_ms = None;
        state.set_groups(vec![group]);
        let rows = group_manager_rows(&state, 0);
        assert!(rows[1].ends_with(" •"), "{}", rows[1]);
    }

    /// The modal lists the **walk** order, not the database's: the sort permutes the stored half, the
    /// pinned `Default` group leads it, and the virtual entry stays ahead of both.
    ///
    /// The point is the numbering: the modal prints a row's *position*, and `[`/`]` and Enter act on
    /// positions. A modal that rendered the database order would list rows the `]` key does not
    /// visit, which is the drift the shared row order exists to prevent.
    #[test]
    fn the_modal_lists_the_stored_groups_in_the_sorted_walk_order() {
        let mut state = armed(with_group());
        state.groups = vec![named("Zeta", 3), named("alpha", 10), named("Default", 1)];
        state.status.current_group_id = Some(state.groups[2].id);
        state.group_sort = crate::state::GroupSort::NameAsc;

        let rows = group_manager_rows(&state, 1);
        assert_eq!(rows.len(), 4, "the virtual row plus three stored ones");
        assert!(rows[0].contains("1. Zapret · Zapret"), "{}", rows[0]);
        // The pinned group is the first *stored* row, whatever index it holds in `groups`.
        assert!(rows[1].contains(" 2. Default · Manual"), "{}", rows[1]);
        assert!(rows[1].contains("*"), "and it is the group the table shows");
        assert!(rows[2].contains(" 3. alpha · Manual"), "{}", rows[2]);
        assert!(rows[3].contains(" 4. Zeta · Manual"), "{}", rows[3]);

        // The cursor addresses position 1, which is the second row — the numbering and the
        // highlight come from one list, so they cannot disagree.
        assert!(!rows[0].selected, "{}", rows[0]);
        assert!(rows[1].selected, "{}", rows[1]);
    }

    /// `G` lists the same numbered walk the bar and `[`/`]` use (`ADR-0114`): Zapret, the WARP
    /// group, Default, then the remaining sorted groups. With the tier off, only Zapret disappears
    /// and the WARP numerator and denominator both move back by one.
    ///
    /// The WARP row is **labelled**, not named (`ADR-0117`): it is still called `WARP` here because
    /// the assertion reads better that way, but the pin comes from the label — a fixture that set
    /// only the name would now fail, which is exactly the identity change this iteration made.
    #[test]
    fn the_group_modal_numbers_zapret_warp_and_default_as_one_walk() {
        let mut state = armed(with_group());
        let mut warp = named("WARP", 3);
        warp.warp_label = true;
        state.groups = vec![named("Sub", 0), named("Default", 0), warp];
        state.group_sort = crate::state::GroupSort::NameAsc;
        let rows = group_manager_rows(&state, 0);
        assert!(rows[0].contains("1. Zapret"), "{}", rows[0]);
        assert!(rows[1].contains("2. WARP"), "{}", rows[1]);
        assert!(rows[2].contains("3. Default"), "{}", rows[2]);
        assert!(rows[3].contains("4. Sub"), "{}", rows[3]);

        state.zapret.status = neko_domain::ZapretEngineStatus::Idle;
        let rows = group_manager_rows(&state, 0);
        assert!(rows[0].contains("1. WARP"), "{}", rows[0]);
        assert!(rows[1].contains("2. Default"), "{}", rows[1]);
        assert!(rows[2].contains("3. Sub"), "{}", rows[2]);
    }

    /// The `*` marker is one question with two answers: the virtual row is current while the table
    /// shows the `Zapret` view, a stored row when its group is `current_group_id`.
    #[test]
    fn the_current_marker_follows_what_the_table_shows() {
        let mut state = armed(with_group());
        state.zapret_view = true;
        let rows = group_manager_rows(&state, 1);
        // The highlight is the cursor, `*` is what the table shows; the two are independent, which
        // is what lets a user tell "where I am" from "what is open".
        assert!(rows[0].starts_with('*'), "{}", rows[0]);
        assert!(!rows[0].selected, "{}", rows[0]);
        assert!(rows[0].contains("1. Zapret"), "{}", rows[0]);
        // The stored group is still `current_group_id`, and the marker says so independently.
        assert!(rows[1].starts_with('*'), "{}", rows[1]);
        assert!(rows[1].selected, "{}", rows[1]);
        assert!(rows[1].contains("2. g0"), "{}", rows[1]);

        state.zapret_view = false;
        let rows = group_manager_rows(&state, 0);
        assert!(rows[0].selected, "{}", rows[0]);
        assert!(rows[0].contains("1. Zapret"), "{}", rows[0]);
        assert!(!rows[0].starts_with('*'), "{}", rows[0]);
    }

    /// A running tester is a mark on the group it is walking, read from the operation rather than
    /// stored — and `all-groups` marks every group it is actually testing.
    #[test]
    fn a_running_tester_marks_its_group_and_is_not_persisted() {
        let mut state = with_group();
        let group = state.groups[0].id;
        state.status.operations = vec![neko_domain::OperationSnapshot {
            id: neko_domain::OperationId::new(),
            kind: neko_domain::OperationKind::LatencyTest,
            state: neko_domain::OperationState::Running,
            scope: Some(format!("group:{group}")),
            completed: 0,
            total: Some(3),
            message: None,
            error: None,
            test_progress: None,
        }];
        let rows = group_manager_rows(&state, 0);
        assert!(rows[0].contains(" · ⏱ testing... (0/3)"), "{}", rows[0]);

        // The counts are the operation's own `completed`/`total`, the pair the footer prints: a
        // sweep over thousands of nodes has to say how far it has got, not only that it is running.
        state.status.operations[0].completed = 2;
        let rows = group_manager_rows(&state, 0);
        assert!(rows[0].contains(" · ⏱ testing... (2/3)"), "{}", rows[0]);

        state.status.operations[0].kind = neko_domain::OperationKind::SpeedTest;
        state.status.operations[0].scope = Some("all-groups".to_owned());
        let rows = group_manager_rows(&state, 0);
        assert!(rows[0].contains(" · ⇅ testing... (2/3)"), "{}", rows[0]);

        // A sweep that does not know its size has no pair to show; the mark stays readable.
        state.status.operations[0].total = None;
        let rows = group_manager_rows(&state, 0);
        assert!(rows[0].contains(" · ⇅ testing..."), "{}", rows[0]);
        assert!(!rows[0].contains('('), "{}", rows[0]);

        // A finished operation is not "running now"; the row falls back to the last measurement.
        state.status.operations[0].state = neko_domain::OperationState::Finished;
        let rows = group_manager_rows(&state, 0);
        assert!(!rows[0].contains("testing..."), "{}", rows[0]);
        assert!(!rows[0].contains("⇅"), "{}", rows[0]);
        assert!(rows[0].contains(" · ⏱ never"), "{}", rows[0]);
    }

    /// The list's window follows the cursor only at its edges, so `↑` inside a scrolled list moves
    /// the highlight rather than the rows.
    ///
    /// This is the arithmetic behind the `G` fix: a bottom-anchored `cursor_end - height` kept the
    /// cursor on the last visible line, so every press scrolled the list under a highlight that
    /// appeared not to move.
    #[test]
    fn the_group_window_keeps_a_moving_cursor_until_an_edge() {
        // View height 5, total 20 lines (its last page starts at 15).
        // Cursor lines 12..13 are inside a window that starts at 10: nothing moves.
        assert_eq!(group_list_offset(10, 12, 1, 5, 20), 10);
        // Cursor at the top visible line (10) still fits; one line above pulls the window up.
        assert_eq!(group_list_offset(10, 10, 1, 5, 20), 10);
        assert_eq!(group_list_offset(10, 9, 1, 5, 20), 9);
        // Down past the bottom: the window moves just enough to keep the cursor's last line.
        assert_eq!(group_list_offset(10, 15, 1, 5, 20), 11);
        // A stored overrun lands on the last page instead of scrolling past the end.
        assert_eq!(group_list_offset(u16::MAX, 19, 1, 5, 20), 15);
        // A wrapped cursor row taller than the window is top-aligned, not pushed off the bottom.
        assert_eq!(group_list_offset(0, 3, 8, 5, 20), 3);
    }

    /// The last measurement is the group's own aggregate, printed as an absolute local time under
    /// the icon of the tester that produced it.
    #[test]
    fn a_group_row_says_when_its_last_tester_ran_and_which_one() {
        let mut state = with_group();
        // A fixed instant: the assertion is the formatter's output, not the wall clock's.
        let at = 1_700_000_000_000i64;
        let when = crate::local_time::format_local_datetime(at);
        state.groups[0].last_test_at_ms = Some(at);
        state.groups[0].last_test_kind = Some(neko_domain::GroupTestKind::Latency);
        let rows = group_manager_rows(&state, 0);
        assert!(rows[0].contains(&format!(" · ⏱ {when}")), "{}", rows[0]);

        state.groups[0].last_test_kind = Some(neko_domain::GroupTestKind::Speed);
        let rows = group_manager_rows(&state, 0);
        assert!(rows[0].contains(&format!(" · ⇅ {when}")), "{}", rows[0]);

        // A pre-migration measurement has a time but no kind; the clock is the neutral default
        // rather than claiming the speed tester ran.
        state.groups[0].last_test_kind = None;
        let rows = group_manager_rows(&state, 0);
        assert!(rows[0].contains(&format!(" · ⏱ {when}")), "{}", rows[0]);

        // Never tested: the clock and the word, never an empty tail.
        state.groups[0].last_test_at_ms = None;
        let rows = group_manager_rows(&state, 0);
        assert!(rows[0].contains(" · ⏱ never"), "{}", rows[0]);
    }

    /// The row's colours are the request: only the name is white, the metadata is muted, and the
    /// server count itself is yellow.
    #[test]
    fn a_group_row_colours_only_its_name_and_its_server_count() {
        let mut state = with_group();
        state.groups[0].name = "Tokyo".to_owned();
        state.groups[0].server_count = 12;
        let rows = group_manager_rows(&state, 0);
        let line = rows[0].line(120);
        let span = |text: &str| {
            line.spans
                .iter()
                .find(|span| span.content == text)
                .unwrap_or_else(|| panic!("{text} in {line:?}"))
        };
        assert_eq!(span("Tokyo").style.fg, Some(crate::theme::TEXT));
        assert_eq!(span("12").style.fg, Some(crate::theme::YELLOW));
        assert_eq!(span("  1. ").style.fg, Some(crate::theme::MUTED));
        assert_eq!(span("Manual").style.fg, Some(crate::theme::MUTED));
        assert_eq!(span("rev 0").style.fg, Some(crate::theme::MUTED));
        assert_eq!(span(" never").style.fg, Some(crate::theme::MUTED));
    }

    /// The cursor is a full-width background, and it stays full-width when a name wraps: padding to
    /// a multiple of the viewport width is what covers the continuation line too.
    #[test]
    fn the_cursor_is_a_full_width_background() {
        let mut state = with_group();
        state.groups[0].name = "a name long enough to wrap past twenty cells".to_owned();
        let rows = group_manager_rows(&state, 0);
        let line = rows[0].line(20);
        assert!(
            line.spans
                .iter()
                .all(|span| span.style.bg == Some(crate::theme::SELECTION)),
            "every span carries the selection background: {line:?}"
        );
        let width: usize = line
            .spans
            .iter()
            .map(|span| unicode_width::UnicodeWidthStr::width(span.content.as_ref()))
            .sum();
        assert_eq!(width % 20, 0, "the highlight ends on a row boundary");

        // An unselected row is not padded and carries no background.
        let rows = group_manager_rows(&state, 1);
        let line = rows[0].line(20);
        assert!(
            line.spans
                .iter()
                .all(|span| span.style.bg != Some(crate::theme::SELECTION)),
            "{line:?}"
        );
    }
}

/// The `a` modal, asserted on a rendered buffer.
///
/// Iteration 93's report was "the modal is empty", which is a statement about **pixels**, not about
/// a value: the body was `input.as_str()` and the string was empty, so only a draw can show whether
/// the hint is there. The second test is the guard against "always draw the hint", which would hide
/// the link the user is typing.
#[cfg(test)]
mod add_modal_render_tests {
    use super::render;
    use crate::state::{ModalState, UiState, test_state};
    use neko_domain::SourceKind;
    use ratatui::{Terminal, backend::TestBackend};

    const WIDTH: u16 = 100;
    const HEIGHT: u16 = 30;

    fn draw_with_input(input: &str) -> String {
        let mut state: UiState = test_state();
        state.modal = Some(ModalState::AddServers {
            input: input.to_owned(),
            source_kind: SourceKind::Manual,
            title: "Add servers · URI / config / URL / file path".into(),
        });
        let mut terminal = Terminal::new(TestBackend::new(WIDTH, HEIGHT)).expect("a test terminal");
        terminal
            .draw(|frame| render(frame, &mut state, None))
            .expect("draw the modal");
        let buffer = terminal.backend().buffer();
        (0..HEIGHT)
            .map(|y| {
                (0..WIDTH)
                    .map(|x| buffer.cell((x, y)).map_or(" ", |cell| cell.symbol()))
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[test]
    fn an_empty_add_modal_explains_what_it_accepts() {
        let screen = draw_with_input("");
        assert!(screen.contains("Paste one share link"), "{screen}");
        assert!(screen.contains("vless"), "the schemes are listed: {screen}");
        assert!(
            screen.contains("Ctrl+V"),
            "the paste key is named: {screen}"
        );
    }

    #[test]
    fn a_typed_link_is_drawn_instead_of_the_hint() {
        let screen = draw_with_input("vless://example");
        assert!(screen.contains("vless://example"), "{screen}");
        assert!(
            !screen.contains("Paste one share link"),
            "the hint must not cover the input: {screen}"
        );
    }
}

/// The `Groups` modal, asserted on a rendered buffer: the full-width cursor and the three colours
/// are draw-time facts, and a span-level test cannot prove that the padding reached the panel edge
/// or that the terminal received the intended foregrounds.
#[cfg(test)]
mod group_modal_render_tests {
    use super::render;
    use crate::state::{ModalState, UiState, test_state};
    use ratatui::{Terminal, backend::TestBackend};

    const WIDTH: u16 = 120;
    const HEIGHT: u16 = 40;

    /// A list of `count` groups named `row00`, `row01`, … so a drawn row identifies its position.
    fn long_group_list(count: usize) -> UiState {
        let mut state = test_state();
        state.groups = (0..count)
            .map(|i| neko_domain::GroupSummary {
                id: neko_domain::GroupId::new(),
                name: format!("row{i:02}"),
                kind: neko_domain::GroupKind::Manual,
                revision: 0,
                server_count: 0,
                zapret_strategy_count: 0,
                traffic_up_total: 0,
                traffic_down_total: 0,
                last_update_at_ms: None,
                last_error: None,
                warp_label: false,
                last_test_at_ms: None,
                last_test_kind: None,
                subscription_valid: None,
                last_opened_at_ms: None,
            })
            .collect();
        state
    }

    fn set_cursor(state: &mut UiState, index: usize) {
        match &mut state.modal {
            Some(ModalState::GroupManager { index: cursor, .. }) => *cursor = index,
            other => panic!("the group manager is open: {other:?}"),
        }
    }

    fn stored_scroll(state: &UiState) -> u16 {
        match &state.modal {
            Some(ModalState::GroupManager { scroll, .. }) => *scroll,
            other => panic!("the group manager is open: {other:?}"),
        }
    }

    /// Draw the modal and answer the whole window as text; the draw also writes the clamped offset
    /// back into the modal, which is what the next press operates on.
    fn draw_group_manager(state: &mut UiState) -> String {
        let mut terminal = Terminal::new(TestBackend::new(WIDTH, HEIGHT)).expect("a test terminal");
        terminal
            .draw(|frame| render(frame, state, None))
            .expect("draw the modal");
        let buffer = terminal.backend().buffer();
        (0..HEIGHT)
            .map(|y| {
                (0..WIDTH)
                    .map(|x| buffer.cell((x, y)).map_or(" ", |cell| cell.symbol()))
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[test]
    fn the_selected_row_is_a_full_width_highlight_with_a_white_name_and_yellow_count() {
        let mut state = test_state();
        state.groups = vec![neko_domain::GroupSummary {
            id: neko_domain::GroupId::new(),
            name: "cursor-group".to_owned(),
            kind: neko_domain::GroupKind::Manual,
            revision: 0,
            server_count: 7,
            zapret_strategy_count: 0,
            traffic_up_total: 0,
            traffic_down_total: 0,
            last_update_at_ms: None,
            last_error: None,
            warp_label: false,
            last_test_at_ms: None,
            last_test_kind: None,
            subscription_valid: None,
            last_opened_at_ms: None,
        }];
        state.modal = Some(ModalState::GroupManager {
            index: 0,
            scroll: 0,
            error: None,
        });
        let mut terminal = Terminal::new(TestBackend::new(WIDTH, HEIGHT)).expect("a test terminal");
        terminal
            .draw(|frame| render(frame, &mut state, None))
            .expect("draw the modal");
        let buffer = terminal.backend().buffer();
        let row_text = |y: u16| {
            (0..WIDTH)
                .map(|x| buffer.cell((x, y)).map_or(" ", |cell| cell.symbol()))
                .collect::<String>()
        };
        let y = (0..HEIGHT)
            .find(|&y| row_text(y).contains("cursor-group"))
            .expect("the group row is drawn");
        let text = row_text(y);
        // `find` answers a byte offset; the border glyph `│` is multi-byte, so the terminal column
        // is the number of characters before the match, not the byte index.
        let column = |needle: &str| -> u16 {
            let byte = text.find(needle).unwrap_or_else(|| panic!("{needle}"));
            u16::try_from(text[..byte].chars().count()).expect("fits")
        };
        let name_x = column("cursor-group");
        let count_x = column("7 srv");
        let kind_x = column("Manual");

        assert_eq!(
            buffer.cell((name_x, y)).map(|cell| cell.fg),
            Some(crate::theme::TEXT),
            "the name is the one white value"
        );
        assert_eq!(
            buffer.cell((count_x, y)).map(|cell| cell.fg),
            Some(crate::theme::YELLOW),
            "the server count itself is yellow"
        );
        assert_eq!(
            buffer.cell((kind_x, y)).map(|cell| cell.fg),
            Some(crate::theme::MUTED),
            "the kind is muted"
        );

        // The selection starts just inside the left border and runs to just inside the right one.
        let left = u16::try_from(
            text[..text.find('│').expect("the left border")]
                .chars()
                .count(),
        )
        .expect("fits");
        let right = u16::try_from(
            text[..text.rfind('│').expect("the right border")]
                .chars()
                .count(),
        )
        .expect("fits");
        assert!(right > left);
        for x in left + 1..right {
            assert_eq!(
                buffer.cell((x, y)).map(|cell| cell.bg),
                Some(crate::theme::SELECTION),
                "cell {x} of the selected row is inside the highlight: {text}"
            );
        }
    }

    /// `↑` inside an already-scrolled `G` list moves the cursor, not the list.
    ///
    /// The report: with the cursor at the bottom and the window scrolled, pressing `↑` scrolled the
    /// whole list and left the highlight on the last line. The stored offset is what lets the
    /// highlight walk up inside the window; the draw only follows it when it reaches an edge.
    /// Wrapping is part of the same contract: a jump from the first row to the last lands on the
    /// last page, and the presses after it move the cursor up through that page normally.
    #[test]
    fn the_group_list_window_follows_the_cursor_only_at_its_edges() {
        // 60 rows in a ~23-line view: `scroll: 20` is a legal window that leaves rows below it.
        let mut state = long_group_list(60);
        state.modal = Some(ModalState::GroupManager {
            index: 25,
            scroll: 20,
            error: None,
        });

        let bottom = draw_group_manager(&mut state);
        assert!(
            bottom.contains("row20"),
            "the stored window still starts at row20: {bottom}"
        );
        assert!(
            !bottom.contains("row19"),
            "the row above the window is folded away: {bottom}"
        );

        // One `↑` from the bottom: the highlight moves up a row, the window does not move.
        set_cursor(&mut state, 24);
        let one_up = draw_group_manager(&mut state);
        assert!(
            one_up.contains("row20"),
            "the window did not scroll under the cursor: {one_up}"
        );
        assert!(
            !one_up.contains("row19"),
            "no row entered from the top edge: {one_up}"
        );
        assert_eq!(stored_scroll(&state), 20, "the stored offset is unchanged");

        // The cursor reaches the top visible row; the next `↑` scrolls by exactly one line.
        set_cursor(&mut state, 19);
        let two_up = draw_group_manager(&mut state);
        assert!(
            two_up.contains("row19"),
            "the cursor brought its own row into view: {two_up}"
        );
        assert_eq!(
            stored_scroll(&state),
            19,
            "the offset followed the cursor at the top edge"
        );

        // Wrapping from the first row to the last lands on the last page, not on an empty window.
        set_cursor(&mut state, 0);
        draw_group_manager(&mut state);
        assert_eq!(stored_scroll(&state), 0, "the first page is at zero");
        set_cursor(&mut state, 59);
        let wrapped = draw_group_manager(&mut state);
        assert!(
            wrapped.contains("row59"),
            "the last group is visible after the wrap: {wrapped}"
        );
        assert!(
            !wrapped.contains("row00"),
            "a wrap to the last row shows the last page: {wrapped}"
        );
    }
}

/// The chain confirmation's render arm (handbook §7.5 M-1…M-3), asserted on a rendered buffer.
///
/// The view-model's own tests pin what a prompt *says*; this pins that the modal **draws** it — the
/// title, the body, and the verb the confirm key will perform. That verb is the one thing a
/// value-level test cannot see, and it is the only place the interface tells the user which way the
/// key is about to go: the same key enables in one state and disables in the other.
#[cfg(test)]
mod chain_modal_render_tests {
    use super::render;
    use crate::state::{ModalState, test_state};
    use ratatui::{Terminal, backend::TestBackend};

    const WIDTH: u16 = 120;
    const HEIGHT: u16 = 40;

    fn drawn(prompt: crate::chain_view::ChainPrompt) -> String {
        let mut state = test_state();
        state.modal = Some(ModalState::Chain(prompt));
        let mut terminal = Terminal::new(TestBackend::new(WIDTH, HEIGHT)).expect("a test terminal");
        terminal
            .draw(|frame| render(frame, &mut state, None))
            .expect("draw the modal");
        let buffer = terminal.backend().buffer();
        (0..HEIGHT)
            .map(|y| {
                (0..WIDTH)
                    .filter_map(|x| buffer.cell((x, y)).map(|cell| cell.symbol().to_owned()))
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// An enable prompt draws its title, its body and the word `enable`.
    #[test]
    fn the_enable_prompt_draws_its_title_body_and_verb() {
        let mut state = test_state();
        state.runtime.chain.intent = true;
        let screen = drawn(crate::chain_view::ChainPrompt::for_press(
            &state.runtime,
            &|_id: neko_domain::ServerId| None,
        ));
        // `intent` on with no plan is the plan case, so this is M-1's text.
        assert!(screen.contains("Enable chain mode?"), "{screen}");
        assert!(screen.contains("turns on as a plan"), "{screen}");
        assert!(screen.contains("enable"), "{screen}");
        assert!(
            !screen.contains("disable"),
            "M-1 is not a disable: {screen}"
        );
    }

    /// The disable prompt draws the other title and the other verb, so the two directions cannot be
    /// confused by a user who only reads the last line.
    #[test]
    fn the_disable_prompt_draws_the_other_verb() {
        let mut state = test_state();
        state.runtime.chain = neko_domain::ChainSnapshot {
            intent: true,
            applied: true,
            primary: Some(neko_domain::ServerId::new()),
            members: Vec::new(),
            mega: Vec::new(),
        };
        let screen = drawn(crate::chain_view::ChainPrompt::for_press(
            &state.runtime,
            &|_id: neko_domain::ServerId| None,
        ));
        assert!(screen.contains("Disable chain mode?"), "{screen}");
        assert!(screen.contains("keeps working as usual"), "{screen}");
        assert!(screen.contains("disable"), "{screen}");
    }
}

/// The dot cycle at the end of the `Scan` row while a batch runs (`ADR-0217`).
///
/// Three steps, one every 400 ms: fast enough to read as motion, slow enough not to flicker at the
/// terminal's refresh rate.
#[cfg(feature = "warp")]
fn scan_dots(elapsed: std::time::Duration) -> &'static str {
    match (elapsed.as_millis() / 400) % 3 {
        0 => ".",
        1 => "..",
        _ => "...",
    }
}

/// The `a` modal's new **via** row and its inverted Create chip, asserted on a rendered buffer.
#[cfg(all(test, feature = "warp"))]
mod warp_add_render_tests {
    use super::render;
    use crate::state::{ModalState, test_state};
    use crate::theme;
    use neko_domain::{AppliedConnection, ServerId, WarpTunnelKind};
    use ratatui::{Terminal, backend::TestBackend, style::Modifier};

    const WIDTH: u16 = 120;
    const HEIGHT: u16 = 40;

    /// A connection the applied plan reports as listening.
    fn connection(addr: &str) -> AppliedConnection {
        AppliedConnection {
            server_id: ServerId::new(),
            socks_addr: addr.parse().expect("a literal address"),
            primary: true,
            share_lan: false,
        }
    }

    /// Render the modal and return the terminal plus its buffer text, so a test can read either.
    fn draw_with(
        devices: Vec<neko_domain::WarpDeviceSummary>,
        endpoint_rows: Vec<neko_domain::WarpEndpointSummary>,
        via: Option<u16>,
        field: u8,
        section: u8,
        bottom_row: usize,
    ) -> (Terminal<TestBackend>, String) {
        let mut state = test_state();
        state.runtime.applied.connections =
            vec![connection("127.0.0.1:2080"), connection("127.0.0.1:2085")];
        state.modal = Some(ModalState::WarpAdd {
            transport: WarpTunnelKind::WireGuard,
            via,
            field,
            error: None,
            section,
            devices,
            device_index: 0,
            devices_loaded: true,
            endpoints: endpoint_rows,
            endpoints_for: Some("row-1".to_owned()),
            endpoint_index: 0,
            bottom_row,
            picking: false,
            busy: crate::state::WarpBusy::Idle,
            seed: 1,
            round: 0,
        });
        let mut terminal = Terminal::new(TestBackend::new(WIDTH, HEIGHT)).expect("a test terminal");
        terminal
            .draw(|frame| render(frame, &mut state, None))
            .expect("draw the modal");
        let buffer = terminal.backend().buffer();
        let text = (0..HEIGHT)
            .map(|y| {
                (0..WIDTH)
                    .filter_map(|x| buffer.cell((x, y)).map(|cell| cell.symbol().to_owned()))
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n");
        (terminal, text)
    }

    /// A stored device with two measured rows, drawn with the panel's mode fields under the test's
    /// control: the selection mode, the highlighted row, the starred row and what is in flight.
    fn draw_configured(
        picking: bool,
        bottom_row: usize,
        endpoint_index: usize,
        busy: crate::state::WarpBusy,
    ) -> (Terminal<TestBackend>, String) {
        let mut state = test_state();
        state.status.warp_unwanted_colos = vec!["DME".to_owned()];
        state.runtime.applied.connections =
            vec![connection("127.0.0.1:2080"), connection("127.0.0.1:2085")];
        state.modal = Some(ModalState::WarpAdd {
            transport: WarpTunnelKind::WireGuard,
            via: None,
            field: 0,
            error: None,
            section: 1,
            devices: vec![existing()],
            device_index: 0,
            devices_loaded: true,
            endpoints: vec![
                endpoint_row("188.114.96.96", "ARN", 41),
                endpoint_row("8.6.112.1", "DME", 38),
            ],
            endpoints_for: Some("row-1".to_owned()),
            endpoint_index,
            bottom_row,
            picking,
            busy,
            seed: 1,
            round: 0,
        });
        let mut terminal = Terminal::new(TestBackend::new(WIDTH, HEIGHT)).expect("a test terminal");
        terminal
            .draw(|frame| render(frame, &mut state, None))
            .expect("draw the modal");
        let buffer = terminal.backend().buffer();
        let text = (0..HEIGHT)
            .map(|y| {
                (0..WIDTH)
                    .filter_map(|x| buffer.cell((x, y)).map(|cell| cell.symbol().to_owned()))
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n");
        (terminal, text)
    }

    /// The first cell of the row containing `needle`, for a colour assertion.
    fn row_cell<'a>(
        buffer: &'a ratatui::buffer::Buffer,
        text: &str,
        needle: &str,
    ) -> &'a ratatui::buffer::Cell {
        let area = crate::layout::centered(88, 80, ratatui::layout::Rect::new(0, 0, WIDTH, HEIGHT));
        let y = text
            .lines()
            .position(|line| line.contains(needle))
            .expect("the row is drawn") as u16;
        buffer.cell((area.x + 1, y)).expect("a painted cell")
    }

    /// The generate form: no device, the action row selected.
    fn draw(via: Option<u16>) -> (Terminal<TestBackend>, String) {
        draw_with(Vec::new(), Vec::new(), via, 3, 0, 0)
    }

    fn existing() -> neko_domain::WarpDeviceSummary {
        neko_domain::WarpDeviceSummary {
            id: "row-1".to_owned(),
            name: "2de4 (WireGuard)".to_owned(),
            kind: WarpTunnelKind::WireGuard,
            device_id: "dev-2de4".to_owned(),
            created_at_ms: 0,
            last_used_at_ms: None,
        }
    }

    /// Both halves are always drawn, on both selections: a stored device shows its own transport and
    /// `—` for via instead of hiding the rows, the action row says `Selected`, and the terms line
    /// stays. Importing a `.conf` is the ordinary importer's job, so there is no source or path row.
    #[test]
    fn both_halves_are_drawn_for_a_new_and_a_stored_device() {
        let (_, generate) = draw(None);
        assert!(generate.contains("Transport"), "{generate}");
        assert!(generate.contains("Get Via"), "{generate}");
        assert!(generate.contains("Create device"), "{generate}");
        assert!(generate.contains("Cloudflare"), "{generate}");
        assert!(!generate.contains("Source"), "{generate}");
        assert!(!generate.contains("Path        "), "{generate}");

        let (terminal, stored) = draw_with(vec![existing()], Vec::new(), Some(2085), 0, 0, 0);
        assert!(stored.contains("2de4 (WireGuard)"), "{stored}");
        assert!(
            stored.contains("WireGuard (xray)"),
            "the stored device's own transport is shown: {stored}"
        );
        assert!(stored.contains("Selected"), "{stored}");
        // The action row of a **stored** device is a green statement, not the blue of a pending
        // action. The cursor is on the Device row, so the row is not inverted.
        let buffer = terminal.backend().buffer();
        let area = crate::layout::centered(88, 80, ratatui::layout::Rect::new(0, 0, WIDTH, HEIGHT));
        let row = (area.y..area.bottom())
            .find(|y| {
                let text: String = (area.x..area.right())
                    .filter_map(|x| buffer.cell((x, *y)).map(|cell| cell.symbol().to_owned()))
                    .collect();
                text.contains(" Selected ")
            })
            .expect("the Selected action row is drawn");
        let cell = buffer.cell((area.x + 1, row)).expect("a painted cell");
        assert_eq!(
            cell.fg,
            theme::GREEN,
            "Selected is green for a stored device"
        );
        assert_ne!(cell.bg, theme::SELECTION, "and the cursor is not on it");
        assert!(
            stored.contains("Cloudflare"),
            "the terms line stays for a stored device: {stored}"
        );
        assert!(!stored.contains("Create device"), "{stored}");
        assert!(!stored.contains(":2085"), "{stored}");
    }

    /// The row names the live plan in the units the runtime uses — the loopback port it actually
    /// bound — and the default is the em dash (`—`), not an empty field.
    #[test]
    fn the_via_row_names_the_live_port_and_defaults_to_direct() {
        let (_, text) = draw(Some(2085));
        assert!(text.contains("Get Via"), "{text}");
        assert!(text.contains(":2085"), "{text}");
        assert!(
            text.contains("WireGuard"),
            "the transport row names the engine that runs it: {text}"
        );

        let (_, text) = draw(None);
        assert!(text.contains("Get Via"), "{text}");
        assert!(text.contains("— (direct)"), "{text}");
    }

    /// The action row is the panel's inverted selection: the cursor's background as a block, the
    /// text colour for the word. The property is asserted on the **cells of the word**, because a
    /// style on a `Span` that the widget never paints would still pass a string comparison.
    #[test]
    fn the_create_row_is_an_inverted_chip() {
        let (terminal, text) = draw(None);
        let buffer = terminal.backend().buffer();
        let y = (0..HEIGHT)
            .find(|y| {
                let row: String = (0..WIDTH)
                    .filter_map(|x| buffer.cell((x, *y)).map(|cell| cell.symbol().to_owned()))
                    .collect();
                row.contains("Create")
            })
            .expect("the create row is drawn");
        let row: String = (0..WIDTH)
            .filter_map(|x| buffer.cell((x, y)).map(|cell| cell.symbol().to_owned()))
            .collect();
        let x = u16::try_from(
            row[..row.find("Create").expect("the word is on the row")]
                .chars()
                .count(),
        )
        .expect("the row is inside the test terminal");
        for offset in 0..u16::try_from(" Create device ".len()).expect("a literal width") {
            let cell = buffer
                .cell((x - 1 + offset, y))
                .expect("the chip's cells are painted");
            assert_eq!(cell.bg, theme::SELECTION, "the chip is a solid block");
            assert_eq!(cell.fg, theme::TEXT, "and its text is the base colour");
            assert!(
                cell.modifier.contains(Modifier::BOLD),
                "the active chip is bold, like `CHAIN ACTIVE`"
            );
        }
        assert!(text.contains("Create device"), "{text}");
    }

    /// The endpoint table keeps its headings with no rows at all, and the Scan chip sits above them:
    /// the panel was asking for `n` in a footer line, which is not a control.
    #[test]
    fn an_empty_endpoint_table_still_shows_its_headings_and_the_scan_chip() {
        let (_, text) = draw_with(vec![existing()], Vec::new(), None, 0, 1, 0);
        assert!(text.contains("[n] Scan"), "{text}");
        assert!(text.contains("open the list with Select node"), "{text}");
        assert!(text.contains("[s] Select node"), "{text}");
        for heading in ["endpoint", "colo", "ping"] {
            assert!(
                text.contains(heading),
                "the `{heading}` heading is drawn before any row exists: {text}"
            );
        }
    }

    fn endpoint_row(address: &str, colo: &str, latency: u32) -> neko_domain::WarpEndpointSummary {
        neko_domain::WarpEndpointSummary {
            address: address.to_owned(),
            port: 2408,
            colo: Some(colo.to_owned()),
            latency_ms: Some(latency),
            measured_at_ms: 0,
        }
    }

    /// Scan and Create are cursor rows, not footer shortcuts. Scan is blue and Create is grey until
    /// **both** halves exist; with a device and a measured endpoint Create turns blue, and the cursor
    /// inverts either one. The footer keeps only the keys without a row (`r`, `Esc`) and the hints
    /// are separated from `Selected`/Create by a blank line.
    #[test]
    fn the_scan_and_create_rows_are_selectable_buttons() {
        let (terminal, text) = draw_with(vec![existing()], Vec::new(), None, 0, 1, 0);
        assert!(text.contains("[n] Scan"), "{text}");
        assert!(text.contains("[y] Create WARP-node"), "{text}");
        assert!(
            text.contains("[r] erase list and rescan   [Esc] close"),
            "the footer names only the keys without a button: {text}"
        );
        assert!(!text.contains("[n] scan"), "{text}");
        assert!(!text.contains("[y] accept"), "{text}");

        let buffer = terminal.backend().buffer();
        let area = crate::layout::centered(88, 80, ratatui::layout::Rect::new(0, 0, WIDTH, HEIGHT));
        let row_of = |needle: &str| {
            (area.y..area.bottom()).find(|y| {
                let row: String = (area.x..area.right())
                    .filter_map(|x| buffer.cell((x, *y)).map(|cell| cell.symbol().to_owned()))
                    .collect();
                row.contains(needle)
            })
        };
        let scan = row_of("[n] Scan").expect("the Scan row is drawn");
        let scan_cell = buffer.cell((area.x + 1, scan)).expect("a painted cell");
        assert_eq!(scan_cell.bg, theme::SELECTION, "the cursor is on Scan");
        let create = row_of("[y] Create").expect("the Create row is drawn");
        let create_cell = buffer.cell((area.x + 1, create)).expect("a painted cell");
        assert_ne!(create_cell.bg, theme::SELECTION, "and not on Create");
        assert_eq!(
            create_cell.fg,
            theme::MUTED,
            "with no measured endpoint Create is grey, not blue"
        );

        let (terminal, _) = draw_with(
            vec![existing()],
            vec![endpoint_row("188.114.96.96", "ARN", 41)],
            None,
            0,
            1,
            0,
        );
        let buffer = terminal.backend().buffer();
        let create = row_of("[y] Create").expect("the Create row is drawn");
        let create_cell = buffer.cell((area.x + 1, create)).expect("a painted cell");
        assert_eq!(
            create_cell.fg,
            theme::BLUE,
            "a device plus a measured endpoint makes Create available"
        );

        let (terminal, _) = draw_with(
            vec![existing()],
            vec![endpoint_row("188.114.96.96", "ARN", 41)],
            None,
            0,
            1,
            2,
        );
        let buffer = terminal.backend().buffer();
        let create = row_of("[y] Create").expect("the Create row is still drawn");
        let create_cell = buffer.cell((area.x + 1, create)).expect("a painted cell");
        assert_eq!(
            create_cell.bg,
            theme::SELECTION,
            "the cursor can reach Create"
        );
    }

    /// A batch takes seconds, so the `Scan` row counts them in dots and the hint under it is muted —
    /// the panel has no way to show progress otherwise.
    #[test]
    fn the_scan_row_cycles_dots_and_its_hint_is_muted() {
        use super::scan_dots;
        use std::time::{Duration, Instant};

        assert_eq!(scan_dots(Duration::from_millis(0)), ".");
        assert_eq!(scan_dots(Duration::from_millis(400)), "..");
        assert_eq!(scan_dots(Duration::from_millis(800)), "...");
        assert_eq!(scan_dots(Duration::from_millis(1_200)), ".");

        let (terminal, text) = draw_configured(
            false,
            0,
            0,
            crate::state::WarpBusy::Scanning {
                scanned: 0,
                budget: 20,
                started: Instant::now() - Duration::from_millis(900),
            },
        );
        assert!(
            text.contains("[n] Scan ..."),
            "the dots say it is running: {text}"
        );
        assert!(
            text.contains("measure a small batch"),
            "the hint stays on screen: {text}"
        );
        let hint = row_cell(terminal.backend().buffer(), &text, "measure a small batch");
        assert_eq!(hint.fg, theme::MUTED, "the hint is a note, not a value");
        assert_ne!(hint.fg, theme::TEXT);
    }

    /// The chosen pair is a note on the button, not a `Selected:` row, and the footer keeps only the
    /// keys without a button.
    #[test]
    fn the_create_button_carries_the_chosen_pair() {
        let (_, text) = draw_configured(false, 2, 0, crate::state::WarpBusy::Idle);
        assert!(
            text.contains("[y] Create WARP-node  [2de4 (WireGuard) + 188.114.96.96:2408]"),
            "the pair is the button's note: {text}"
        );
        assert!(
            !text.contains("Selected:"),
            "the extra line is gone: {text}"
        );

        let (_, text) = draw_configured(false, 2, 1, crate::state::WarpBusy::Idle);
        assert!(
            text.contains("[2de4 (WireGuard) + 8.6.112.1:2408]"),
            "the note follows the star: {text}"
        );

        // A half that is not chosen is a `?` in its place, so the note says what is missing instead
        // of disappearing when the form is incomplete.
        let (_, text) = draw_with(Vec::new(), Vec::new(), None, 3, 0, 0);
        assert!(text.contains("[y] Create WARP-node  [? + ?]"), "{text}");
        let (terminal, text) = draw_with(vec![existing()], Vec::new(), None, 0, 1, 2);
        assert!(
            text.contains("[y] Create WARP-node  [2de4 (WireGuard) + ?]"),
            "{text}"
        );
        let create = row_cell(terminal.backend().buffer(), &text, "[y] Create");
        assert_eq!(
            create.fg,
            theme::MUTED,
            "a node without an endpoint cannot be created, so the button stays grey"
        );
    }

    /// `Select node` is a row above the table; in the selection mode the same row becomes the mode's
    /// instructions, and no other row is highlighted except the one the cursor is on.
    #[test]
    fn the_select_row_opens_the_list_and_then_becomes_its_hint() {
        let (terminal, text) = draw_configured(false, 1, 0, crate::state::WarpBusy::Idle);
        assert!(text.contains("[s] Select node"), "{text}");
        let idle = row_cell(terminal.backend().buffer(), &text, "[s] Select node");
        assert_eq!(idle.bg, theme::SELECTION, "the cursor is on Select node");

        let (terminal, text) = draw_configured(true, 1, 0, crate::state::WarpBusy::Idle);
        assert!(
            text.contains("[Enter] chooses the highlighted node"),
            "{text}"
        );
        assert!(text.contains("[Esc] leaves the list"), "{text}");
        assert!(!text.contains("[s] Select node"), "{text}");
        let mode = row_cell(terminal.backend().buffer(), &text, "[Enter] chooses");
        assert_eq!(mode.fg, theme::YELLOW, "the mode says it is on");
        // The star is still on row 1 while the cursor is on row 2: walking is not choosing.
        assert!(
            text.lines()
                .any(|line| line.contains("188.114.96.96") && line.contains('*')),
            "the star stays where Enter left it: {text}"
        );
    }

    /// The selector is a **row**, not a chip: the inverted background reaches the panel's inner edge,
    /// and an unwanted colo stays red on a row the cursor is not on (`ADR-0217`, `ADR-0218`).
    #[test]
    fn the_selected_endpoint_row_is_highlighted_to_the_panel_edge() {
        let mut state = test_state();
        state.status.warp_unwanted_colos = vec!["DME".to_owned()];
        state.modal = Some(ModalState::WarpAdd {
            transport: WarpTunnelKind::WireGuard,
            via: None,
            field: 0,
            error: None,
            section: 1,
            devices: vec![neko_domain::WarpDeviceSummary {
                id: "row-1".to_owned(),
                name: "2de4 (WireGuard)".to_owned(),
                kind: WarpTunnelKind::WireGuard,
                device_id: "dev-2de4".to_owned(),
                created_at_ms: 0,
                last_used_at_ms: None,
            }],
            device_index: 0,
            devices_loaded: true,
            endpoints: vec![
                neko_domain::WarpEndpointSummary {
                    address: "188.114.96.96".to_owned(),
                    port: 2408,
                    colo: Some("ARN".to_owned()),
                    latency_ms: Some(41),
                    measured_at_ms: 0,
                },
                neko_domain::WarpEndpointSummary {
                    address: "8.6.112.1".to_owned(),
                    port: 2408,
                    colo: Some("DME".to_owned()),
                    latency_ms: Some(38),
                    measured_at_ms: 0,
                },
            ],
            endpoints_for: Some("row-1".to_owned()),
            endpoint_index: 0,
            // In the selection mode this is the index of the highlighted **row**, not a button.
            bottom_row: 0,
            picking: true,
            busy: crate::state::WarpBusy::Idle,
            seed: 1,
            round: 0,
        });
        let mut terminal = Terminal::new(TestBackend::new(WIDTH, HEIGHT)).expect("a test terminal");
        terminal
            .draw(|frame| render(frame, &mut state, None))
            .expect("draw the modal");
        let buffer = terminal.backend().buffer();
        let area = crate::layout::centered(88, 80, ratatui::layout::Rect::new(0, 0, WIDTH, HEIGHT));
        let row_of = |needle: &str| {
            (area.y..area.bottom()).find(|y| {
                let row: String = (area.x..area.right())
                    .filter_map(|x| buffer.cell((x, *y)).map(|cell| cell.symbol().to_owned()))
                    .collect();
                row.contains(needle)
            })
        };
        let selected = row_of("188.114.96.96").expect("the selected row is drawn");
        let edge = buffer
            .cell((area.right() - 2, selected))
            .expect("the last inner cell is painted");
        assert_eq!(
            edge.bg,
            theme::SELECTION,
            "the highlight has to reach the panel's inner edge"
        );

        let other = row_of("8.6.112.1").expect("the unselected row is drawn");
        let mut saw_red = false;
        for x in area.x..area.right() {
            let cell = buffer.cell((x, other)).expect("a painted cell");
            if cell.symbol() == "D" && cell.fg == theme::RED {
                saw_red = true;
            }
        }
        assert!(
            saw_red,
            "an unwanted colo on a row without the cursor is red"
        );
    }
}

/// The `m` window's chain map (handbook §7.4), asserted on a rendered buffer.
///
/// The map is drawn inside the connections window rather than in a window of its own, so the thing to
/// pin is that the block appears **there**, beside the flows, when a chain is applied — and that it
/// does not appear at all when there is none.
#[cfg(test)]
mod chain_map_render_tests {
    use super::render;
    use crate::state::{ModalState, ServerSort, UiState, test_state};
    use neko_domain::{AppliedConnection, ChainSnapshot, GroupId, ServerId};
    use ratatui::{Terminal, backend::TestBackend};

    const WIDTH: u16 = 140;
    const HEIGHT: u16 = 44;

    /// A state whose catalogue resolves the chain's endpoints, which is what the map needs.
    ///
    /// `UiCatalog::row` reads the id index, and only `replace` builds it — the other fixture in this
    /// file assigns `summaries` directly, so a test built on it would silently render `unknown`. The
    /// addresses are distinct so the route line is checkable: a map that printed the same endpoint
    /// twice would pass a test that only looked for `destination`.
    fn state_with_chain(chain: Option<ChainSnapshot>) -> UiState {
        use std::sync::Arc;
        let group = GroupId::new();
        let primary = ServerId::new();
        let aux = ServerId::new();
        let row = |id: ServerId, name: &str, address: &str, port: u16| neko_domain::ServerSummary {
            id,
            group_id: group,
            protocol: neko_domain::ProtocolKind::Vless,
            required_backend: neko_domain::RequiredBackend::SingBox,
            address: Arc::from(address),
            port,
            name: Arc::from(name),
            geo_country_code: None,
            geo_city: None,
            test_status: neko_domain::TestStatus::Unknown,
            latency_ms: None,
            speed_down_mbps: None,
            speed_up_mbps: None,
            traffic_up_total: 0,
            traffic_down_total: 0,
            sort_order: 0,
            search_key: Arc::from("key"),
            update_rev: 1,
            measured_via_chain: false,
            unencrypted: false,
            test_degree: None,
            colo: None,
        };
        let mut state = test_state();
        state.catalog.replace(
            1,
            vec![
                row(primary, "Tokyo", "203.0.113.10", 443),
                row(aux, "Oslo", "198.51.100.7", 8443),
            ],
            ServerSort::Original,
            None,
        );
        // Through the same funnel production uses, so the fixture also fills `seen_endpoints` — the
        // cache a Primary from another group is resolved from.
        state.remember_endpoints();
        state.runtime.applied.connections = vec![
            AppliedConnection {
                server_id: primary,
                socks_addr: "127.0.0.1:2080".parse().expect("a literal address"),
                primary: true,
                share_lan: false,
            },
            AppliedConnection {
                server_id: aux,
                socks_addr: "127.0.0.1:2081".parse().expect("a literal address"),
                primary: false,
                share_lan: false,
            },
        ];
        state.runtime.chain = chain.unwrap_or_else(|| ChainSnapshot {
            intent: true,
            applied: true,
            primary: Some(primary),
            members: vec![neko_domain::ChainMember {
                server: aux,
                port: 2081,
            }],
            mega: Vec::new(),
        });
        state
    }

    fn drawn(state: &UiState) -> String {
        drawn_with_scroll(state, 0)
    }

    /// The window at a given scroll offset. Separate from [`drawn`] so a test can drive the offset the
    /// arrows drive, and so the clamp can be asserted with `u16::MAX` — which is what `End` stores.
    fn drawn_with_scroll(state: &UiState, scroll: u16) -> String {
        let mut state = state.clone();
        state.modal = Some(ModalState::Connections {
            error: None,
            scroll,
        });
        let mut terminal = Terminal::new(TestBackend::new(WIDTH, HEIGHT)).expect("a test terminal");
        terminal
            .draw(|frame| render(frame, &mut state, None))
            .expect("draw the connections window");
        let buffer = terminal.backend().buffer();
        (0..HEIGHT)
            .map(|y| {
                (0..WIDTH)
                    .filter_map(|x| buffer.cell((x, y)).map(|cell| cell.symbol().to_owned()))
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// A flow row, numbered so a test can tell where the window is looking.
    fn flow(index: usize) -> neko_domain::RuntimeFlowSummary {
        neko_domain::RuntimeFlowSummary {
            id: format!("flow-{index}"),
            slot: neko_domain::RuntimeSlot::Primary,
            network: Some("tcp".to_owned()),
            source: Some(format!("127.0.0.1:{}", 20_000 + index)),
            destination: Some(format!("host{index}.example:443")),
            host: Some(format!("host{index}.example")),
            process: None,
            inbound: None,
            rule: None,
            upload: 1,
            download: 2,
            chains: Vec::new(),
        }
    }

    /// An applied chain draws its routes and the address disclosure (`R-18`).
    ///
    /// Each hop is an **endpoint**, not a name: the maintainer asked for it, and the fixture's two
    /// rows deliberately have the same shape of name and different addresses, which is the case a
    /// name-based map cannot render legibly. The route starts at `You`, and there is no `Chain map:`
    /// heading above the block — the map's own first line is already one, and a heading over a heading
    /// spends a third of the window's height saying the same thing twice.
    #[test]
    fn an_applied_chain_draws_its_routes_and_the_disclosure() {
        let screen = drawn(&state_with_chain(None));
        assert!(screen.contains("Chain: active"), "{screen}");
        assert!(
            screen.contains("You → 203.0.113.10:443 → 198.51.100.7:8443 → destination"),
            "{screen}"
        );
        assert!(
            !screen.contains("Tokyo → "),
            "the map names endpoints, not node names: {screen}"
        );
        assert!(
            screen.contains("The remote server sees the primary's IP, not yours."),
            "{screen}"
        );
    }

    /// A Primary in **another group** still resolves — the report this cache exists for.
    ///
    /// The map printed `unknown` for a WARP-group Primary while the user was looking at a subscription
    /// group, because the catalogue holds one group's rows and a WARP node lives in its own
    /// (`ADR-0112`). The fixture empties the catalogue and leaves the Primary only in the session's
    /// `seen_endpoints`, which is exactly the state after a group switch.
    #[test]
    fn a_primary_from_another_group_is_resolved_rather_than_unknown() {
        let mut state = state_with_chain(None);
        let primary = state
            .runtime
            .chain
            .primary
            .expect("the fixture applies a chain");
        let endpoint = state
            .server_endpoint(primary)
            .expect("the fixture's primary is known");
        state.catalog = crate::state::UiCatalog::empty();
        assert!(
            state.catalog.row(primary).is_none(),
            "the Primary is no longer in the current group"
        );
        assert_eq!(
            state.server_endpoint(primary),
            Some(endpoint),
            "the session cache is what keeps the map honest"
        );
        let screen = drawn(&state);
        assert!(
            screen.contains("You → 203.0.113.10:443 → 198.51.100.7:8443 → destination"),
            "{screen}"
        );
        assert!(
            !screen.contains("unknown"),
            "a Primary this session has seen is never `unknown`: {screen}"
        );
    }

    /// An **AUX** in another group resolves too — the half a Primary-only fix leaves open.
    ///
    /// The maintainer's report came after a snapshot restore: `You → <primary> → unknown → destination`,
    /// while the connection was carrying traffic correctly. The Primary was named anyway because
    /// `traffic_connection` covers it; the AUX was not, because the only thing that knew it was a
    /// catalogue entry for a group this session had never opened. The fixture is that state exactly —
    /// the catalogue emptied and **both** memories cleared — and the second half is what
    /// `app::resolve_runtime_servers` does with the rows it read back.
    #[test]
    fn an_aux_from_another_group_is_resolved_rather_than_unknown() {
        let mut state = state_with_chain(None);
        let primary = state
            .runtime
            .chain
            .primary
            .expect("the fixture applies a chain");
        let aux = state.runtime.chain.members[0].server;
        let primary_row = state
            .catalog
            .row(primary)
            .cloned()
            .expect("the fixture's primary is catalogued");
        let aux_row = state
            .catalog
            .row(aux)
            .cloned()
            .expect("the fixture's aux is catalogued");

        state.catalog = crate::state::UiCatalog::empty();
        state.seen_endpoints.clear();
        state.seen_labels.clear();
        assert!(
            drawn(&state).contains("unknown"),
            "the hole is real before the read: {}",
            drawn(&state)
        );

        state.remember_endpoint(&primary_row);
        state.remember_endpoint(&aux_row);
        let screen = drawn(&state);
        assert!(
            screen.contains("You → 203.0.113.10:443 → 198.51.100.7:8443 → destination"),
            "{screen}"
        );
        assert!(
            !screen.contains("unknown"),
            "an AUX this session has resolved is never `unknown`: {screen}"
        );
    }

    /// An unread flow list says so, rather than claiming there are none.
    ///
    /// The read is issued off the render thread now, so the window draws before the answer exists. The
    /// distinction is the whole reason `live_flows` is an `Option`: with a slow clash controller it is
    /// a second, and `(none)` during it would be a claim the window has not earned (`ADR-0037`).
    #[test]
    fn an_unread_flow_list_says_so() {
        let screen = drawn(&state_with_chain(None));
        assert!(screen.contains("Live sing-box flows"), "{screen}");
        assert!(screen.contains("reading…"), "{screen}");
    }

    /// An exit list that was read and is **empty** is not announced.
    ///
    /// This is the maintainer's first item, and the screenshot is the argument: `(no exits)` sat in the
    /// middle of a window on a machine that does not use zapret at all — a claim about a subsystem
    /// nobody asked about, between two sections that do have content. "Nothing to show" needs no
    /// announcement; "nothing was read" does, and that branch is asserted beside it.
    #[test]
    fn an_empty_exit_list_is_silent_but_an_unread_one_is_not() {
        let mut state = state_with_chain(None);
        state.zapret_exits = Some(neko_control::ZapretExitStatus {
            runtime: Some("docker".to_owned()),
            daemon: true,
            image: "ghcr.io/example/exit".to_owned(),
            image_present: true,
            exits: Vec::new(),
            guidance: None,
        });
        let screen = drawn(&state);
        assert!(
            !screen.contains("(no exits)"),
            "an empty list is not announced: {screen}"
        );

        // The `None` state — nothing has read the exits — still says so, because that one is a fact the
        // window owes the user rather than noise.
        let unread = drawn(&state_with_chain(None));
        assert!(unread.contains("(exits not read"), "{unread}");
    }

    /// A list taller than the window is reachable, and the hint stays pinned while it moves.
    ///
    /// The maintainer's third item: the flow list is unbounded and the modal is not, so without an
    /// offset the rows past the bottom edge could not be read at all. `u16::MAX` is what `End` stores,
    /// so asserting it also pins the **clamp** — the offset has to land on the last page rather than
    /// running off the end.
    #[test]
    fn a_long_flow_list_scrolls_and_keeps_its_hint() {
        let mut state = state_with_chain(None);
        state.live_flows = Some((0..80).map(flow).collect());
        let hint = "r refresh · ↑↓ scroll · Esc close";

        let top = drawn_with_scroll(&state, 0);
        assert!(top.contains("host0.example"), "{top}");
        assert!(
            !top.contains("host79.example"),
            "the tail is below the fold"
        );
        assert!(top.contains(hint), "the hint is pinned: {top}");

        let bottom = drawn_with_scroll(&state, u16::MAX);
        assert!(
            bottom.contains("host79.example"),
            "the clamp lands on the last page: {bottom}"
        );
        assert!(bottom.contains(hint), "the hint is pinned: {bottom}");
        assert_ne!(top, bottom, "scrolling moved the window");
    }

    /// No chain, no map: the window must not show an empty box claiming a mode the user has not
    /// asked for (`ADR-0037`).
    #[test]
    fn no_chain_draws_no_map() {
        let screen = drawn(&state_with_chain(Some(ChainSnapshot::default())));
        assert!(!screen.contains("Chain map:"), "{screen}");
        assert!(!screen.contains("Chain:"), "{screen}");
    }

    /// A plan with no Primary yet says so, and does not draw a route it does not have.
    #[test]
    fn a_waiting_chain_says_so() {
        let screen = drawn(&state_with_chain(Some(ChainSnapshot {
            intent: true,
            ..ChainSnapshot::default()
        })));
        assert!(screen.contains("Chain: waiting for a primary"), "{screen}");
        assert!(!screen.contains("destination"), "{screen}");
    }
}

/// The chain intercepts' render arm (handbook §7.5 M-4…M-10), asserted on a rendered buffer.
///
/// The view-model's own tests pin what an intercept *says*; this pins that the modal **draws** it,
/// and — the part no value-level test can see — that the two shapes are drawn differently. A
/// confirmation names the verb `Enter` will perform; a refusal offers no verb at all, because a button
/// that looked like a retry would promise something the interface cannot do.
#[cfg(test)]
mod chain_intercept_render_tests {
    use super::render;
    use crate::chain_view::ChainIntercept;
    use crate::state::{ModalState, test_state};
    use ratatui::{Terminal, backend::TestBackend};

    const WIDTH: u16 = 120;
    const HEIGHT: u16 = 40;

    fn drawn(intercept: ChainIntercept) -> String {
        let mut state = test_state();
        state.modal = Some(ModalState::ChainIntercept(intercept));
        let mut terminal = Terminal::new(TestBackend::new(WIDTH, HEIGHT)).expect("a test terminal");
        terminal
            .draw(|frame| render(frame, &mut state, None))
            .expect("draw the modal");
        let buffer = terminal.backend().buffer();
        (0..HEIGHT)
            .map(|y| {
                (0..WIDTH)
                    .filter_map(|x| buffer.cell((x, y)).map(|cell| cell.symbol().to_owned()))
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// M-4 draws both names and the verb its confirmation performs.
    #[test]
    fn the_switch_prompt_draws_both_names_and_its_verb() {
        let screen = drawn(ChainIntercept::SwitchPrimary {
            id: neko_domain::ServerId::new(),
            from: "Tokyo".to_owned(),
            to: "Oslo".to_owned(),
            quic_over_quic: false,
        });
        assert!(screen.contains("Switch the primary?"), "{screen}");
        assert!(screen.contains("\"Tokyo\""), "{screen}");
        assert!(screen.contains("\"Oslo\""), "{screen}");
        assert!(screen.contains("switch"), "{screen}");
    }

    /// M-5 and M-7 are refusals: they draw no verb and offer no confirmation, only the way out. The
    /// distinction is the `R8` split made visible.
    #[test]
    fn the_refusals_draw_no_verb() {
        let needs_primary = drawn(ChainIntercept::AuxNeedsPrimary);
        assert!(
            needs_primary.contains("Connect a primary first"),
            "{needs_primary}"
        );
        assert!(needs_primary.contains("close"), "{needs_primary}");
        assert!(!needs_primary.contains("Ctrl+S"), "{needs_primary}");

        let unsupported = drawn(ChainIntercept::Unsupported {
            reason: "this node cannot run through a chain".to_owned(),
        });
        assert!(
            unsupported.contains("This node cannot go through a chain"),
            "{unsupported}"
        );
        assert!(
            unsupported.contains("this node cannot run through a chain"),
            "the daemon's own sentence is drawn: {unsupported}"
        );
        assert!(!unsupported.contains("Ctrl+S"), "{unsupported}");
    }

    /// M-6 and M-10 are warnings: each draws its verb, and M-6 says plainly that zapret bypasses the
    /// chain, which is the fact the user has to have before the tier comes up.
    #[test]
    fn the_warnings_draw_their_verbs() {
        let zapret = drawn(ChainIntercept::ZapretBypasses);
        assert!(zapret.contains("Zapret runs directly"), "{zapret}");
        assert!(zapret.contains("bypassing the chain"), "{zapret}");
        assert!(zapret.contains("connect directly"), "{zapret}");

        let quic = drawn(ChainIntercept::QuicInChain {
            id: neko_domain::ServerId::new(),
            port: Some(2081),
        });
        assert!(quic.contains("QUIC through a chain"), "{quic}");
        assert!(quic.contains("Connect it anyway?"), "{quic}");
        assert!(quic.contains("connect"), "{quic}");
    }

    /// M-8 draws the row it will disconnect and the verb its confirmation performs — and the delete
    /// route draws the other title and the other verb, so the two acts cannot be confused by a user
    /// who only reads the last line.
    #[test]
    fn the_disconnect_prompt_draws_the_row_and_its_verb() {
        let screen = drawn(ChainIntercept::DisconnectPrimary {
            id: neko_domain::ServerId::new(),
            name: "Tokyo".to_owned(),
            and_delete: false,
        });
        assert!(screen.contains("Disconnect the primary?"), "{screen}");
        assert!(screen.contains("\"Tokyo\""), "{screen}");
        assert!(screen.contains("disconnect"), "{screen}");
        assert!(!screen.contains("Delete"), "M-8 is not a delete: {screen}");

        let screen = drawn(ChainIntercept::DisconnectPrimary {
            id: neko_domain::ServerId::new(),
            name: "Tokyo".to_owned(),
            and_delete: true,
        });
        assert!(screen.contains("Delete the primary?"), "{screen}");
        assert!(screen.contains("delete"), "{screen}");
    }

    /// M-9 is a refusal, so it draws the daemon's sentence and **no** verb: a button that looked like
    /// a retry would promise a connect the daemon has just refused. The same shape M-5 and M-7 have.
    #[test]
    fn m9_draws_the_daemons_sentence_and_no_verb() {
        let reason = "A chain of one server gives no benefit.";
        let screen = drawn(ChainIntercept::AuxIsPrimary {
            reason: reason.to_owned(),
        });
        assert!(screen.contains("This server is the primary"), "{screen}");
        assert!(
            screen.contains(reason),
            "the daemon's sentence is drawn: {screen}"
        );
        assert!(screen.contains("close"), "{screen}");
        assert!(!screen.contains("Ctrl+S"), "{screen}");
    }
}

/// The Share-over-LAN modal on a rendered buffer (`nekotui-lan-share-implementation-handbook-v1.md`
/// §9.5, §9.6).
///
/// The three sizes are the ones the handbook names, and the two claims they pin are the ones a value
/// test cannot see: **the code is dropped before the address is**, and the terminal-too-short sentence
/// appears exactly when it is. A test that only checked the text of `ready_lines` would pass on a modal
/// that drew a code over the address it was supposed to keep visible.
///
/// `HB` §9.5 says the exact numbers are fixed here ("Точные значения фиксируются `TestBackend`"), so the
/// assertions are the measured behaviour of this implementation rather than the estimate the handbook
/// wrote next to it; where the two disagreed, the measurement won and the report records the
/// difference.
#[cfg(test)]
mod share_render_tests {
    use super::render;
    use super::tests::with_slots;
    use crate::state::{ModalState, ShareState};
    use neko_platform::net::LanInterface;
    use ratatui::{Terminal, backend::TestBackend};

    /// A sampled interface, as `neko_platform::net::lan_addresses` would have returned one.
    fn address(name: &str, ip: &str) -> LanInterface {
        LanInterface {
            name: name.to_owned(),
            address: ip.parse().expect("a test address is a literal"),
            prefix_len: 24,
        }
    }

    /// The Ready screen: the primary is shared, one address was found, and the modal has selected it.
    ///
    /// Built on `with_slots` so the plan, the slots and the catalogue are the same objects the `m`
    /// window's tests use — the point being that "a shared connection" means one thing in this crate.
    fn ready_state() -> crate::state::UiState {
        let mut state = with_slots();
        let primary = state.runtime.applied.connections[0].server_id;
        state.runtime.applied.connections[0].share_lan = true;
        // The wildcard the runtime binds a shared listener on, which is what the URI's *port* comes
        // from: the address half is the sampled interface, never this.
        state.runtime.applied.connections[0].socks_addr =
            "0.0.0.0:2080".parse().expect("a literal address");
        state.modal = Some(ModalState::Share(ShareState {
            selected: Some(primary),
            addresses: vec![address("en0", "192.168.3.2")],
            ..ShareState::default()
        }));
        state
    }

    /// The Pick screen: nothing selected yet, two connections the runtime reports.
    fn pick_state() -> crate::state::UiState {
        let mut state = with_slots();
        state.modal = Some(ModalState::Share(ShareState {
            addresses: vec![address("en0", "192.168.3.2")],
            ..ShareState::default()
        }));
        state
    }

    /// The modal drawn at `width`×`height`, as one string of `height` lines.
    fn drawn(state: &mut crate::state::UiState, width: u16, height: u16) -> String {
        let mut terminal = Terminal::new(TestBackend::new(width, height)).expect("a test terminal");
        terminal
            .draw(|frame| render(frame, state, None))
            .expect("draw the modal");
        let buffer = terminal.backend().buffer();
        (0..height)
            .map(|y| {
                (0..width)
                    .filter_map(|x| buffer.cell((x, y)).map(|cell| cell.symbol().to_owned()))
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// Ready shows the URI, the interface and the key line, at the size the handbook recommends.
    ///
    /// The address is asserted as the **canonical string** rather than as three separate facts,
    /// because that string is the contract with the client the user is about to type it into (`D-09`)
    /// — a modal that showed the address and the port in two places would be the drift `share_uri`
    /// exists to prevent.
    #[test]
    fn the_ready_screen_shows_the_uri_the_interface_and_the_keys() {
        let mut state = ready_state();
        let screen = drawn(&mut state, 80, 30);
        assert!(
            screen.contains("socks://@192.168.3.2:2080#neko-2-2080"),
            "{screen}"
        );
        assert!(screen.contains("interface: en0 (192.168.3.2)"), "{screen}");
        assert!(screen.contains("address 1 of 1"), "{screen}");
        assert!(screen.contains("y copy address"), "{screen}");
        assert!(screen.contains("Esc back"), "{screen}");
    }

    /// The recommended size draws the code: 37 columns of half blocks, and no apology.
    #[test]
    fn the_recommended_terminal_draws_the_code() {
        let mut state = ready_state();
        let screen = drawn(&mut state, 80, 30);
        assert!(
            !screen.contains("Terminal too small"),
            "80x30 is the size the handbook recommends for this modal: {screen}"
        );
        assert!(
            screen.contains('█') || screen.contains('▀') || screen.contains('▄'),
            "a QR code is drawn from half blocks: {screen}"
        );
        let widest = screen
            .lines()
            .filter(|line| line.contains('█') || line.contains('▀') || line.contains('▄'))
            .map(|line| line.chars().count())
            .max()
            .unwrap_or(0);
        assert!(widest > 0, "the code is drawn somewhere: {screen}");
    }

    /// The key line survives a terminal that is exactly tall enough for the code.
    ///
    /// The regression this pins is an off-by-one the version bump exposed: the blank line before the
    /// hint was pushed unconditionally, so on a terminal where the address, the code and the keys
    /// filled the modal precisely the spacer took the last row and [`super::share::pin_keys`] — which
    /// can only pad while there is room — had nowhere to put the keys. The result was a screen with a
    /// QR code and no visible way out of it, which is worse than a screen with no hint: the hint is
    /// the first thing this modal is allowed to drop and the keys are the one thing it must not.
    #[test]
    fn the_key_line_survives_when_the_code_fills_the_modal() {
        let mut state = ready_state();
        let screen = drawn(&mut state, 80, 30);
        assert!(
            screen.contains('█') || screen.contains('▀') || screen.contains('▄'),
            "the code is drawn at 80x30: {screen}"
        );
        assert!(
            screen.contains("y copy address"),
            "the keys survive: {screen}"
        );
        assert!(screen.contains("Esc back"), "the keys survive: {screen}");
    }

    /// At the minimum terminal the code is dropped, the sentence says why, and the address survives.
    ///
    /// This is the ordering rule the handbook states as a product requirement ("The address is shown
    /// above") rather than a layout preference: the address is the one thing on this screen a user
    /// cannot get anywhere else in the interface.
    #[test]
    fn the_minimum_terminal_drops_the_code_and_keeps_the_address() {
        let mut state = ready_state();
        let screen = drawn(&mut state, 80, 24);
        assert!(
            screen.contains("Terminal too small for the QR code (needs 41×21)"),
            "{screen}"
        );
        assert!(
            screen.contains("socks://@192.168.3.2:2080#neko-2-2080"),
            "{screen}"
        );
        assert!(
            !screen.contains('█'),
            "the code is not drawn when the sentence is: {screen}"
        );
    }

    /// A taller terminal draws the code **and** more of the hint than a short one does.
    ///
    /// Asserted as a comparison rather than against a number: the hint's length is a property of the
    /// handbook's text, and a test that hardcoded "9 lines" would fail on a copy edit that was
    /// legitimate. What must hold is the monotonicity — more room, more hint.
    #[test]
    fn a_taller_terminal_shows_more_of_the_hint() {
        let mut short = ready_state();
        let mut tall = ready_state();
        let short_screen = drawn(&mut short, 120, 30);
        let tall_screen = drawn(&mut tall, 120, 45);
        let count = |screen: &str| screen.matches("•").count();
        assert!(
            count(&tall_screen) > count(&short_screen),
            "a taller terminal shows more bullets:\n--- 120x30 ---\n{short_screen}\n--- 120x45 ---\n{tall_screen}"
        );
        assert!(
            tall_screen.contains("How to use this address"),
            "{tall_screen}"
        );
    }

    /// The Pick screen lists both connections, marks the cursor and names the roles.
    ///
    /// The list is the runtime's own (`applied`), so the row a user sees is the row `Enter` acts on —
    /// and the role is printed because a Primary restart and an AUX restart cost different things
    /// (`HB` §3.9).
    #[test]
    fn the_pick_screen_lists_the_runtime_connections() {
        let mut state = pick_state();
        let screen = drawn(&mut state, 100, 24);
        assert!(screen.contains("Choose a connection to share"), "{screen}");
        assert!(screen.contains("PRIMARY"), "{screen}");
        assert!(screen.contains("AUX"), "{screen}");
        assert!(screen.contains("Enter share"), "{screen}");
        assert!(screen.contains("> "), "the cursor is marked: {screen}");
    }

    /// The Pick screen with nothing connected says what to do instead of showing an empty list.
    #[test]
    fn the_pick_screen_with_no_connections_says_so() {
        let mut state = crate::state::test_state();
        state.modal = Some(ModalState::Share(ShareState::default()));
        let screen = drawn(&mut state, 100, 24);
        assert!(
            screen.contains("Connect a server first, then share it."),
            "{screen}"
        );
    }

    /// The `m` window advertises `n share`, which is the only place the key is written down.
    ///
    /// `D-01` keeps the Share key out of the main footer, so this line is the whole of its
    /// discoverability. The regression it guards is the key existing in the handler and nowhere a user
    /// can read.
    #[test]
    fn the_connections_window_advertises_the_share_key() {
        let mut state = with_slots();
        state.modal = Some(ModalState::Connections {
            error: None,
            scroll: 0,
        });
        let screen = drawn(&mut state, 120, 40);
        assert!(screen.contains("n share"), "{screen}");
    }
}

/// The `?` screen scrolls.
///
/// The list of bindings is taller than the window on any ordinary terminal, and the modal swallows
/// every press — so before this the bottom of it was unreachable: the arrows did nothing and the last
/// contexts (Groups, Shuffle, Modal) could not be read at all. The three tests below hold the three
/// halves of the fix: the offset is stored, it reaches the last row, and it is clamped rather than
/// allowed past the end.
#[cfg(test)]
mod help_render_tests {
    use super::render;
    use crate::state::{ModalState, test_state};
    use ratatui::{Terminal, backend::TestBackend};

    const WIDTH: u16 = 120;
    const HEIGHT: u16 = 40;

    /// Draw the screen at `scroll` and answer the drawn text **and** the offset the draw stored.
    ///
    /// Both halves matter: the text is what the user reads, the offset is what the next `↓` acts on,
    /// and a render that scrolled the paragraph without writing the clamp back would let the stored
    /// value run away from the screen.
    fn drawn(scroll: u16) -> (String, u16) {
        let mut state = test_state();
        state.modal = Some(ModalState::Help { scroll });
        let mut terminal = Terminal::new(TestBackend::new(WIDTH, HEIGHT)).expect("a test terminal");
        terminal
            .draw(|frame| render(frame, &mut state, None))
            .expect("draw the help screen");
        let buffer = terminal.backend().buffer();
        let screen = (0..HEIGHT)
            .map(|y| {
                (0..WIDTH)
                    .filter_map(|x| buffer.cell((x, y)).map(|cell| cell.symbol().to_owned()))
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n");
        let Some(ModalState::Help { scroll }) = state.modal else {
            panic!("the help screen stays open");
        };
        (screen, scroll)
    }

    /// The first page: the first context, and the footer that says the list can be scrolled.
    ///
    /// The hint is asserted here because it is the whole of the discoverability: a screen that scrolls
    /// but never says so is a screen whose bottom is still, in practice, unreachable.
    #[test]
    fn the_first_page_starts_at_the_top_and_advertises_the_arrows() {
        let (screen, offset) = drawn(0);
        assert_eq!(offset, 0, "nothing to clamp at the top");
        assert!(screen.contains("Global"), "the first context: {screen}");
        assert!(screen.contains("↑↓ / jk scroll"), "{screen}");
        assert!(screen.contains("Esc close"), "{screen}");
    }

    /// `End` stores `u16::MAX` and the draw lands it on the **last** page: the final row of the
    /// registry is on screen and the first context has scrolled away.
    #[test]
    fn the_sentinel_lands_on_the_last_page() {
        let (screen, offset) = drawn(u16::MAX);
        assert!(offset > 0, "the list is taller than the window: {offset}");
        assert!(
            screen.contains("modal back"),
            "the last row of the registry is reachable: {screen}"
        );
        assert!(
            !screen.contains("Global"),
            "the first context has scrolled off: {screen}"
        );
        assert!(
            screen.contains("↑↓ / jk scroll"),
            "the hint is pinned, not scrolled away: {screen}"
        );
    }

    /// The clamp is idempotent: drawing at the offset the previous draw stored stores the same value.
    ///
    /// This is what makes `End` safe to implement as a sentinel. A render that only scrolled the
    /// paragraph and left the stored value alone would fail here on the second draw.
    #[test]
    fn the_offset_is_clamped_and_the_clamp_is_stable() {
        let (_, first) = drawn(u16::MAX);
        let (_, second) = drawn(first);
        assert_eq!(first, second, "the clamp settles instead of drifting");
        let (_, down) = drawn(second.saturating_add(1));
        assert_eq!(down, second, "and one more row past the end stays put");
    }
}

/// The windows here make promises in their text, and a promise is worth a test.
#[cfg(test)]
mod window_render_tests {
    use super::render;
    use crate::state::{ModalState, test_state};
    use neko_domain::ServerId;
    use ratatui::{Terminal, backend::TestBackend};

    fn drawn(modal: ModalState) -> String {
        let mut state = test_state();
        state.modal = Some(modal);
        let mut terminal = Terminal::new(TestBackend::new(120, 20)).expect("a test terminal");
        terminal
            .draw(|frame| render(frame, &mut state, None))
            .expect("draw");
        let buffer = terminal.backend().buffer();
        (0..20)
            .map(|y| {
                (0..120)
                    .filter_map(|x| buffer.cell((x, y)).map(|cell| cell.symbol().to_owned()))
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn drawn_title(amnezia_conf: Option<String>) -> String {
        drawn(ModalState::ServerDetails {
            server_id: ServerId::new(),
            title: "one".to_owned(),
            body: "body".to_owned(),
            canonical_uri: None,
            amnezia_conf,
        })
    }

    /// `C copy .conf` is a promise: it appears only when the node has a `.conf`, and a `Wg` row
    /// therefore shows one more key than a VLESS row (ADR-0206).
    #[test]
    fn the_conf_key_is_shown_only_when_there_is_something_to_copy() {
        let plain = drawn_title(None);
        assert!(plain.contains("Y copy URI"), "{plain}");
        assert!(!plain.contains("C copy .conf"), "{plain}");

        let exportable = drawn_title(Some("[Interface]\n".into()));
        assert!(exportable.contains("C copy .conf"), "{exportable}");
    }

    /// A preview with no valid entry is not something to apply, and "Invalid: 1" must come with the
    /// importer's reason: it is the difference between a broken file and a server installation.
    #[test]
    fn a_rejected_entry_states_its_reason_and_the_footer_does_not_promise_an_apply() {
        let text = drawn(ModalState::ImportPreview {
            token: "token".to_owned(),
            format: "Amnezia".to_owned(),
            valid: 0,
            invalid: 1,
            duplicates: 0,
            warnings: Vec::new(),
            invalid_reasons: vec![
                "the Amnezia export carries no client configuration (`last_config`) in any container: \
                 containers are amnezia-awg2, amnezia-xray. It is a server installation profile — \
                 server settings and SSH host/login, with no WireGuard private key, peer key or \
                 address and no Xray UUID — so nothing in it can authenticate a client. Export the \
                 connection from a client that already connects to this server and import that file."
                    .to_owned(),
            ],
        });
        assert!(text.contains("Invalid: 1"), "{text}");
        assert!(text.contains("no client configuration"), "{text}");
        assert!(text.contains("server installation"), "{text}");
        assert!(text.contains("Nothing to import"), "{text}");
        assert!(!text.contains("Enter applies atomically"), "{text}");
    }
}

/// The `P` window's red-name rule (`ADR-0247`).
#[cfg(test)]
mod router_row_tests {
    use super::profile_manager_rows;
    use crate::state::test_state;
    use crate::theme;
    use neko_domain::{Profile, ProfileId, RuleId, SplitRule};

    fn router() -> Profile {
        Profile {
            id: ProfileId::new(),
            name: "office".into(),
            selected_group_id: None,
            selected_server_id: None,
            ports: vec![2080],
            active: true,
        }
    }

    fn rule(profile_id: ProfileId, target_port: u16) -> SplitRule {
        SplitRule {
            id: RuleId::new(),
            profile_id,
            value: "yandex.ru".into(),
            negate: false,
            enabled: true,
            sort_order: 0,
            target_port,
        }
    }

    /// Row `0` is the fixed `Off` entry; the router under test is row `1`, and its name is padded to
    /// the column width.
    fn name_span(rows: &[super::GroupRow]) -> &ratatui::text::Span<'static> {
        rows[1]
            .spans
            .iter()
            .find(|span| span.content.trim() == "office")
            .expect("the name span")
    }

    /// `ADR-0247`: `Off` is row `0`, always present, and parking the router moves the `*` to it.
    #[test]
    fn the_off_row_is_first_and_takes_the_star_while_parked() {
        let mut state = test_state();
        state.profiles = vec![router()];
        let rows = profile_manager_rows(&state, 0);
        assert!(rows[0].contains("Off"), "{}", rows[0]);
        assert!(
            rows[0].contains("no shuffling is applied"),
            "the row says what it means on its right: {}",
            rows[0]
        );
        assert!(rows[1].starts_with('*'), "{}", rows[1]);

        state.status.routing_off = true;
        let rows = profile_manager_rows(&state, 0);
        assert!(rows[0].starts_with('*'), "{}", rows[0]);
        assert!(
            !rows[1].starts_with('*'),
            "the selection falls off the routers: {}",
            rows[1]
        );
    }

    /// `Off` is a row of the same table, not a caption above it: the number column and the name
    /// column line up with the stored rows (`ADR-0247`).
    #[test]
    fn the_off_row_lines_up_with_the_stored_rows() {
        let mut state = test_state();
        state.profiles = vec![router()];
        let rows = profile_manager_rows(&state, 0);
        assert_eq!(
            rows[0].text.find("0. "),
            rows[1].text.find("1. "),
            "the number column is the stored rows' column:\n{}\n{}",
            rows[0].text,
            rows[1].text
        );
        assert_eq!(
            rows[0].text.find("Off"),
            rows[1].text.find("office"),
            "the names start in one column:\n{}\n{}",
            rows[0].text,
            rows[1].text
        );
    }

    /// The stored row says how many inbound ports it shuffles and how many rules it holds.
    #[test]
    fn a_router_row_names_its_inbound_and_shuffle_count() {
        let mut state = test_state();
        let profile = router();
        state.profile_rules.insert(
            profile.id,
            vec![rule(profile.id, 2081), rule(profile.id, 2082)],
        );
        state.profiles = vec![profile];
        let rows = profile_manager_rows(&state, 1);
        assert!(rows[1].contains("1 inbound"), "{}", rows[1]);
        assert!(rows[1].contains("2 rules"), "{}", rows[1]);
        assert!(
            !rows[1].contains("node") && !rows[1].contains("direct"),
            "there is no default target: {}",
            rows[1]
        );
    }

    /// A target nothing is listening on paints the active router's name red; the row keeps saying
    /// which port is missing.
    #[test]
    fn an_active_router_with_a_missing_target_is_red() {
        let mut state = test_state();
        let profile = router();
        state.profiles = vec![profile.clone()];
        state.runtime.applied.status = neko_domain::RuntimeStatus::Running;
        state.runtime.applied.connections = vec![neko_domain::AppliedConnection {
            server_id: neko_domain::ServerId::new(),
            socks_addr: "127.0.0.1:2080".parse().expect("addr"),
            primary: true,
            share_lan: false,
        }];
        state
            .profile_rules
            .insert(profile.id, vec![rule(profile.id, 2082)]);
        let rows = profile_manager_rows(&state, 1);
        assert_eq!(name_span(&rows).style.fg, Some(theme::RED), "{}", rows[1]);
        assert!(rows[1].contains("missing :2082"), "{}", rows[1]);

        // The same router with the target listening is the ordinary active colour.
        state
            .runtime
            .applied
            .connections
            .push(neko_domain::AppliedConnection {
                server_id: neko_domain::ServerId::new(),
                socks_addr: "127.0.0.1:2082".parse().expect("addr"),
                primary: false,
                share_lan: false,
            });
        let rows = profile_manager_rows(&state, 1);
        assert_eq!(name_span(&rows).style.fg, Some(theme::GREEN));
        assert!(!rows[1].contains("missing"));
    }
}

/// The router settings screen, asserted on a rendered buffer (`ADR-0247`).
#[cfg(test)]
mod router_modal_render_tests {
    use super::render;
    use crate::state::{ModalState, test_state};
    use neko_domain::{ProfileId, RuleId, SplitRule};
    use ratatui::{Terminal, backend::TestBackend};

    const WIDTH: u16 = 100;
    const HEIGHT: u16 = 40;

    fn screen(state: &mut crate::state::UiState) -> String {
        let mut terminal = Terminal::new(TestBackend::new(WIDTH, HEIGHT)).expect("a test terminal");
        terminal
            .draw(|frame| render(frame, state, None))
            .expect("draw the router settings");
        let buffer = terminal.backend().buffer();
        (0..HEIGHT)
            .map(|y| {
                (0..WIDTH)
                    .map(|x| buffer.cell((x, y)).map_or(" ", |cell| cell.symbol()))
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn rule(profile_id: ProfileId, value: &str, negate: bool, target_port: u16) -> SplitRule {
        SplitRule {
            id: RuleId::new(),
            profile_id,
            value: value.into(),
            negate,
            enabled: true,
            sort_order: 0,
            target_port,
        }
    }

    /// The inbound half is entered, not guessed: its title says what the keys do, and the shuffle
    /// table keeps standing beside it (`ADR-0247`).
    #[test]
    fn the_entered_port_section_says_how_to_toggle_and_the_rules_stay_visible() {
        let mut state = test_state();
        let profile_id = ProfileId::new();
        state.modal = Some(ModalState::ProfileEdit {
            profile_id: Some(profile_id),
            name: "office".into(),
            candidates: vec![2080, 2081],
            served: vec![2080],
            ports_index: 0,
            rules: Vec::new(),
            rules_index: 0,
            section: 1,
            field: 1,
            scroll: 0,
            error: None,
        });
        let screen = screen(&mut state);
        for needle in [
            "Inbound ports · Space in/out · Esc back",
            "[x] :2080",
            "[ ] :2081",
            "Shuffle rules · first match wins",
            "no match →",
        ] {
            assert!(
                screen.contains(needle),
                "{needle:?} missing from:\n{screen}"
            );
        }
    }

    #[test]
    fn the_settings_screen_shows_the_form_and_the_shuffle_table() {
        let mut state = test_state();
        let profile_id = ProfileId::new();
        state.modal = Some(ModalState::ProfileEdit {
            profile_id: Some(profile_id),
            name: "office".into(),
            candidates: vec![2080, 2081],
            served: vec![2080],
            ports_index: 1,
            rules: vec![rule(profile_id, "yandex.ru", true, 2081)],
            rules_index: 0,
            section: 2,
            field: 2,
            scroll: 0,
            error: None,
        });
        let screen = screen(&mut state);
        for needle in [
            "Router shuffling · settings",
            "Name",
            "office",
            "Inbound ports",
            "1 of 2",
            "Shuffle rules",
            "domain pattern",
            "yandex.ru",
            "not",
            ":2081",
            "no match →",
            "Ctrl+Enter",
            "Enter to choose",
            "Enter to edit",
        ] {
            assert!(
                screen.contains(needle),
                "{needle:?} missing from:\n{screen}"
            );
        }
        for gone in ["Default", "otherwise", "Mode"] {
            assert!(
                !screen.contains(gone),
                "{gone:?} belongs to the removed model:\n{screen}"
            );
        }
    }

    /// A target equal to an inbound port is a normal rule — it moves the other inbounds — and only
    /// a target nothing listens on says `! missing` (`ADR-0247`).
    #[test]
    fn an_inbound_target_is_ordinary_and_a_missing_target_is_marked() {
        let mut state = test_state();
        let profile_id = ProfileId::new();
        state.runtime.applied.status = neko_domain::RuntimeStatus::Running;
        state.runtime.applied.connections = vec![neko_domain::AppliedConnection {
            server_id: neko_domain::ServerId::new(),
            socks_addr: "127.0.0.1:2080".parse().expect("addr"),
            primary: true,
            share_lan: false,
        }];
        state.modal = Some(ModalState::ProfileEdit {
            profile_id: Some(profile_id),
            name: "office".into(),
            candidates: vec![2080, 2081],
            served: vec![2080],
            ports_index: 0,
            rules: vec![
                rule(profile_id, "self.ru", false, 2080),
                rule(profile_id, "gone.ru", true, 2082),
            ],
            rules_index: 0,
            section: 2,
            field: 2,
            scroll: 0,
            error: None,
        });
        let screen = screen(&mut state);
        assert!(
            !screen.contains("no change"),
            "an inbound target is a real redirect, not a no-op: {screen}"
        );
        assert!(screen.contains(":2080"), "{screen}");
        assert!(screen.contains("! missing"), "{screen}");
    }
}
