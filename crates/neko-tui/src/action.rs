#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Help,
    Quit,
    SwitchPanel,
    Up,
    Down,
    PageUp,
    PageDown,
    Home,
    End,
    SelectConnect,
    ToggleAux,
    ToggleAuxPinned(u8),
    ToggleLan,
    AddServers,
    Paste,
    Details,
    Edit,
    Delete,
    CopyServerUri,
    CopyGroupUris,
    ExportJson,
    ImportJson,
    Latency,
    LatencyAll,
    Speed,
    SpeedAll,
    Sort(u8),
    Dedupe,
    GlobalDedupe,
    DropUnavailable,
    Graph,
    SystemProxy,
    Tun,
    /// Tear down every plane at once — Primary, the AUX set, TUN and the zapret raw tier.
    ///
    /// This is the action plain `Enter` used to perform *as a side effect* in one case (a sole
    /// active Primary, which fell through to `stop_runtime`), and that side effect is exactly what
    /// made the most-pressed key in the interface destructive: the user asked to switch a server and
    /// lost the AUX servers, the TUN and the zapret plane with it. Reset is now its own key and it
    /// asks first.
    ResetRuntime,
    /// Toggle the zapret raw tier (the `z` control, §4 of `zapret-open-work.md`).
    Zapret,
    /// Toggle the DNS resolver (the `DoT/DoH` control, `dns-subsystem-decision-v1.md` §D7).
    ///
    /// Its own key (`shift+z`, not `z`) rather than a modifier on [`Self::Zapret`], because the two
    /// are different subsystems with different lifetimes: zapret is a second packet plane, the
    /// resolver is a local service the system resolver is pointed at. Sharing a key would mean the
    /// header could not show both at once, which is exactly what it has to do.
    Dns,
    /// The `w` key: show or hide the virtual `WARP` group (`ADR-0104`).
    ///
    /// It used to be `WarpToggle` — the emergency channel's on/off — and the meaning moved rather than
    /// a second key being added, because the two cannot both be `w`: a user who pressed it expecting
    /// the catalogue and got a tunnel would be reading the wrong subsystem's answer. The channel
    /// itself did not lose a key; it moved to `Enter` inside the group, where "connect" already meant
    /// "make this the Primary" and where the profile the channel would start is the one under the
    /// cursor (handbook §7.3 is unchanged).
    ///
    /// Gated with the subsystem (`ADR-0084`). An `Action` that nothing can produce and nothing can
    /// handle is worse than an absent one: the footer, the help screen and the modal hint line all
    /// read the registry, so a variant left in would advertise `w` in a build where pressing it does
    /// nothing.
    #[cfg(feature = "warp")]
    WarpGroup,
    /// The `W` key: the WARP window (handbook §14.4), a modal rather than a screen.
    #[cfg(feature = "warp")]
    WarpWindow,
    Service,
    Engine,
    Autostart,
    Info,
    Connections,
    PrevGroup,
    NextGroup,
    NewGroup,
    GroupManager,
    RefreshSubscription,
    RefreshAll,
    ProfileManager,
    Cancel,
    Submit,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HotkeyContext {
    Global,
    Servers,
    Runtime,
    Groups,
    Profiles,
    Modal,
}

#[derive(Debug, Clone, Copy)]
pub struct Binding {
    pub key: &'static str,
    pub label: &'static str,
    pub action: Action,
    pub context: HotkeyContext,
    pub footer: bool,
}

macro_rules! bind {
    ($key:literal, $label:literal, $action:expr, $context:expr, $footer:expr) => {
        Binding {
            key: $key,
            label: $label,
            action: $action,
            context: $context,
            footer: $footer,
        }
    };
}

