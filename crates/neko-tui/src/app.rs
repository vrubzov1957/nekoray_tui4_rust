use crate::{
    action::Action,
    input::map_key,
    reducer::reduce_local,
    render,
    state::{ModalState, UiState},
};
use crossterm::{
    event::{self, Event as CEvent, KeyCode, KeyModifiers},
    execute,
    terminal::{EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode},
};
use neko_api::Client;
use neko_domain::{Event, GroupKind, SourceKind};
use ratatui::{Terminal, backend::CrosstermBackend};
use std::{io, time::Duration};
use tokio::sync::mpsc;

pub async fn run(client: Client) -> Result<(), neko_domain::PublicError> {
    let bootstrap = client.bootstrap().await?;
    let mut events = client.events().await?;
    let (tx, rx) = mpsc::channel(512);
    tokio::spawn(async move {
        while let Some(e) = events.recv().await {
            if tx.send(e).await.is_err() {
                break;
            }
        }
    });
    let handle = tokio::runtime::Handle::current();
    tokio::task::spawn_blocking(move || run_blocking(client, bootstrap, rx, handle))
        .await
        .map_err(|e| {
            neko_domain::PublicError::new(neko_domain::ErrorCode::Internal, "TUI task failed")
                .detail(e.to_string())
        })?
}

fn run_blocking(
    client: Client,
    bootstrap: neko_domain::BootstrapSnapshot,
    mut backend_rx: mpsc::Receiver<neko_domain::EventEnvelope>,
    rt: tokio::runtime::Handle,
) -> Result<(), neko_domain::PublicError> {
    let mut guard = TerminalGuard::enter()?;
    let mut state = UiState::from_bootstrap(bootstrap);
    let mut dirty = true;
    loop {
        while let Ok(env) = backend_rx.try_recv() {
            apply_backend_event(&mut state, env, &client, &rt);
            dirty = true;
        }
        if dirty {
            guard
                .terminal
                .draw(|f| render::draw(f, &mut state))
                .map_err(ioe)?;
            dirty = false;
        }
        if event::poll(Duration::from_millis(50)).map_err(ioe)? {
            match event::read().map_err(ioe)? {
                CEvent::Resize(_, _) => dirty = true,
                CEvent::Key(key) => {
                    if state.modal.is_some() {
                        if handle_modal_key(&client, &rt, &mut state, key)? {
                            dirty = true;
                            continue;
                        }
                    }
                    if let Some(action) = map_key(key) {
                        if action == Action::Quit {
                            break;
                        }
                        let viewport = usize::from(
                            guard
                                .terminal
                                .size()
                                .map_err(ioe)?
                                .height
                                .saturating_sub(12),
                        )
                        .max(1);
                        let needs_async = matches!(
                            action,
                            Action::SelectConnect
                                | Action::ToggleAux
                                | Action::ToggleAuxPinned(_)
                                | Action::ToggleLan
                                | Action::Paste
                                | Action::Details
                                | Action::Latency
                                | Action::PrevGroup
                                | Action::NextGroup
                                | Action::RefreshSubscription
                        );
                        reduce_local(&mut state, action, viewport);
                        if needs_async {
                            perform_action(&client, &rt, &mut state, action)?;
                        }
                        dirty = true;
                    }
                }
                _ => {}
            }
        }
    }
    Ok(())
}

