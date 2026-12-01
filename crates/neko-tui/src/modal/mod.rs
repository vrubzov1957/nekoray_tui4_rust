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
mod render;
mod share;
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

/// The share of the terminal each modal may use, as `(width %, height %)`.
///
/// A table rather than a field on the state: the correct size is a property of the screen's content,
/// and the content is decided by the variant. `render` reads it once and draws one centred box.
#[allow(clippy::match_same_arms)] // grouping variants by the screen size they need is the point.
fn window_fraction(modal: &ModalState) -> (u16, u16) {
    match modal {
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
    ModalState::WarpAdd { .. } => (88, 80),
    // The router settings screen is a form, a port list and a live rule table; the table needs
    // the room, and the default 72 % cuts the footer (`ADR-0247`).
    ModalState::ProfileEdit { .. } => (88, 88),
    ModalState::ProfileManager { .. } => (78, 70),
    _ => (74, 72),
    }
}

/// One family's draw function: frame, state, the open modal, the area, the shared block, scroll.
type FamilyRender =
    fn(&mut Frame, &UiState, &ModalState, ratatui::layout::Rect, Block, &mut Option<u16>);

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
#[allow(clippy::match_same_arms)] // the dispatch table groups variants by family on purpose.
pub fn render(frame: &mut Frame, state: &mut UiState, share_pending: Option<ConnectOrigin>) {
    let Some(modal) = &state.modal else {
        return;
    };
    let (px, py) = window_fraction(modal);
    let area = centered(px, py, frame.area());
    frame.render_widget(Clear, area);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(Style::default().fg(theme::BLUE))
        .style(Style::default().bg(theme::MANTLE).fg(theme::TEXT));
    // Set by the arms whose content scrolls; consumed after the match, once the borrow of
    // `state.modal` this match holds has ended.
    let mut clamped_scroll: Option<u16> = None;
    if let ModalState::Share(share) = modal {
        share::render(frame, area, block, state, share, share_pending);
        return;
    }
    // One function per family; the table is the dispatch, so `render` stays a geometry reader.
    let family: FamilyRender = match modal {
        ModalState::Help { .. } => render::help::render,
        ModalState::AddServers { .. } => render::servers::render,
        ModalState::ServerDetails { .. } => render::servers::render,
        ModalState::EditServer { .. } => render::servers::render,
        ModalState::ConfirmDelete { .. } => render::servers::render,
        ModalState::NewGroup { .. } => render::groups::render,
        ModalState::EditGroup { .. } => render::groups::render,
        ModalState::GroupDeleteConfirm { .. } => render::groups::render,
        ModalState::GroupDeleteRefused { .. } => render::groups::render,
        ModalState::GroupClose { .. } => render::groups::render,
        ModalState::GroupManager { .. } => render::groups::render,
        ModalState::ProfileManager { .. } => render::profiles::render,
        ModalState::ProfileEdit { .. } => render::profiles::render,
        ModalState::SplitRuleEdit { .. } => render::profiles::render,
        ModalState::Connections { .. } => render::connections::render,
        ModalState::Info { .. } => render::connections::render,
        ModalState::WarpAdd { .. } => render::warp::render,
        ModalState::WarpNotice { .. } => render::warp::render,
        ModalState::ZapretAuxOnly { .. } => render::zapret::render,
        ModalState::ZapretEngineUnavailable { .. } => render::zapret::render,
        ModalState::ImportPreview { .. } => render::import::render,
        ModalState::ConfigImportConfirm { .. } => render::import::render,
        ModalState::LayerNoSnapshot => render::layer::render,
        ModalState::LayerSaveConfirm { .. } => render::layer::render,
        ModalState::LayerRestoreConfirm { .. } => render::layer::render,
        ModalState::LayerRefused { .. } => render::layer::render,
        ModalState::TunAuthorization { .. } => render::confirm::render,
        ModalState::BackendTransition { .. } => render::confirm::render,
        ModalState::ResetRuntimeConfirm { .. } => render::confirm::render,
        ModalState::Chain { .. } => render::confirm::render,
        ModalState::ChainIntercept { .. } => render::confirm::render,
        ModalState::DnsEnableConfirm => render::confirm::render,
        ModalState::QuitRuntime => render::confirm::render,
        ModalState::Error { .. } => render::confirm::render,
        ModalState::TunAuxConfirm { .. }
        | ModalState::TunAuxNeedsAux { .. }
        | ModalState::TunAuxZapret { .. }
        | ModalState::SystemProxyAuxConfirm { .. }
        | ModalState::SystemProxyAuxNeedsAux { .. }
        | ModalState::MegaWarning { .. }
        | ModalState::MegaConfirm { .. } => render::confirm::render,
        ModalState::Share(_) => unreachable!("handled above"),
    };
    family(frame, state, modal, area, block, &mut clamped_scroll);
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
mod tests;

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
mod group_modal_render_tests;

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
fn scan_dots(elapsed: std::time::Duration) -> &'static str {
    match (elapsed.as_millis() / 400) % 3 {
        0 => ".",
        1 => "..",
        _ => "...",
    }
}

/// The `a` modal's new **via** row and its inverted Create chip, asserted on a rendered buffer.
#[cfg(test)]
mod warp_add_render_tests;

/// The `m` window's chain map (handbook §7.4), asserted on a rendered buffer.
///
/// The map is drawn inside the connections window rather than in a window of its own, so the thing to
/// pin is that the block appears **there**, beside the flows, when a chain is applied — and that it
/// does not appear at all when there is none.
#[cfg(test)]
mod chain_map_render_tests;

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
mod share_render_tests;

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