/// Single declarative registry used by input documentation, help and footer rendering.
/// Tray hotkey is intentionally absent until tray scope is implemented (handbook §15.12).
pub const BINDINGS: &[Binding] = &[
    bind!("?", "help", Action::Help, HotkeyContext::Global, true),
    bind!("q", "quit", Action::Quit, HotkeyContext::Global, true),
    bind!(
        "Tab",
        "switch panel",
        Action::SwitchPanel,
        HotkeyContext::Global,
        true
    ),
    bind!(
        "↑↓/jk",
        "navigate",
        Action::Down,
        HotkeyContext::Servers,
        true
    ),
    bind!(
        "Enter",
        "select/connect",
        Action::SelectConnect,
        HotkeyContext::Servers,
        true
    ),
    // Both reset keys are in the footer, and that is not redundancy: `shift+enter` is the one the
    // user asked for and the one a terminal that speaks the modifier will report, while `\` is the
    // one that arrives everywhere (see the modifier note in `input.rs`). Showing only the first
    // would hide the binding from the terminals that need the second.
    bind!(
        "shift+enter",
        "reset all",
        Action::ResetRuntime,
        HotkeyContext::Runtime,
        true
    ),
    bind!(
        "\\",
        "reset all",
        Action::ResetRuntime,
        HotkeyContext::Runtime,
        true
    ),
    bind!("+", "AUX", Action::ToggleAux, HotkeyContext::Servers, true),
    bind!(
        "!…(",
        "fixed AUX",
        Action::ToggleAuxPinned(1),
        HotkeyContext::Servers,
        false
    ),
    bind!(
        "_",
        "LAN share",
        Action::ToggleLan,
        HotkeyContext::Servers,
        false
    ),
    bind!(
        "a",
        "add servers",
        Action::AddServers,
        HotkeyContext::Servers,
        true
    ),
    bind!(
        "p",
        "paste/import",
        Action::Paste,
        HotkeyContext::Servers,
        true
    ),
    bind!(
        "e",
        "details",
        Action::Details,
        HotkeyContext::Servers,
        true
    ),
    bind!(
        "v",
        "details",
        Action::Details,
        HotkeyContext::Servers,
        false
    ),
    bind!("D", "delete", Action::Delete, HotkeyContext::Servers, true),
    bind!(
        "y",
        "copy URI",
        Action::CopyServerUri,
        HotkeyContext::Servers,
        true
    ),
    bind!(
        "Y",
        "copy group",
        Action::CopyGroupUris,
        HotkeyContext::Servers,
        true
    ),
    bind!(
        "E",
        "export JSON",
        Action::ExportJson,
        HotkeyContext::Global,
        true
    ),
    bind!(
        "I",
        "import JSON",
        Action::ImportJson,
        HotkeyContext::Global,
        true
    ),
    bind!(
        "l",
        "latency",
        Action::Latency,
        HotkeyContext::Servers,
        true
    ),
    bind!(
        "L",
        "latency all",
        Action::LatencyAll,
        HotkeyContext::Servers,
        false
    ),
    bind!("s", "speed", Action::Speed, HotkeyContext::Servers, true),
    bind!(
        "S",
        "speed all",
        Action::SpeedAll,
        HotkeyContext::Servers,
        false
    ),
    bind!(
        "0",
        "original sort",
        Action::Sort(0),
        HotkeyContext::Servers,
        false
    ),
    bind!(
        "1",
        "name sort",
        Action::Sort(1),
        HotkeyContext::Servers,
        false
    ),
    bind!(
        "2",
        "latency sort",
        Action::Sort(2),
        HotkeyContext::Servers,
        false
    ),
    bind!(
        "3",
        "speed sort",
        Action::Sort(3),
        HotkeyContext::Servers,
        false
    ),
    bind!(
        "4",
        "traffic sort",
        Action::Sort(4),
        HotkeyContext::Servers,
        false
    ),
    bind!(
        "x",
        "dedupe group",
        Action::Dedupe,
        HotkeyContext::Servers,
        true
    ),
    bind!(
        "X",
        "dedupe all",
        Action::GlobalDedupe,
        HotkeyContext::Servers,
        false
    ),
    bind!(
        "u",
        "drop unavailable",
        Action::DropUnavailable,
        HotkeyContext::Servers,
        true
    ),
    bind!(
        "g",
        "graph off/primary/all",
        Action::Graph,
        HotkeyContext::Servers,
        true
    ),
    bind!(
        "o",
        "system proxy",
        Action::SystemProxy,
        HotkeyContext::Runtime,
        true
    ),
    bind!("t", "TUN", Action::Tun, HotkeyContext::Runtime, true),
    bind!(
        "z",
        "zapret raw tier",
        Action::Zapret,
        HotkeyContext::Runtime,
        true
    ),
    bind!(
        "Z",
        "dns resolver",
        Action::Dns,
        HotkeyContext::Runtime,
        true
    ),
    // `w`/`W` sit beside `z`/`Z` because they are the fourth and fifth subsystems the header shows:
    // zapret (a second packet plane), the resolver (a local service), and WARP (an emergency tunnel).
    // The Russian layout's `ц`/`Ц` map to them in `normalize_russian_layout`.
    //
    // The label names the *group*, not the channel, because that is what the key now does
    // (`ADR-0104`): the channel is `Enter` inside the group, and the footer is read by someone who has
    // not pressed `w` yet.
    //
    // They are **not** in the array above: `ADR-0084` gates them, and an attribute on an array
    // element is not something rustc accepts, so they live in [`WARP_BINDINGS`] and are joined by
    // [`bindings`]. Every reader of the registry goes through that function, which is what keeps
    // help, the footer and the modal hint line from disagreeing about whether `w` exists.
    bind!(
        "d",
        "install/remove service",
        Action::Service,
        HotkeyContext::Runtime,
        true
    ),
    bind!(
        "b",
        "switch engine",
        Action::Engine,
        HotkeyContext::Runtime,
        true
    ),
    bind!(
        "A",
        "autostart",
        Action::Autostart,
        HotkeyContext::Runtime,
        true
    ),
    bind!(
        "i",
        "runtime info",
        Action::Info,
        HotkeyContext::Runtime,
        true
    ),
    bind!(
        "m",
        "connections",
        Action::Connections,
        HotkeyContext::Runtime,
        true
    ),
    bind!(
        "[",
        "previous group",
        Action::PrevGroup,
        HotkeyContext::Groups,
        false
    ),
    bind!(
        "]",
        "next group",
        Action::NextGroup,
        HotkeyContext::Groups,
        false
    ),
    bind!(
        "N",
        "new group",
        Action::NewGroup,
        HotkeyContext::Groups,
        true
    ),
    bind!(
        "G",
        "groups",
        Action::GroupManager,
        HotkeyContext::Groups,
        true
    ),
    bind!(
        "U",
        "refresh group",
        Action::RefreshSubscription,
        HotkeyContext::Groups,
        false
    ),
    bind!(
        "R",
        "refresh all",
        Action::RefreshAll,
        HotkeyContext::Groups,
        true
    ),
    bind!(
        "P",
        "profiles",
        Action::ProfileManager,
        HotkeyContext::Profiles,
        true
    ),
    bind!(
        "Ctrl+S",
        "modal save",
        Action::Submit,
        HotkeyContext::Modal,
        false
    ),
    bind!(
        "Esc",
        "modal back",
        Action::Cancel,
        HotkeyContext::Modal,
        false
    ),
];