fn perform_action(
    client: &Client,
    rt: &tokio::runtime::Handle,
    state: &mut UiState,
    action: Action,
) -> Result<(), neko_domain::PublicError> {
    match action {
        Action::SelectConnect => {
            let Some(id) = state.cursor_id else {
                return Ok(());
            };
            if state.selected_id != Some(id) {
                rt.block_on(client.select_server(id))?;
                state.selected_id = Some(id);
                state.flash = Some("selection saved; press Enter again to connect".into());
            } else {
                let active_primary = state
                    .runtime
                    .applied
                    .connections
                    .iter()
                    .any(|c| c.primary && c.server_id == id);
                state.runtime = if active_primary && state.runtime.applied.connections.len() == 1 {
                    rt.block_on(client.stop_runtime())?
                } else {
                    rt.block_on(client.connect_primary(id))?
                };
            }
        }
        Action::ToggleAux => {
            if let Some(id) = state.cursor_id {
                state.runtime = rt.block_on(client.toggle_aux(id, None))?;
            }
        }
        Action::ToggleAuxPinned(digit) => {
            if let Some(id) = state.cursor_id {
                let base = state
                    .runtime
                    .applied
                    .connections
                    .iter()
                    .find(|c| c.primary)
                    .map_or(2080, |c| c.socks_addr.port());
                let port = base.checked_add(u16::from(digit)).ok_or_else(|| {
                    neko_domain::PublicError::new(
                        neko_domain::ErrorCode::InvalidArgument,
                        "pinned AUX port overflow",
                    )
                })?;
                state.runtime = rt.block_on(client.toggle_aux(id, Some(port)))?;
            }
        }
        Action::ToggleLan => {
            if let Some(id) = state.cursor_id {
                state.runtime = rt.block_on(client.toggle_lan(id))?;
            }
        }
        Action::Paste => match neko_platform::clipboard::read_text() {
            Ok(text) => {
                let p = rt.block_on(client.preview_import(text, SourceKind::Clipboard, None))?;
                state.modal = Some(ModalState::ImportPreview {
                    token: p.token,
                    valid: p.servers.len(),
                    invalid: p.invalid.len(),
                    duplicates: p.duplicates_in_input,
                });
            }
            Err(e) => state.modal = Some(ModalState::Error { message: e.message }),
        },
        Action::Details => {
            if let Some(id) = state.cursor_id {
                let d = rt.block_on(client.server_details(id))?;
                state.modal = Some(ModalState::ServerDetails {
                    title: d.summary.name.to_string(),
                    body: format!(
                        "ID: {}\nProtocol: {}\nEndpoint: {}:{}\nTest: {:?}\nTraffic: ↑{} ↓{}\n\nNormalized spec (secrets redacted in Debug):\n{:#?}",
                        d.summary.id,
                        d.summary.protocol,
                        d.summary.address,
                        d.summary.port,
                        d.summary.test_status,
                        d.summary.traffic_up_total,
                        d.summary.traffic_down_total,
                        d.spec
                    ),
                });
            }
        }
        Action::Latency => {
            rt.block_on(client.latency_current())?;
            state.flash = Some("latency test completed for current catalog slice".into());
        }
        Action::PrevGroup => switch_group(client, rt, state, -1)?,
        Action::NextGroup => switch_group(client, rt, state, 1)?,
        Action::RefreshSubscription => {
            if let Some(id) = state.status.current_group_id {
                match rt.block_on(client.refresh_subscription(id)) {
                    Ok(()) => {
                        let c = rt.block_on(client.catalog(id))?;
                        state.cursor_id =
                            state
                                .catalog
                                .replace(c.revision, c.rows, state.sort, state.cursor_id);
                        state.flash = Some("subscription refreshed".into());
                    }
                    Err(e) => state.modal = Some(ModalState::Error { message: e.message }),
                }
            }
        }
        _ => {}
    }
    Ok(())
}
fn switch_group(
    client: &Client,
    rt: &tokio::runtime::Handle,
    state: &mut UiState,
    delta: isize,
) -> Result<(), neko_domain::PublicError> {
    let Some(i) = state.current_group_index() else {
        return Ok(());
    };
    if state.groups.is_empty() {
        return Ok(());
    }
    let next = i.saturating_add_signed(delta).min(state.groups.len() - 1);
    let id = state.groups[next].id;
    let c = rt.block_on(client.set_current_group(id))?;
    state.status.current_group_id = Some(id);
    state.status.current_group_revision = Some(c.revision);
    state.cursor_id = state
        .catalog
        .replace(c.revision, c.rows, state.sort, state.cursor_id);
    state.viewport_start = 0;
    Ok(())
}

