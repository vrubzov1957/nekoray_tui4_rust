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
    /// The `n` key: open the Share-over-LAN modal (`nekotui-lan-share-implementation-handbook-v1.md`
    /// `D-01`).
    ///
    /// A key of its own rather than a modifier on [`Self::ToggleLan`], because the two are different
    /// acts: `_` flips the flag for the row under the cursor and says nothing else, while this opens a
    /// window that names the address, the interface and a URI a device can be handed. The handbook
    /// fixes `n` — "network" — after rejecting `c` (reserved by `ADR-0136` and pinned by
    /// `chain_is_shift_c_in_both_layouts_and_plain_c_stays_free`), `h` (next to `Shift+H`, which
    /// changes the plan) and `r` (which is refresh inside the `m` window).
    ///
    /// It samples the machine's interfaces when it runs, so it is routed in `perform_action`, not in
    /// `reduce_local` — the same rule the `m` window follows (`R-05`).
    Share,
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
    /// Put the TUN on the **server under the cursor's AUX channel** instead of on the Primary
    /// (`ADR-0169`, `shift+t`).
    ///
    /// A separate action from [`Action::Tun`] because it carries a subject: `t` is a statement about
    /// the plane and needs no row, while this one is a statement about a row and has no meaning
    /// without one. The reducer resolves the row to a `ServerId` and asks the service, which is
    /// where "does this server have an AUX channel" is answered — the TUI cannot know, because the
    /// port is the coordinator's.
    TunAux,
    /// Point the machine's **system proxy** at the server under the cursor's AUX channel instead of
    /// at the Primary (`ADR-0200`, `shift+o`).
    ///
    /// The twin of [`Action::TunAux`] and separate from [`Action::SystemProxy`] for the same reason:
    /// `o` is a statement about the machine and needs no row, this one is a statement about a row and
    /// has no meaning without one. The reducer resolves the row to a `ServerId` and asks the service,
    /// which is where "does this server have an AUX channel" is answered.
    SystemProxyAux,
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
    /// Toggle the DNS resolver (the `DoH` control, `dns-subsystem-decision-v1.md` §D7).
    ///
    /// Its own key (`shift+h`, not `z`) rather than a modifier on [`Self::Zapret`], because the two
    /// are different subsystems with different lifetimes: zapret is a second packet plane, the
    /// resolver is a local service the system resolver is pointed at. Sharing a key would mean the
    /// header could not show both at once, which is exactly what it has to do.
    Dns,
    /// The `Shift+C` key: turn chain intent on or off (handbook §7.1, `CD-01`, `CD-16`).
    ///
    /// A key of its own rather than a modifier on [`Self::SelectConnect`], because chain is a **plan
    /// over** the runtime rather than a way of serving the current mode: the key has to work with no
    /// Primary connected (the mode then turns on as a plan, `S-A`), which is exactly the state in
    /// which `Enter` has nothing to connect.
    ///
    /// It raises a confirmation and nothing else — the transaction is the confirm handler's, and the
    /// body is composed from the snapshot by [`crate::chain_view::ChainPrompt`] — so it is a **local**
    /// action: it neither reads nor writes the backend, and it belongs in `reduce_local` beside the
    /// other modal-raising keys.
    ///
    /// There is no Cargo feature for chain (`CD-20`): the emergency switch is the `ChainSupport`
    /// table, and a key that disappeared with a build flag would be a second, undocumented switch.
    Chain,
    /// The `Shift+M` key: arm (or disarm) the **mega-chain management mode** on the AUX channel
    /// under the cursor (`ADR-0243`).
    ///
    /// A local action, because arming changes nothing: it records the channel the next `shift+<n>`
    /// will enter through and paints the footer's chip yellow. The **gesture** is the number, and it
    /// is routed in `perform_action` because it calls the backend.
    ///
    /// The key is `shift+m` rather than a mode of `m`: `m` opens the connection window, and the two
    /// are different subjects — one shows what is running, the other changes what will run. The
    /// Russian layout's `Ь` is the same physical key and reaches it through `normalize_russian_layout`.
    MegaChainControl,
    /// The `w` key: show or hide the `WARP` group (`ADR-0104`, `ADR-0112`).
    ///
    /// It used to be `WarpToggle` — the emergency channel's on/off — and the meaning moved rather than
    /// a second key being added, because the two cannot both be `w`: a user who pressed it expecting
    /// the catalogue and got a tunnel would be reading the wrong subsystem's answer.
    ///
    /// Since `ADR-0112` the group is an ordinary group with ordinary nodes, so there is no separate
    /// "connect the channel" key to lose: `Enter` connects the row under the cursor, `+`/`shift+<n>`
    /// put it on AUX, `l`/`s` test it — the same machinery every other group uses. The only thing
    /// `w` still owns is the hide.
    ///
    /// Gated with the subsystem (`ADR-0084`). An `Action` that nothing can produce and nothing can
    /// handle is worse than an absent one: the footer, the help screen and the modal hint line all
    /// read the registry, so a variant left in would advertise `w` in a build where pressing it does
    /// nothing.
    #[cfg(feature = "warp")]
    WarpGroup,
    Service,
    Engine,
    Autostart,
    Info,
    Connections,
    /// The `Shift+F` key: save the current runtime state as the snapshot (snapshot handbook §13.1).
    ///
    /// A key of its own rather than a modifier on a control, because the snapshot is a subject of its
    /// own: it is the one thing in the product that remembers a *whole* state, and the two keys that
    /// touch it are the pair a user reaches for together. `f` beside it restores.
    ///
    /// It calls the backend (a capture reads the runtime and the container tier), so it is routed in
    /// `perform_action`, not in `reduce_local`.
    LayerCapture,
    /// The `f` key: restore the saved snapshot, or say there is none (snapshot handbook §13.1).
    ///
    /// Routed through a preview first: what the restore would do is shown before it is confirmed,
    /// because it replaces every connection the user has.
    LayerRestore,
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
    Shuffle,
    Modal,
}

