//! The `m` window: live connections and the runtime/backend info screen.
//!
//! One family of `ModalState` arms, moved out of `modal::render` in iteration 100 (analysis stage
//! 2d). Shared geometry and helpers come from the parent module; the body of each arm is unchanged.

use super::super::{
    Constraint, Layout, Margin, Paragraph, Wrap, connection_rows, exit_capture_reason, indent,
    router_note, section, wrapped_line_count, zapret_exit_rows,
};
use crate::state::{ModalState, UiState};
use ratatui::{Frame, layout::Rect, widgets::Block};

pub(crate) fn render(
    frame: &mut Frame,
    state: &UiState,
    modal: &ModalState,
    area: Rect,
    block: Block,
    clamped_scroll: &mut Option<u16>,
) {
    match modal {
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
            let chain_block =
                crate::chain_view::ChainMap::of(&state.runtime, &|id| state.server_endpoint(id))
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
            let error_block = error.as_deref().map_or(String::new(), |value| {
                section(&format!("Controller: {value}"))
            });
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
            let footer_height =
                wrapped_line_count(hint, inner.width).min(inner.height.saturating_sub(1).max(1));
            let chunks = Layout::vertical([Constraint::Min(1), Constraint::Length(footer_height)])
                .split(inner);
            let view = chunks[0];
            // The offset is clamped **here** and written back after the match: the render is the only
            // place that knows the view height, and a stored offset left beyond the end would make the
            // first few `↑` presses look dead the moment the flow list shrank.
            let total = wrapped_line_count(&body, view.width);
            let offset = (*scroll).min(total.saturating_sub(view.height));
            *clamped_scroll = Some(offset);
            frame.render_widget(block.title(" Active connections / live flows "), area);
            frame.render_widget(
                Paragraph::new(body)
                    .wrap(Wrap { trim: false })
                    .scroll((offset, 0)),
                view,
            );
            frame.render_widget(Paragraph::new(hint).wrap(Wrap { trim: false }), chunks[1]);
        }
        ModalState::Info { body } => frame.render_widget(
            Paragraph::new(body.as_str())
                .block(block.title(" Runtime / backend info "))
                .wrap(Wrap { trim: false }),
            area,
        ),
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
        _ => {}
    }
}