fn handle_modal_key(
    client: &Client,
    rt: &tokio::runtime::Handle,
    state: &mut UiState,
    key: crossterm::event::KeyEvent,
) -> Result<bool, neko_domain::PublicError> {
    if map_key(key) == Some(Action::Quit) {
        return Ok(false);
    }
    let Some(mut modal) = state.modal.take() else {
        return Ok(false);
    };
    if key.code == KeyCode::Esc {
        return Ok(true);
    }
    let submit = key.modifiers.contains(KeyModifiers::CONTROL)
        && matches!(key.code, KeyCode::Enter | KeyCode::Char('s'));
    match &mut modal {
        ModalState::AddServers { input } => {
            if submit {
                let text = std::mem::take(input);
                let p = rt.block_on(client.preview_import(text, SourceKind::Manual, None))?;
                state.modal = Some(ModalState::ImportPreview {
                    token: p.token,
                    valid: p.servers.len(),
                    invalid: p.invalid.len(),
                    duplicates: p.duplicates_in_input,
                });
                return Ok(true);
            }
            edit_text(input, key);
            state.modal = Some(modal);
        }
        ModalState::NewGroup {
            name,
            subscription,
            url,
        } => {
            if submit {
                let kind = if *subscription {
                    GroupKind::Subscription
                } else {
                    GroupKind::Manual
                };
                let sub_url = (*subscription).then(|| url.clone());
                let group = rt.block_on(client.create_group(name.clone(), kind, sub_url))?;
                state.groups.push(group);
                return Ok(true);
            }
            if key.code == KeyCode::Tab {
                *subscription = !*subscription;
            } else if key.modifiers.contains(KeyModifiers::ALT) {
                edit_text(url, key)
            } else {
                edit_text(name, key)
            }
            state.modal = Some(modal);
        }
        ModalState::ImportPreview { token, .. } if key.code == KeyCode::Enter => {
            let Some(group) = state.status.current_group_id else {
                state.modal = Some(modal);
                return Ok(true);
            };
            let result =
                rt.block_on(client.apply_import(group, state.catalog.revision, token.clone()))?;
            let cat = rt.block_on(client.catalog(group))?;
            state.cursor_id =
                state
                    .catalog
                    .replace(cat.revision, cat.rows, state.sort, state.cursor_id);
            state.flash = Some(format!(
                "imported {}, duplicates {}, invalid {}",
                result.imported, result.duplicates, result.invalid
            ));
        }
        ModalState::ConfirmDelete if key.code == KeyCode::Enter => {
            let (Some(group), Some(server)) = (state.status.current_group_id, state.cursor_id)
            else {
                return Ok(true);
            };
            rt.block_on(client.delete_server(group, server, state.catalog.revision))?;
            let cat = rt.block_on(client.catalog(group))?;
            state.cursor_id =
                state
                    .catalog
                    .replace(cat.revision, cat.rows, state.sort, state.cursor_id);
            state.flash = Some("server deleted".into());
        }
        _ => {
            if key.code != KeyCode::Enter {
                state.modal = Some(modal);
            }
        }
    }
    Ok(true)
}
fn edit_text(value: &mut String, key: crossterm::event::KeyEvent) {
    match key.code {
        KeyCode::Char(c) if !key.modifiers.contains(KeyModifiers::CONTROL) => value.push(c),
        KeyCode::Backspace => {
            value.pop();
        }
        KeyCode::Enter => value.push('\n'),
        _ => {}
    }
}
fn apply_backend_event(
    state: &mut UiState,
    env: neko_domain::EventEnvelope,
    client: &Client,
    rt: &tokio::runtime::Handle,
) {
    match env.event {
        Event::RuntimeChanged { snapshot } => state.runtime = snapshot,
        Event::LogBatch { entries, .. } => {
            state.logs.extend(entries);
            if state.logs.len() > 5000 {
                let drain = state.logs.len() - 5000;
                state.logs.drain(..drain);
            }
        }
        Event::ServerPatched {
            id,
            update_rev,
            patch,
        } => {
            if let Some(&i) = state.catalog.by_id.get(&id) {
                let row = &mut state.catalog.summaries[i];
                if update_rev >= row.update_rev {
                    if let Some(v) = patch.test_status {
                        row.test_status = v;
                    }
                    if let Some(v) = patch.latency_ms {
                        row.latency_ms = v;
                    }
                    row.update_rev = update_rev;
                }
            }
        }
        Event::CatalogInvalidated { group_id, .. } => {
            if state.status.current_group_id == Some(group_id) {
                if let Ok(c) = rt.block_on(client.catalog(group_id)) {
                    state.cursor_id =
                        state
                            .catalog
                            .replace(c.revision, c.rows, state.sort, state.cursor_id);
                }
            }
        }
        Event::ProfilesChanged { .. } => {
            if let Ok(status) = rt.block_on(client.status()) {
                state.selected_id = status.selected_primary_server_id;
                state.status = status;
            }
        }
        Event::ResyncRequired { .. } => {
            if let Ok(b) = rt.block_on(client.bootstrap()) {
                *state = UiState::from_bootstrap(b);
            }
        }
        _ => {}
    }
}

struct TerminalGuard {
    terminal: Terminal<CrosstermBackend<io::Stdout>>,
}
impl TerminalGuard {
    fn enter() -> Result<Self, neko_domain::PublicError> {
        enable_raw_mode().map_err(ioe)?;
        let mut stdout = io::stdout();
        execute!(stdout, EnterAlternateScreen).map_err(ioe)?;
        let backend = CrosstermBackend::new(stdout);
        let terminal = Terminal::new(backend).map_err(ioe)?;
        Ok(Self { terminal })
    }
}
impl Drop for TerminalGuard {
    fn drop(&mut self) {
        let _ = disable_raw_mode();
        let _ = execute!(self.terminal.backend_mut(), LeaveAlternateScreen);
        let _ = self.terminal.show_cursor();
    }
}
fn ioe(e: io::Error) -> neko_domain::PublicError {
    neko_domain::PublicError::new(neko_domain::ErrorCode::IoError, "terminal operation failed")
        .detail(e.to_string())
}