/// The two `w`/`W` registry entries, or nothing (`ADR-0084`).
///
/// A separate slice rather than two more elements of [`BINDINGS`] because an attribute on an array
/// element is not something rustc accepts — the only way for two entries to disappear from a literal
/// is for them to live in an item that can carry the `cfg`. The empty arm is not a stub: "this build
/// has no `w`" is exactly what an empty registry means, and [`bindings`] makes it indistinguishable
/// from the array simply never having had those two rows.
#[cfg(feature = "warp")]
const WARP_BINDINGS: &[Binding] = &[
    bind!(
        "w",
        "warp profiles",
        Action::WarpGroup,
        HotkeyContext::Runtime,
        true
    ),
    bind!(
        "W",
        "warp window",
        Action::WarpWindow,
        HotkeyContext::Runtime,
        true
    ),
];
#[cfg(not(feature = "warp"))]
const WARP_BINDINGS: &[Binding] = &[];

/// Every binding this build has, in registry order.
///
/// The single join point for [`BINDINGS`] and [`WARP_BINDINGS`], and therefore still the single
/// source for input documentation, the help screen, the footer and the modal hint line — the property
/// the registry had before the WARP half became conditional. A caller that reaches for [`BINDINGS`]
/// directly is a caller that will not see the gated half.
///
/// No `#[must_use]` here on purpose: the return type is an `Iterator`, which already carries the
/// attribute, and clippy's `double_must_use` is right that a second one says nothing new.
pub fn bindings() -> impl Iterator<Item = &'static Binding> {
    BINDINGS.iter().chain(WARP_BINDINGS.iter())
}