impl HotkeyContext {
    /// The heading the `?` window prints for a context.
    ///
    /// The `Debug` name is not a product name — `Shuffle` is one half of a sentence — so the
    /// feature's own title is spelled out here (`ADR-0247`).
    #[must_use]
    pub fn title(self) -> &'static str {
        match self {
            Self::Global => "Global",
            Self::Servers => "Servers",
            Self::Runtime => "Runtime",
            Self::Groups => "Groups",
            Self::Shuffle => "Router shuffling",
            Self::Modal => "Modal",
        }
    }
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
    // `m` takes the slot `\ reset all` used to hold. The footer is read left to right until the
    // terminal runs out of width, so its order **is** its priority: a window the user opens while
    // reading the screen belongs in the visible head, and an action that stops every plane does not.
    //
    // The label is `pipes`, which is the short name the maintainer asked for. The long form is the
    // window's own title ("Active connections / live flows"), and repeating it here would spend
    // eleven columns of the most contended row in the interface on a word the modal already says.
    // "Pipes" is the one word that covers what the window actually shows — the channels and exits
    // traffic leaves through — rather than only the flow list at its bottom.
    bind!(
        "m",
        "pipes",
        Action::Connections,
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
    // `n` is global and hidden from the main footer, like the other modal-opening keys whose hint
    // lives where the modal is reached from: the `m` window's own footer carries `n share`
    // (`modal/mod.rs`), and the help screen lists the row. `footer = false` is `D-01`'s explicit
    // choice, not an oversight — the main footer is the list of things a row acts on, and this one
    // opens a window.
    bind!(
        "n",
        "share over LAN",
        Action::Share,
        HotkeyContext::Global,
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
        "graph off/primary/aux/zapret/all",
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
    // `shift+o` — the system proxy's version of `shift+t` (`ADR-0200`). Both keys are about the
    // machine-wide dial, and both turn it **off** when it is already on; the uppercase form is what
    // says "on the row under the cursor" instead of "on the Primary". The Russian layout's `Щ`
    // reaches it through `normalize_russian_layout`, exactly as `Е` reaches `shift+t`.
    bind!(
        "shift+o",
        "system proxy on AUX",
        Action::SystemProxyAux,
        HotkeyContext::Runtime,
        true
    ),
    // `shift+t` — the same plane, a different **exit** (`ADR-0169`). `t` is about the plane ("TUN on
    // or off") and `shift+t` is about a row ("this server's AUX channel carries the TUN"), which is
    // why the second one asks first and the first one does not. The uppercase form is the shape
    // `shift+h` and `shift+c` already have, and the Russian layout's `Е` reaches it through
    // `normalize_russian_layout`, so the key survives a layout switch.
    bind!(
        "shift+t",
        "TUN on AUX",
        Action::TunAux,
        HotkeyContext::Runtime,
        true
    ),
    bind!(
        "z",
        "zapret raw tier",
        Action::Zapret,
        HotkeyContext::Runtime,
        true
    ),
    bind!(
        "shift+h",
        "dns resolver",
        Action::Dns,
        HotkeyContext::Runtime,
        true
    ),
    // Chain sits beside the other two mode controls (`z`/`H`) and is registered here rather than in a
    // gated slice because chain has no Cargo feature (`CD-20`). `shift+c` is the label the handbook
    // §7.1 fixes; the Russian layout's `С` reaches the same action through
    // `normalize_russian_layout`, exactly as `shift+h` reaches it through `Р`.
    bind!(
        "shift+c",
        "chain",
        Action::Chain,
        HotkeyContext::Runtime,
        true
    ),
    // `shift+m` arms the third-level management mode on the AUX channel under the cursor
    // (`ADR-0243`). A footer row because the mode is the only route to the third level: a user who
    // never sees the key would have no reason to suspect a chain can be two hops deep. The label is
    // short — the footer's own chip spells the armed state out at length — and `M` is the uppercase
    // form beside `m pipes`, which is the shape `shift+c`/`c`-family keys already have.
    bind!(
        "shift+m",
        "mega chain",
        Action::MegaChainControl,
        HotkeyContext::Runtime,
        true
    ),
    // Snapshot handbook §13.1: `Shift+F` saves and `f` restores, and the two sit beside each other
    // because they are one subject. The Russian layout's `А`/`а` reach them through
    // `normalize_russian_layout`, exactly as `shift+c` reaches chain through `С`.
    //
    // Only the **save** half is a footer row. The restore half's hint is the pinned button on the
    // second line (§13.2), which is where the handbook puts it — a footer row as well would be the
    // same key advertised twice on one screen. Both are in the registry, so the help screen lists
    // both.
    bind!(
        "F",
        "save snapshot",
        Action::LayerCapture,
        HotkeyContext::Runtime,
        true
    ),
    bind!(
        "f",
        "restore snapshot",
        Action::LayerRestore,
        HotkeyContext::Runtime,
        false
    ),
    // `w` sits beside `z`/`H` because it is the WARP group control alongside the DNS and Zapret
    // controls. The Russian layout's `ц` maps to it in `normalize_russian_layout`; uppercase `W` is
    // deliberately unbound because the obsolete profile catalogue window was removed (`ADR-0116`).
    //
    // The label names the *group*, not the channel (`ADR-0104`): the nodes are ordinary server rows,
    // and the footer is read by someone who has not pressed `w` yet.
    //
    // It is **not** in the array above: `ADR-0084` gates it, and an attribute on an array element is
    // not something rustc accepts, so it lives in [`WARP_BINDINGS`] and is joined by [`bindings`].
    // Every reader of the registry goes through that function, keeping help and the footer consistent.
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
        "shuffle",
        Action::ProfileManager,
        HotkeyContext::Shuffle,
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
    // The two reset keys, at the **tail** of the registry, where the footer's left-to-right fill
    // reaches them last (and, on a narrow terminal, not at all). `reset all` stops every plane after
    // a confirmation, so it is the least likely thing someone is hunting for while reading the
    // footer; `m pipes` now holds the visible slot it used to occupy.
    //
    // Both stay in the registry with `footer = true` rather than being deleted, and that is not
    // redundancy: `shift+enter` is the form the user asked for and the one a terminal that reports
    // the modifier will deliver, while `\` is the one that arrives everywhere (see the modifier note
    // in `input.rs`). Dropping either would hide the binding from the terminals that need it — and
    // from a user whose only route to `\` was the footer — so the demotion is one of **position**,
    // not of registration. `input.rs` asserts exactly that.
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
];

/// The WARP group's one `w` entry, or nothing (`ADR-0084`, `ADR-0116`).
///
/// A separate slice rather than an element of [`BINDINGS`] because an attribute on an array element
/// is not something rustc accepts — the one key disappears with the subsystem at the item boundary.
/// The empty arm is not a stub: "this build has no `w`" is exactly what an empty registry means, and
/// [`bindings`] makes it indistinguishable from the array simply never having had that row.
#[cfg(feature = "warp")]
const WARP_BINDINGS: &[Binding] = &[
    // The key reveals the ordinary node group; the `W` catalogue window is deliberately gone
    // (`ADR-0116`). Tunnel acquisition is the `a` modal inside this group.
    bind!(
        "w",
        "warp group",
        Action::WarpGroup,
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
