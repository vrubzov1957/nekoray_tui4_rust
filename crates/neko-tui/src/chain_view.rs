//! The chain surface's view-model (handbook §7.2–§7.4, `R8`).
//!
//! # Why this is its own module, and why every function here is pure
//!
//! `R8` says the interface computes no **facts** about chain: whether a protocol may chain, whether a
//! Primary exists and whether the chain is applied are the daemon's answers, and the TUI's job is to
//! *present* them. So everything the chain surface says is derived here from
//! [`neko_domain::RuntimeSnapshot`] and nothing else — no client call, no process, no clock — and the
//! one fact a snapshot cannot carry, how a server id is spelled, arrives as a parameter. That is what
//! makes every state in §7.3 and §7.4 testable without a terminal, which is the property the
//! handbook asks for and the reason this is not inlined into `render.rs`.
//!
//! # The strings are English, and that is a recorded deviation
//!
//! The handbook's §7.3 and §7.5 tables are written in Russian because the document is. This product's
//! interface is not: there is no Cyrillic string anywhere in `neko-tui`, and introducing the first one
//! would make chain the only subsystem that speaks a different language. The handbook's texts are the
//! **content** — which facts each state must name — and this module renders that content in the
//! product's own language. `ADR-0136` records the reading.

use neko_domain::{ChainSnapshot, ProtocolKind, RuntimeSnapshot, ServerId, is_quic_protocol};

/// How a server's remote endpoint is spelled on screen: its address and its port.
///
/// A closure rather than the catalogue itself, because a snapshot is all this module is allowed to
/// depend on (`R8`) and a test should not have to build a whole catalogue to ask what the map says.
/// Returning `None` is not an error: the catalogue holds the **current group's** rows, so a member in
/// another group is legitimately unknown, and the caller decides what to print instead.
///
/// # Why the map shows an endpoint rather than a name
///
/// The maintainer asked for it, and the reason holds up: a chain is a *path*, and two hops in a path
/// have to be told apart by where they are. A subscription routinely names two nodes the same way, and
/// a map that printed `"Tokyo" → "Tokyo" → destination` would be unreadable at exactly the moment it
/// is needed. The address and port are also the only thing in the row that is a property of the node
/// rather than of whoever wrote the subscription. Neither is a secret (`R11` covers the credential,
/// not the endpoint), and both are already printed in the table's detail view.
pub type EndpointLookup<'a> = &'a dyn Fn(ServerId) -> Option<(String, u16)>;

/// The protocol a server id runs, for the one conditional line that needs it (`§7.5`'s last
/// paragraph).
///
/// A second closure rather than a widened [`EndpointLookup`], because the two questions are asked in
/// different places: the map needs an endpoint and only the two chain modals need a protocol, so a
/// combined lookup would make every test build a protocol table it does not assert. `None` means the
/// same thing it means for the endpoint — the catalogue does not hold the row — and the QUIC verdict
/// is then simply "not known to be QUIC", which is the safe reading: the line is a warning, and
/// warning about a node the user is not looking at would be noise.
pub type ProtocolLookup<'a> = &'a dyn Fn(ServerId) -> Option<ProtocolKind>;

/// Whether a chain whose two ends are these is QUIC over QUIC (research `§6.7` `R2`, `Q-08`).
///
/// **Both** ends, and that is the reading the research gives the risk: `R2` is *«QUIC поверх QUIC
/// (Hy2/TUIC в обеих ролях)»*, and a single QUIC end is M-10's warning — shown at the moment a QUIC
/// node is connected as an AUX — not this one. The handbook's `§7.5` says "the primary **or** the
/// chosen aux", which would make this line fire on every QUIC primary and duplicate M-10 on every
/// QUIC aux; the narrower reading is the one that carries information. Recorded in `ADR-0138`.
#[must_use]
pub fn quic_over_quic(
    primary: Option<ProtocolKind>,
    aux: impl IntoIterator<Item = ProtocolKind>,
) -> bool {
    primary.is_some_and(is_quic_protocol) && aux.into_iter().any(is_quic_protocol)
}

/// The QUIC-over-QUIC verdict for the plan a snapshot holds.
///
/// Reads the **plan** rather than `ChainSnapshot::members`: the modal is raised before the chain is
/// applied (M-2) or as it is being re-pointed (M-4), so the applied member list is either empty or
/// about to change, and the plan is the only place the answer is true.
fn plan_quic_over_quic(snapshot: &RuntimeSnapshot, protocols: ProtocolLookup<'_>) -> bool {
    let Some(plan) = snapshot.desired.as_ref() else {
        return false;
    };
    quic_over_quic(
        plan.primary()
            .and_then(|connection| protocols(connection.server_id)),
        plan.aux()
            .filter_map(|connection| protocols(connection.server_id)),
    )
}

/// The generation a confirmation must quote to be accepted (`§4.2`, `§5.3`).
///
/// The same derivation the daemon makes when it checks the token, and it has to be the same one: the
/// plan's generation when there is a plan, the applied generation when there is not (a runtime that
/// has never been applied has no plan to speak of, and `set_chain` builds its plan from
/// `applied.generation` in exactly that case). A helper rather than an expression at the call site,
/// so the two cannot drift.
#[must_use]
pub fn plan_generation(snapshot: &RuntimeSnapshot) -> u64 {
    snapshot
        .desired
        .as_ref()
        .map_or(snapshot.applied.generation, |plan| plan.generation)
}

/// What the footer says about chain (handbook §7.3, as the maintainer restated it).
///
/// Four states, and the colour is never the only signal (`ADR-0037`): [`Self::text`] names every
/// state in words, and the words are what the tests assert.
///
/// # The three on-states are named after what the *runtime* is doing
///
/// §7.3's original three sentences distinguished the two plan states from each other ("no primary
/// chosen" vs "a primary is in the plan but not up"). The maintainer asked for a different cut, and it
/// is a better one for a one-line label: what a user wants to know at a glance is **whether the chain
/// is carrying traffic yet**, and the two plan states are equally "not yet". So they collapse into
/// [`Self::Pending`], and the distinction the old cut made stays where it was already drawn — the `m`
/// map (`§7.4`), which still says "waiting for a primary" and lists the routes.
///
/// [`Self::Ready`] and [`Self::Active`] are the new split: an applied chain with **no** member has a
/// live `chain-in` and nothing going through it, which is a real and easily-mistaken-for-working
/// state; an applied chain with members is the mode actually doing its job, and the member count is
/// the one number the label can carry that the user cannot otherwise see from the footer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChainFooter {
    /// Intent is off: the ordinary footer, with no chain line at all.
    Off,
    /// Intent is on and the chain is not applied — no Primary is connected (`S-A`, `S-G`).
    Pending,
    /// Applied, with no AUX member: `chain-in` is up and nothing is going through it.
    Ready,
    /// Applied with `chains` AUX members: one route per member is carrying traffic. `mega` is how
    /// many of those routes are two hops deep (`Primary → AUX → AUXM`, `ADR-0243`).
    Active { chains: usize, mega: usize },
}

impl ChainFooter {
    /// The state a snapshot is in.
    ///
    /// Read from [`neko_domain::ChainSnapshot`] and nothing else, so the footer cannot describe a
    /// connection the snapshot does not know about. No name is resolved: the label names the state,
    /// and *which* server is the Primary is the `m` map's line (`§7.4`), where there is room for it.
    #[must_use]
    pub fn of(snapshot: &RuntimeSnapshot) -> Self {
        let chain = &snapshot.chain;
        if !chain.intent {
            return Self::Off;
        }
        if !chain.applied {
            return Self::Pending;
        }
        if chain.members.is_empty() && chain.mega.is_empty() {
            Self::Ready
        } else {
            Self::Active {
                chains: chain.members.len(),
                mega: chain.mega.len(),
            }
        }
    }

    /// The line the footer shows, or `None` for the ordinary footer (`§7.3` row 1).
    ///
    /// **A label, not a sentence** — the maintainer asked for it by name. The words carry no brackets
    /// any more either: the renderer paints the label as an inverted chip (blue behind, dark text), and
    /// a chip that also had brackets would be two ways of saying "this is a badge". `ADR-0037` still
    /// holds — the label names the state in words, so the colour is never the only signal.
    ///
    /// This is a recorded deviation from §7.3's three sentences, in `ADR-0139`.
    #[must_use]
    pub fn text(&self) -> Option<String> {
        match self {
            Self::Off => None,
            Self::Pending => Some("CHAIN PENDING".to_owned()),
            Self::Ready => Some("CHAIN READY".to_owned()),
            Self::Active { chains, mega } => Some(if *mega == 0 {
                format!("CHAIN ACTIVE ({chains})")
            } else {
                // `ADR-0243`: the count in front of the plus is the second level, the one behind it is
                // the third. `CHAIN ACTIVE (2+1)` reads as "two AUX channels, one of them with a
                // third-level exit", which is the one number the label can carry that the footer has
                // no room to explain.
                format!("CHAIN ACTIVE ({chains}+{mega})")
            }),
        }
    }

    /// Whether the chain is applied **with at least one member** — the state the maintainer called
    /// "at least one chain is running", and the one the header button paints purple for.
    #[must_use]
    pub const fn is_running(&self) -> bool {
        matches!(self, Self::Active { .. })
    }

    /// Whether the chain **intent** is on, which is what the footer's colour follows (`§7.2`: the
    /// footer is painted for `intent = on`, not for `applied`).
    ///
    /// The two are different on purpose and the difference is visible: a plan with no Primary has no
    /// member and still paints the footer, because the mode the user turned on is the thing the colour
    /// is telling them about.
    #[must_use]
    pub const fn is_on(&self) -> bool {
        !matches!(self, Self::Off)
    }
}

/// What the header's chain button shows (`§7.2`).
///
/// Three states rather than a `bool`, and the shape is deliberately the one [`ZapretControl`] already
/// has — the maintainer asked for the chain button to take zapret's active colour, and the reason the
/// zapret control has three states is the reason this one needs them: "the user asked for the mode"
/// and "the mode is carrying traffic" are different facts, and a single lit colour for both reads as
/// "the chain is working" over a chain that has nothing in it.
///
/// [`Self::Off`] and [`Self::Armed`] keep the pair `§7.2` already specified, so a plan waiting for a
/// Primary is still lit — the reason the control followed the intent at all.
///
/// [`ZapretControl`]: crate::render::ZapretControl
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChainControl {
    /// No intent: the ordinary inactive pair.
    Off,
    /// Intent on, but no member is going through the chain — a plan, or an applied chain with nothing
    /// in it. Blue, like an armed zapret tier.
    Armed,
    /// Intent on and at least one member carrying traffic. Purple, like a steering zapret tier.
    Active,
}

/// The button's state for a snapshot (`§7.2`).
///
/// The **intent** decides whether it is lit at all — the button is the control that turns the mode on
/// and off, so it shows what the user asked for, and `applied` is the footer's business. The
/// `Armed`/`Active` split is the maintainer's "at least one chain is running".
#[must_use]
pub const fn chain_control(chain: &ChainSnapshot) -> ChainControl {
    if !chain.intent {
        ChainControl::Off
    } else if chain.applied && !chain.members.is_empty() {
        ChainControl::Active
    } else {
        ChainControl::Armed
    }
}

/// The footer chip while the mega-chain management mode is armed (`ADR-0243`).
///
/// One function so the footer, the help screen and the tests read the same sentence. The text names
/// the **channel** rather than a server: the mode follows the port (`ADR-0237`), and the row can be
/// replaced without leaving the mode.
#[must_use]
pub fn mega_badge_text(parent_port: u16) -> String {
    format!("MEGA-CHAIN MANAGEMENT MODE FOR :{parent_port} (Esc to exit)")
}

/// The chain map the `m` window draws (handbook §7.4).
///
/// `None` when intent is off: there is no chain to draw a map of, and an empty box would be this
/// window claiming a mode the user has not asked for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChainMap {
    /// One line: whether the chain is active or waiting for a Primary.
    pub headline: String,
    /// One route per AUX member, in plan order. Empty while the chain is not applied.
    pub routes: Vec<String>,
    /// The disclosure `R-18` requires whenever the chain is applied.
    pub note: Option<String>,
}

impl ChainMap {
    /// The map for a snapshot, or `None` when there is no chain.
    ///
    /// The routes are built from [`ChainSnapshot::members`] — a fact the coordinator fills from the
    /// plan whenever a chain is applied — rather than from the live flow list. The map describes the
    /// **plan**, which is what the user configured; a flow list describes sockets, and a route that is
    /// configured but momentarily idle would vanish from a map built that way. There is no per-member
    /// status line for the same reason: the snapshot carries none, and inventing one from the flow
    /// list would make the map's rows come and go.
    ///
    /// Each hop is printed as `host:port` rather than as a name (`EndpointLookup` documents why). A
    /// hop the catalogue does not hold prints `unknown` rather than being dropped: a route with a hole
    /// in it is a truthful picture of a plan that names a server this group does not contain, and
    /// silently shortening the path would hide exactly that.
    #[must_use]
    pub fn of(snapshot: &RuntimeSnapshot, endpoints: EndpointLookup<'_>) -> Option<Self> {
        let chain = &snapshot.chain;
        if !chain.intent {
            return None;
        }
        if !chain.applied {
            return Some(Self {
                headline: "Chain: waiting for a primary".to_owned(),
                routes: Vec::new(),
                note: None,
            });
        }
        let primary = chain.primary.and_then(endpoints).map_or_else(
            || "unknown".to_owned(),
            |(host, port)| format!("{host}:{port}"),
        );
        let routes = chain
            .members
            .iter()
            .map(|member| {
                let hop = endpoints(member.server).map_or_else(
                    || "unknown".to_owned(),
                    |(host, port)| format!("{host}:{port}"),
                );
                // The path starts at `You`, because that is what makes it a *path* rather than a list
                // of servers: the first hop is the machine the user is sitting at, and the arrows then
                // read as the route the traffic takes. Without it the leftmost endpoint looks like
                // where the traffic begins, which is the one thing a chain's map must not imply.
                format!("You → {primary} → {hop} → destination")
            })
            .chain(chain.mega.iter().map(|child| {
                // A third-level chain is the same path with one more hop (`ADR-0243`). The map is
                // drawn from the applied snapshot, so these are chains that started; a child that
                // failed is not in this list, and a route that did not come up must not be drawn as
                // though it had.
                let parent = endpoints(child.parent).map_or_else(
                    || "unknown".to_owned(),
                    |(host, port)| format!("{host}:{port}"),
                );
                let exit = endpoints(child.server).map_or_else(
                    || "unknown".to_owned(),
                    |(host, port)| format!("{host}:{port}"),
                );
                format!("You → {primary} → {parent} → {exit} → destination")
            }))
            .collect();
        Some(Self {
            headline: "Chain: active".to_owned(),
            routes,
            note: Some(
                if chain.mega.is_empty() {
                    "The remote server sees the primary's IP, not yours."
                } else {
                    // One extra sentence only while there is a third level, because it is the only
                    // state in which the last hop is not the AUX channel: the destination sees the
                    // **exit** node's address, and a user reading five nodes deserves to know which
                    // of them the far side can name.
                    "The destination sees the third-level exit's IP; the primary still sees your \
                     traffic as its own."
                }
                .to_owned(),
            ),
        })
    }

    /// The block as the `m` window prints it: a headline, the routes, and the note.
    #[must_use]
    pub fn lines(&self) -> Vec<String> {
        let mut lines = vec![self.headline.clone()];
        for route in &self.routes {
            lines.push(format!("  {route}"));
        }
        if self.routes.is_empty() {
            lines.push("  (no AUX server is connected)".to_owned());
        }
        if let Some(note) = &self.note {
            lines.push(note.clone());
        }
        lines
    }
}

/// The confirmation the `Shift+C` key raises (handbook §7.5, M-1…M-3).
///
/// M-1 and M-2 differ by one fact — whether a Primary is connected — and the difference matters
/// because M-2 is the one that warns about a restart and a broken chain, while M-1 is the one that
/// explains the mode is a plan for now. M-3 is the disable. The five modals that intercept *other*
/// actions (M-4, M-6, M-8, M-9, M-10) are not built here: each belongs to the flow it interrupts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChainPrompt {
    /// Whether confirming turns chain **on**. What the confirm handler reads.
    pub enable: bool,
    /// The modal's title.
    pub title: &'static str,
    /// The modal's body, already composed from the snapshot.
    pub body: String,
}

impl ChainPrompt {
    /// The prompt for a `Shift+C` press, given the snapshot it was pressed against.
    ///
    /// `protocols` is consulted for **one** thing: whether M-2 must carry the QUIC-over-QUIC line
    /// (`§7.5`'s last paragraph). M-1 and M-3 never do — M-1 has no primary to pair with and M-3 is a
    /// disable — so the lookup is read only on the branch that needs it.
    #[must_use]
    pub fn for_press(snapshot: &RuntimeSnapshot, protocols: ProtocolLookup<'_>) -> Self {
        let chain = &snapshot.chain;
        if chain.applied {
            let mut body = "Turn chain mode off?\n\n\
                            Every AUX server disconnects. The primary keeps working as usual."
                .to_owned();
            // A third level hangs off an AUX channel, so turning the chain off takes it with the
            // channel it enters through (`ADR-0243`). Saying only "every AUX server" would leave the
            // exits and a TUN riding one of them to disappear unannounced.
            if !chain.mega.is_empty() {
                let chains = if chain.mega.len() == 1 {
                    "The third-level chain that enters through them disconnects too.".to_owned()
                } else {
                    format!(
                        "The {} third-level chains that enter through them disconnect too.",
                        chain.mega.len()
                    )
                };
                body.push_str("\n\n");
                body.push_str(&chains);
            }
            let tun_on_mega = snapshot
                .desired
                .as_ref()
                .and_then(neko_domain::DesiredRuntime::tun_aux_target)
                .is_some_and(|port| chain.mega.iter().any(|mega| mega.port == port));
            if tun_on_mega {
                body.push_str("\n\nThe TUN exits through one of those third-level chains, so it stops as well.");
            }
            return Self {
                enable: false,
                title: " Disable chain mode? ",
                body,
            };
        }
        let has_primary = snapshot
            .desired
            .as_ref()
            .is_some_and(|plan| plan.primary().is_some());
        if !has_primary {
            return Self {
                enable: true,
                title: " Enable chain mode? ",
                body: "Chain mode runs every AUX through the primary. No primary is connected \
                       right now.\n\nThe mode turns on as a plan: AUX servers connect once a \
                       primary does."
                    .to_owned(),
            };
        }
        let mut body = "The current primary becomes the entry point for every AUX server and every \
                        measurement.\n\nSpeed and latency are now a chain of two servers, which is \
                        slower and less stable. If the primary stops working, the AUX servers that \
                        run through it stop too.\n\nEnabling restarts the primary, so its current \
                        connections are dropped. Current AUX servers disconnect, and zapret \
                        stops.\n\nThe remote AUX server sees the primary's IP, not yours.\n\nEnable \
                        only if you understand this."
            .to_owned();
        // The conditional line, appended rather than woven in so the three facts above keep the order
        // a user reads them in, and so a test can assert the line's presence without pinning the
        // whole body.
        if plan_quic_over_quic(snapshot, protocols) {
            body.push_str(QUIC_OVER_QUIC_LINE);
        }
        Self {
            enable: true,
            title: " Enable chain mode? ",
            body,
        }
    }
}

/// The conditional line M-2 and M-4 carry when both ends of the chain are QUIC (`§7.5`, `R2`).
///
/// One constant for both modals, because the fact is one fact: a user who reads it in M-2 and again in
/// M-4 must not be told two slightly different things about the same pairing.
const QUIC_OVER_QUIC_LINE: &str = "\n\nQUIC over QUIC: the primary and an AUX server are both QUIC protocols. That pairing is the \
     slowest and least stable one to chain, and the connection may drop.";

/// A flow chain mode must interrupt (handbook §7.5, M-4…M-10).
///
/// # Why one type and not seven modals
///
/// The seven built here differ only in the sentence they show and in the action the confirmation
/// releases. The sentence is a pure function of the facts the caller already has — the snapshot, the
/// cursor row, the daemon's refusal — so it belongs here with the rest of the surface's texts, and the
/// action is re-derived from the intercept's own data at confirm time rather than stored as a prepared
/// command. The handbook's §5.4 says exactly that: the modal remembers the **intent** (which row,
/// which slot, whether the row was being deleted), not the command.
///
/// # Three of them are acknowledgements
///
/// [`Self::AuxNeedsPrimary`], [`Self::Unsupported`] and [`Self::AuxIsPrimary`] render a refusal the
/// **daemon** already made. They have no action to release, so [`Self::confirm_label`] is `None` and
/// `Enter` merely closes them, the way `ZapretAuxOnly` closes. That is the `R8` split: the daemon
/// decides, the interface presents. The other four are the interface's own warnings, and they release
/// the action they interrupted.
///
/// # M-9 is an acknowledgement, and that is a recorded deviation
///
/// The handbook's M-9 offers a question — «Подключить всё равно?» `[Да] [Нет]` — and `Q-10` records
/// "connecting is allowed". The daemon cannot honour a "yes": a server holds one role in this product,
/// because the compiled plan is keyed by `ServerId` in four places and the WARP sidecar is keyed by
/// the node id, so one server cannot carry two configurations at once. Iteration 49 measured that and
/// fixed the *defect* the old behaviour hid — `+` on the Primary row used to **remove** the Primary —
/// by making the key's meaning role-aware ([`neko_domain::DesiredRuntime::aux_key_intent`]) and
/// refusing the overlap with [`neko_domain::ErrorCode::AuxMatchesPrimary`]. So M-9 is built as the
/// rule stated plainly rather than as a question with one answer, which is the shape M-5 and M-7
/// already use. `ADR-0138` records both the deviation and the migration that would lift it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChainIntercept {
    /// M-4: the cursor row is asked to become the Primary while the chain is applied.
    SwitchPrimary {
        /// The row that would become the Primary.
        id: ServerId,
        /// The Primary now, spelled for the screen.
        from: String,
        /// The row's own name, spelled for the screen.
        to: String,
        /// Whether the new pairing is QUIC at both ends (`§7.5`'s conditional line).
        quic_over_quic: bool,
    },
    /// M-5: an AUX connect with the intent on and nothing applied — the daemon's
    /// `ChainRequiresPrimary`, presented.
    AuxNeedsPrimary,
    /// M-6: zapret is asked to come up while the intent is on.
    ZapretBypasses,
    /// M-7: the daemon refused a node because it cannot go through a chain — its
    /// `ChainUnsupportedProtocol`, presented. `reason` is the block's own sentence.
    Unsupported {
        /// Why the node cannot chain, in the words the refusal already carried.
        reason: String,
    },
    /// M-8: the user is dropping the **Primary** while the chain intent is on.
    DisconnectPrimary {
        /// The row that holds the role, so the confirmation can act on the row it named even if the
        /// plan moved underneath the modal.
        id: ServerId,
        /// The row's own name, spelled for the screen.
        name: String,
        /// Whether the user was **deleting** the row rather than disconnecting it (`§8.3`). The
        /// intent, not the command: the confirm handler performs the disconnect and then re-issues the
        /// delete it interrupted.
        and_delete: bool,
    },
    /// M-9: the daemon refused an AUX connect because the row holds the Primary role — its
    /// `AuxMatchesPrimary`, presented. `reason` is the daemon's own sentence.
    AuxIsPrimary {
        /// Why the server cannot hold both roles, in the words the refusal already carried.
        reason: String,
    },
    /// M-10: the first QUIC AUX of the session (`Q-08`).
    QuicInChain {
        /// The row being connected.
        id: ServerId,
        /// The pinned AUX slot, when the key named one.
        port: Option<u16>,
    },
    /// `shift+<n>` on a row while the AUX channel it will take carries third-level chains
    /// (`ADR-0243`). Replacing the node keeps the chains — they enter by **port** — so the modal is
    /// not a refusal but a statement of what will be rebuilt.
    AuxRebuilds {
        /// The row that would take the channel.
        id: ServerId,
        /// The channel's public SOCKS port.
        port: u16,
        /// The row's own name, spelled for the screen.
        name: String,
        /// How many third-level chains enter through the channel.
        children: usize,
    },
}

impl ChainIntercept {
    /// The modal's title.
    #[must_use]
    pub const fn title(&self) -> &'static str {
        match self {
            Self::SwitchPrimary { .. } => " Switch the primary? ",
            Self::AuxNeedsPrimary => " Connect a primary first ",
            Self::ZapretBypasses => " Zapret runs directly ",
            Self::Unsupported { .. } => " This node cannot go through a chain ",
            // Two titles for one modal, because the user arrived by two different routes and the
            // title is the first thing they read: deleting the Primary is a different act from
            // dropping the role, even though the second is a step of the first (`§8.3`).
            Self::DisconnectPrimary {
                and_delete: true, ..
            } => " Delete the primary? ",
            Self::DisconnectPrimary { .. } => " Disconnect the primary? ",
            Self::AuxIsPrimary { .. } => " This server is the primary ",
            Self::QuicInChain { .. } => " QUIC through a chain ",
            Self::AuxRebuilds { .. } => " Replace this AUX channel? ",
        }
    }

    /// The modal's body, composed from the facts the intercept was built with.
    ///
    /// No implementation term reaches any of these (`R15`): the words are the ones a user of a proxy
    /// client already has — primary, AUX, chain, zapret, QUIC — and never `chain-in`, `chain-hop`,
    /// `detour` or `dialerProxy`.
    #[must_use]
    pub fn body(&self) -> String {
        match self {
            Self::SwitchPrimary {
                from,
                to,
                quic_over_quic,
                ..
            } => {
                let mut body = format!(
                    "Make \"{to}\" the primary instead of \"{from}\"?\n\nEvery AUX server is rebuilt \
                     and goes through the new primary. Connections through \"{from}\" are dropped, and \
                     the chain restarts."
                );
                // The same line M-2 carries, from the same constant: the pairing is the fact, and the
                // modal it is read in is not.
                if *quic_over_quic {
                    body.push_str(QUIC_OVER_QUIC_LINE);
                }
                body
            }
            Self::AuxNeedsPrimary => "Chain mode runs everything through the primary, and no primary \
                                       is connected yet.\n\nConnect a primary first; the AUX server \
                                       then goes through it."
                .to_owned(),
            Self::ZapretBypasses => "Zapret strategies do not work through chain mode.\n\nZapret will \
                                     be connected directly, bypassing the chain. Chain mode itself \
                                     stays on."
                .to_owned(),
            Self::Unsupported { reason } => format!(
                "{reason}\n\nUse another node, or use this one as the primary instead."
            ),
            Self::DisconnectPrimary {
                name,
                and_delete: true,
                ..
            } => format!(
                "Delete \"{name}\"? It is the primary, so every AUX server that runs through it is \
                 disconnected first.\n\nChain mode stays on as a plan, and a new primary can be \
                 connected later."
            ),
            Self::DisconnectPrimary { name, .. } => format!(
                "Disconnect \"{name}\" as the primary?\n\nEvery AUX server that runs through it is \
                 disconnected too. Chain mode stays on as a plan, and a new primary can be connected \
                 later."
            ),
            // M-9's sentence is the daemon's and it is complete: it names the rule and the two ways
            // forward. Adding a second sentence here is how the modal and the refusal would come to
            // describe the same block differently.
            Self::AuxIsPrimary { reason } => reason.clone(),
            Self::QuicInChain { .. } => "This is a QUIC protocol, and QUIC works poorly over another \
                                         tunnel — especially when the primary is QUIC as well.\n\nThe \
                                         connection may drop or be slow.\n\nConnect it anyway?"
                .to_owned(),
            Self::AuxRebuilds {
                name,
                port,
                children,
                ..
            } => {
                let chains = if *children == 1 {
                    "The third-level chain that enters".to_owned()
                } else {
                    format!("The {children} third-level chains that enter")
                };
                format!(
                    "Put \"{name}\" on the AUX channel 127.0.0.1:{port}?\n\n{chains} through this \
                     channel are rebuilt through the new node, and their exits are dialled again. An \
                     exit that cannot sit behind it is refused and stays down."
                )
            }
        }
    }

    /// What `Enter` does, or `None` when there is nothing to release.
    ///
    /// The three refusals return `None`: the daemon already refused, and a button that appeared to
    /// retry a refusal would be the interface promising something it cannot do.
    #[must_use]
    pub const fn confirm_label(&self) -> Option<&'static str> {
        match self {
            Self::SwitchPrimary { .. } => Some("switch"),
            Self::ZapretBypasses => Some("connect directly"),
            Self::QuicInChain { .. } => Some("connect"),
            // The verb names what the key is about to do, and the two routes into M-8 do different
            // things: one drops the role, the other drops the role and then deletes the row.
            Self::DisconnectPrimary {
                and_delete: true, ..
            } => Some("delete"),
            Self::DisconnectPrimary { .. } => Some("disconnect"),
            Self::AuxRebuilds { .. } => Some("replace"),
            Self::AuxNeedsPrimary | Self::Unsupported { .. } | Self::AuxIsPrimary { .. } => None,
        }
    }

    /// Whether `Enter` performs the action the modal describes.
    ///
    /// The one predicate the key handler and the renderer both read, so a modal that draws a
    /// confirmation button and a modal that releases nothing cannot disagree about which they are.
    #[must_use]
    pub const fn is_actionable(&self) -> bool {
        self.confirm_label().is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use neko_domain::{
        ChainMegaMember, ChainMember, ChainSession, DesiredRuntime, GroupId, ProfileId,
        RuntimeConnection, SecretString,
    };

    /// An endpoint lookup over a fixed table, keyed by server id. Owns its strings, so the returned
    /// closure borrows nothing — which is what the `use<>` on its return type says and what lets a
    /// test hold it beside the snapshot.
    fn endpoints(
        pairs: &[(ServerId, &str, u16)],
    ) -> impl Fn(ServerId) -> Option<(String, u16)> + use<> {
        let pairs: Vec<(ServerId, String, u16)> = pairs
            .iter()
            .map(|(id, host, port)| (*id, (*host).to_owned(), *port))
            .collect();
        move |id| {
            pairs
                .iter()
                .find(|(known, _, _)| *known == id)
                .map(|(_, host, port)| (host.clone(), *port))
        }
    }

    /// A protocol lookup over a fixed table, for the one conditional line that needs one.
    fn protocols(
        pairs: &[(ServerId, ProtocolKind)],
    ) -> impl Fn(ServerId) -> Option<ProtocolKind> + use<> {
        let pairs = pairs.to_vec();
        move |id| {
            pairs
                .iter()
                .find(|(known, _)| *known == id)
                .map(|(_, kind)| *kind)
        }
    }

    /// A plan that holds `primary` when one is named, with a chain session in it either way.
    fn plan(primary: Option<ServerId>) -> DesiredRuntime {
        DesiredRuntime {
            generation: 4,
            profile_id: ProfileId::new(),
            socks_enabled: true,
            tun_enabled: false,
            tun_aux_port: None,
            connections: primary
                .map(|server_id| RuntimeConnection {
                    group_id: GroupId::new(),
                    server_id,
                    profile_id: ProfileId::new(),
                    socks_port: None,
                    primary: true,
                    share_lan: false,
                    parent_port: None,
                })
                .into_iter()
                .collect(),
            chain: Some(ChainSession {
                port: 20_417,
                password: SecretString::new("session-secret"),
                generation: 4,
            }),
        }
    }

    fn snapshot(chain: ChainSnapshot, desired: Option<DesiredRuntime>) -> RuntimeSnapshot {
        RuntimeSnapshot {
            desired,
            chain,
            ..RuntimeSnapshot::default()
        }
    }

    fn intent_only() -> ChainSnapshot {
        ChainSnapshot {
            intent: true,
            ..ChainSnapshot::default()
        }
    }

    fn applied(primary: ServerId, members: Vec<ServerId>) -> ChainSnapshot {
        ChainSnapshot {
            intent: true,
            applied: true,
            primary: Some(primary),
            members: members
                .into_iter()
                .enumerate()
                .map(|(index, server)| ChainMember {
                    server,
                    port: 2081 + u16::try_from(index).expect("a test has fewer than 16 members"),
                })
                .collect(),
            mega: Vec::new(),
        }
    }

    // ── the footer (§7.3, as the maintainer restated it) ─────────────────────────────────────────

    /// Intent off is the ordinary footer, and it says **nothing** about chain.
    #[test]
    fn an_off_intent_has_no_chain_line() {
        let state = ChainFooter::of(&snapshot(ChainSnapshot::default(), None));
        assert_eq!(state, ChainFooter::Off);
        assert_eq!(state.text(), None);
        assert!(!state.is_on());
        assert!(!state.is_running());
    }

    /// Intent on, nothing applied: **pending**.
    #[test]
    fn a_plan_is_pending() {
        let state = ChainFooter::of(&snapshot(intent_only(), None));
        assert_eq!(state, ChainFooter::Pending);
        assert_eq!(state.text().as_deref(), Some("CHAIN PENDING"));
        assert!(state.is_on(), "the intent is what paints the footer");
        assert!(!state.is_running(), "a plan is not a running chain");
    }

    /// A Primary **in the plan** that is not up is `Pending` too. The old cut spent the label's width
    /// on the difference between the two plan states; the maintainer's cut does not, and the
    /// difference stays where it was already drawn — the `m` map (`§7.4`).
    #[test]
    fn a_plan_with_a_primary_that_is_down_is_pending_too() {
        let primary = ServerId::new();
        let planned = snapshot(intent_only(), Some(plan(Some(primary))));
        let state = ChainFooter::of(&planned);
        assert_eq!(state, ChainFooter::Pending);
        assert_eq!(state.text().as_deref(), Some("CHAIN PENDING"));
    }

    /// Applied with **no** member: `chain-in` is up and nothing is going through it. Its own state,
    /// because it is the one that most easily looks like a chain doing its job.
    #[test]
    fn an_applied_chain_with_no_member_is_ready() {
        let state = ChainFooter::of(&snapshot(applied(ServerId::new(), Vec::new()), None));
        assert_eq!(state, ChainFooter::Ready);
        assert_eq!(state.text().as_deref(), Some("CHAIN READY"));
        assert!(!state.is_running());
    }

    /// Applied with members: the label carries the **count**, which is the one number a footer can
    /// show that the user cannot otherwise see from it.
    #[test]
    fn an_applied_chain_with_members_counts_them() {
        let primary = ServerId::new();
        let one = ChainFooter::of(&snapshot(
            applied(primary, vec![ServerId::new()]),
            Some(plan(Some(primary))),
        ));
        assert_eq!(one, ChainFooter::Active { chains: 1, mega: 0 });
        assert_eq!(one.text().as_deref(), Some("CHAIN ACTIVE (1)"));
        assert!(one.is_running());

        let two = ChainFooter::of(&snapshot(
            applied(primary, vec![ServerId::new(), ServerId::new()]),
            Some(plan(Some(primary))),
        ));
        assert_eq!(two.text().as_deref(), Some("CHAIN ACTIVE (2)"));
    }

    /// A third-level chain is counted after the plus (`ADR-0243`): the first number is the AUX
    /// channels, the second the exits that hang off them.
    #[test]
    fn a_third_level_is_counted_after_the_plus() {
        let primary = ServerId::new();
        let parent = ServerId::new();
        let exit = ServerId::new();
        let mut chain = applied(primary, vec![parent]);
        chain.mega = vec![ChainMegaMember {
            parent,
            parent_port: 2081,
            server: exit,
            port: 3081,
        }];
        let state = ChainFooter::of(&snapshot(chain, None));
        assert_eq!(state, ChainFooter::Active { chains: 1, mega: 1 });
        assert_eq!(state.text().as_deref(), Some("CHAIN ACTIVE (1+1)"));
    }

    /// The armed-mode chip names the **channel** and the way out, in one sentence the footer can
    /// paint without a second line (`ADR-0243`).
    #[test]
    fn the_mega_badge_names_the_channel_and_the_way_out() {
        assert_eq!(
            mega_badge_text(2082),
            "MEGA-CHAIN MANAGEMENT MODE FOR :2082 (Esc to exit)"
        );
    }

    /// The four labels are four different strings. A state the interface shows as a label has to be
    /// distinguishable **in words**, because `ADR-0037` forbids the colour being the only signal.
    #[test]
    fn the_four_labels_are_distinct() {
        let primary = ServerId::new();
        let labels: Vec<Option<String>> = [
            ChainFooter::of(&snapshot(ChainSnapshot::default(), None)),
            ChainFooter::of(&snapshot(intent_only(), None)),
            ChainFooter::of(&snapshot(applied(primary, Vec::new()), None)),
            ChainFooter::of(&snapshot(applied(primary, vec![ServerId::new()]), None)),
        ]
        .iter()
        .map(ChainFooter::text)
        .collect();
        assert_eq!(
            labels,
            vec![
                None,
                Some("CHAIN PENDING".to_owned()),
                Some("CHAIN READY".to_owned()),
                Some("CHAIN ACTIVE (1)".to_owned()),
            ]
        );
    }

    // ── the button (§7.2) ────────────────────────────────────────────────────────────────────────

    /// Three states, and the two that are lit must not be the same colour — that is the maintainer's
    /// request, and the reason the control is not a `bool` any more.
    #[test]
    fn the_button_has_three_states() {
        assert_eq!(chain_control(&ChainSnapshot::default()), ChainControl::Off);
        assert_eq!(chain_control(&intent_only()), ChainControl::Armed);
        assert_eq!(
            chain_control(&applied(ServerId::new(), Vec::new())),
            ChainControl::Armed,
            "applied with nothing in it is not a running chain"
        );
        assert_eq!(
            chain_control(&applied(ServerId::new(), vec![ServerId::new()])),
            ChainControl::Active
        );
    }

    // ── the map (§7.4) ───────────────────────────────────────────────────────────────────────────

    /// No chain, no map: the window shows nothing rather than an empty box.
    #[test]
    fn there_is_no_map_without_an_intent() {
        assert_eq!(
            ChainMap::of(&snapshot(ChainSnapshot::default(), None), &endpoints(&[])),
            None
        );
    }

    /// Waiting: a headline and no routes, and the disclosure is absent because there is no chain to
    /// disclose.
    #[test]
    fn a_waiting_map_has_no_routes_and_no_disclosure() {
        let map = ChainMap::of(&snapshot(intent_only(), None), &endpoints(&[]))
            .expect("an intent is a map");
        assert_eq!(map.headline, "Chain: waiting for a primary");
        assert_eq!(map.routes, Vec::<String>::new());
        assert_eq!(map.note, None);
        assert_eq!(
            map.lines(),
            vec![
                "Chain: waiting for a primary",
                "  (no AUX server is connected)"
            ]
        );
    }

    /// Applied: one route per member, in plan order, the disclosure is always present (`R-18`), and
    /// each hop is named by its **endpoint** rather than by its name — a chain is a path, and two hops
    /// a subscription gave the same name would otherwise be indistinguishable.
    #[test]
    fn an_active_map_lists_one_route_per_member_and_discloses_the_address() {
        let primary = ServerId::new();
        let oslo = ServerId::new();
        let lima = ServerId::new();
        let chain = applied(primary, vec![oslo, lima]);
        let map = ChainMap::of(
            &snapshot(chain, Some(plan(Some(primary)))),
            &endpoints(&[
                (primary, "203.0.113.10", 443),
                (oslo, "198.51.100.7", 8443),
                (lima, "192.0.2.44", 443),
            ]),
        )
        .expect("an applied chain is a map");
        assert_eq!(map.headline, "Chain: active");
        assert_eq!(
            map.routes,
            vec![
                "You → 203.0.113.10:443 → 198.51.100.7:8443 → destination",
                "You → 203.0.113.10:443 → 192.0.2.44:443 → destination"
            ]
        );
        assert_eq!(
            map.note.as_deref(),
            Some("The remote server sees the primary's IP, not yours.")
        );
        assert_eq!(map.lines().len(), 4, "{:?}", map.lines());
    }

    /// A third-level chain is the same path with one more hop (`ADR-0243`), and the note says which
    /// node the destination can name — the exit, not the AUX.
    #[test]
    fn a_third_level_route_has_five_nodes() {
        let primary = ServerId::new();
        let parent = ServerId::new();
        let exit = ServerId::new();
        let mut chain = applied(primary, vec![parent]);
        chain.mega = vec![ChainMegaMember {
            parent,
            parent_port: 2081,
            server: exit,
            port: 3081,
        }];
        let map = ChainMap::of(
            &snapshot(chain, Some(plan(Some(primary)))),
            &endpoints(&[
                (primary, "203.0.113.10", 443),
                (parent, "198.51.100.7", 8443),
                (exit, "192.0.2.44", 443),
            ]),
        )
        .expect("an applied chain is a map");
        assert_eq!(
            map.routes,
            vec![
                "You → 203.0.113.10:443 → 198.51.100.7:8443 → destination",
                "You → 203.0.113.10:443 → 198.51.100.7:8443 → 192.0.2.44:443 → destination"
            ]
        );
        assert!(
            map.note
                .as_deref()
                .is_some_and(|note| note.contains("third-level exit's IP")),
            "{:?}",
            map.note
        );
    }

    /// A hop the catalogue does not hold prints `unknown` and is **not** dropped: a route with a hole
    /// in it is a truthful picture of a plan naming a server this group does not contain, and
    /// shortening the path would hide exactly that.
    #[test]
    fn an_unknown_hop_is_named_rather_than_dropped() {
        let primary = ServerId::new();
        let member = ServerId::new();
        let map = ChainMap::of(
            &snapshot(applied(primary, vec![member]), None),
            &endpoints(&[]),
        )
        .expect("an applied chain is a map");
        assert_eq!(
            map.routes,
            vec!["You → unknown → unknown → destination".to_owned()]
        );
    }

    /// An applied chain with no members is still a map: the disclosure is about the chain, not about
    /// the members, so it stays.
    #[test]
    fn an_active_map_with_no_members_still_discloses() {
        let map = ChainMap::of(
            &snapshot(applied(ServerId::new(), Vec::new()), None),
            &endpoints(&[]),
        )
        .expect("an applied chain is a map");
        assert_eq!(map.routes, Vec::<String>::new());
        assert!(map.note.is_some());
        assert_eq!(
            map.lines(),
            vec![
                "Chain: active",
                "  (no AUX server is connected)",
                "The remote server sees the primary's IP, not yours."
            ]
        );
    }

    // ── the prompt (§7.5) ────────────────────────────────────────────────────────────────────────

    /// M-1: intent off, no Primary — the plan, and no restart to warn about.
    #[test]
    fn the_enable_prompt_without_a_primary_describes_a_plan() {
        let prompt =
            ChainPrompt::for_press(&snapshot(ChainSnapshot::default(), None), &protocols(&[]));
        assert!(prompt.enable);
        assert!(
            prompt.body.contains("turns on as a plan"),
            "{}",
            prompt.body
        );
        assert!(
            !prompt.body.contains("restarts the primary"),
            "M-1 must not warn about a restart that cannot happen: {}",
            prompt.body
        );
    }

    /// M-2: intent off, a Primary in the plan — the restart, the broken chain and the address
    /// disclosure, all three, because they are the three things a user cannot discover afterwards.
    #[test]
    fn the_enable_prompt_with_a_primary_names_the_cost() {
        let prompt = ChainPrompt::for_press(
            &snapshot(ChainSnapshot::default(), Some(plan(Some(ServerId::new())))),
            &protocols(&[]),
        );
        assert!(prompt.enable);
        for claim in [
            "restarts the primary",
            "stop too",
            "sees the primary's IP, not yours",
        ] {
            assert!(
                prompt.body.contains(claim),
                "{claim} missing: {}",
                prompt.body
            );
        }
    }

    /// M-3: applied — the disable prompt, and it confirms.
    #[test]
    fn the_press_while_applied_asks_to_disable() {
        let prompt = ChainPrompt::for_press(
            &snapshot(applied(ServerId::new(), vec![ServerId::new()]), None),
            &protocols(&[]),
        );
        assert!(!prompt.enable);
        assert_eq!(prompt.title, " Disable chain mode? ");
        assert!(
            prompt.body.contains("keeps working as usual"),
            "{}",
            prompt.body
        );
    }

    /// Turning the chain off takes the third level with it, and the prompt says so — once, with the
    /// count, and with the TUN only when the TUN actually rides one of those exits (`ADR-0243`).
    #[test]
    fn the_disable_prompt_names_the_third_level_it_also_stops() {
        let primary = ServerId::new();
        let parent = ServerId::new();
        let exit = ServerId::new();
        let mut chain = applied(primary, vec![parent]);
        chain.mega = vec![ChainMegaMember {
            parent,
            parent_port: 2081,
            server: exit,
            port: 3081,
        }];
        let plain = ChainPrompt::for_press(&snapshot(chain.clone(), None), &protocols(&[]));
        assert!(
            plain
                .body
                .contains("The third-level chain that enters through them"),
            "{}",
            plain.body
        );
        assert!(!plain.body.contains("TUN"), "no TUN is up: {}", plain.body);

        let mut desired = plan(None);
        desired.tun_enabled = true;
        desired.tun_aux_port = Some(3081);
        let with_tun = ChainPrompt::for_press(&snapshot(chain, Some(desired)), &protocols(&[]));
        assert!(
            with_tun
                .body
                .contains("The TUN exits through one of those third-level chains"),
            "{}",
            with_tun.body
        );
    }

    /// No implementation term reaches the interface (`R15`).
    #[test]
    fn no_prompt_mentions_an_implementation_term() {
        let bodies = [
            ChainPrompt::for_press(&snapshot(ChainSnapshot::default(), None), &protocols(&[])),
            ChainPrompt::for_press(
                &snapshot(ChainSnapshot::default(), Some(plan(Some(ServerId::new())))),
                &protocols(&[]),
            ),
            ChainPrompt::for_press(
                &snapshot(applied(ServerId::new(), Vec::new()), None),
                &protocols(&[]),
            ),
        ];
        for prompt in bodies {
            for term in ["chain-in", "chain-hop", "detour", "dialerProxy", "sockopt"] {
                assert!(
                    !prompt.body.contains(term) && !prompt.title.contains(term),
                    "{term} reached the interface: {}",
                    prompt.body
                );
            }
        }
    }

    /// The footer's texts are held to the same rule, because they are on screen far more often.
    #[test]
    fn no_footer_state_mentions_an_implementation_term() {
        let states = [
            ChainFooter::Pending,
            ChainFooter::Ready,
            ChainFooter::Active { chains: 2, mega: 0 },
        ];
        for state in states {
            let text = state.text().expect("a state names itself");
            for term in ["chain-in", "chain-hop", "detour", "dialerProxy", "sockopt"] {
                assert!(!text.contains(term), "{term} reached the footer: {text}");
            }
        }
    }

    // ── the generation the confirmation quotes (§4.2) ────────────────────────────────────────────

    /// The token is the plan's generation when there is a plan, and the applied one when there is
    /// not — the same derivation `set_chain` makes, which is the point of the helper.
    #[test]
    fn the_quoted_generation_is_the_plans_or_the_applied_one() {
        let mut with_plan = snapshot(intent_only(), Some(plan(Some(ServerId::new()))));
        with_plan.applied.generation = 11;
        assert_eq!(plan_generation(&with_plan), 4, "the plan's generation wins");

        let mut without_plan = snapshot(intent_only(), None);
        without_plan.applied.generation = 11;
        assert_eq!(
            plan_generation(&without_plan),
            11,
            "with no plan the applied generation is the current one"
        );
    }

    // ── the intercepts (§7.5 M-4…M-10) ───────────────────────────────────────────────────────────

    /// Every intercept has a title, a body and a defined `Enter` behaviour; the three refusals have no
    /// action to release, and the four warnings do.
    ///
    /// The split is the `R8` line: `AuxNeedsPrimary`, `Unsupported` and `AuxIsPrimary` present a
    /// decision the daemon already made, so a confirmation button on them would offer to retry a
    /// refusal.
    #[test]
    fn only_the_warnings_are_actionable() {
        let actionable = [
            ChainIntercept::SwitchPrimary {
                id: ServerId::new(),
                from: "Tokyo".to_owned(),
                to: "Oslo".to_owned(),
                quic_over_quic: false,
            },
            ChainIntercept::ZapretBypasses,
            ChainIntercept::QuicInChain {
                id: ServerId::new(),
                port: Some(2081),
            },
            ChainIntercept::DisconnectPrimary {
                id: ServerId::new(),
                name: "Tokyo".to_owned(),
                and_delete: false,
            },
            ChainIntercept::DisconnectPrimary {
                id: ServerId::new(),
                name: "Tokyo".to_owned(),
                and_delete: true,
            },
        ];
        for intercept in actionable {
            assert!(
                intercept.is_actionable(),
                "{intercept:?} releases the action it interrupted"
            );
            assert!(intercept.confirm_label().is_some());
            assert_ne!(intercept.body(), "");
        }
        let refusals = [
            ChainIntercept::AuxNeedsPrimary,
            ChainIntercept::Unsupported {
                reason: "this node cannot run through a chain".to_owned(),
            },
            ChainIntercept::AuxIsPrimary {
                reason: "A chain of one server gives no benefit.".to_owned(),
            },
        ];
        for intercept in refusals {
            assert!(
                !intercept.is_actionable(),
                "{intercept:?} is a refusal, not a question"
            );
            assert_eq!(intercept.confirm_label(), None);
            assert_ne!(intercept.body(), "");
        }
    }

    /// M-4 names both ends of the move: a prompt that said "switch the primary?" without saying to
    /// **what** would be a question the user cannot answer.
    #[test]
    fn the_switch_prompt_names_both_primaries() {
        let intercept = ChainIntercept::SwitchPrimary {
            id: ServerId::new(),
            from: "Tokyo".to_owned(),
            to: "Oslo".to_owned(),
            quic_over_quic: false,
        };
        let body = intercept.body();
        assert!(body.contains("\"Oslo\""), "{body}");
        assert!(body.contains("\"Tokyo\""), "{body}");
        assert!(body.contains("dropped"), "the cost is named: {body}");
    }

    /// M-7's body carries the daemon's own sentence: the block reason is the actionable part, and
    /// inventing a second wording here would let the modal and the refusal disagree.
    #[test]
    fn the_unsupported_body_carries_the_daemons_sentence() {
        let reason = "this node cannot run through a chain; for WARP, use a WireGuard node instead";
        let intercept = ChainIntercept::Unsupported {
            reason: reason.to_owned(),
        };
        assert!(intercept.body().contains(reason));
    }

    /// `R15`: no implementation term reaches an intercept, which is the same rule the prompts and the
    /// footer are held to — and these are on screen in the middle of a flow, where a leak would be
    /// read as an instruction.
    #[test]
    fn no_intercept_mentions_an_implementation_term() {
        let intercepts = [
            ChainIntercept::SwitchPrimary {
                id: ServerId::new(),
                from: "A".to_owned(),
                to: "B".to_owned(),
                quic_over_quic: false,
            },
            ChainIntercept::AuxNeedsPrimary,
            ChainIntercept::ZapretBypasses,
            ChainIntercept::Unsupported {
                reason: "reason".to_owned(),
            },
            ChainIntercept::QuicInChain {
                id: ServerId::new(),
                port: None,
            },
            ChainIntercept::DisconnectPrimary {
                id: ServerId::new(),
                name: "A".to_owned(),
                and_delete: false,
            },
            ChainIntercept::DisconnectPrimary {
                id: ServerId::new(),
                name: "A".to_owned(),
                and_delete: true,
            },
            ChainIntercept::AuxIsPrimary {
                reason: "reason".to_owned(),
            },
        ];
        for intercept in intercepts {
            let text = format!("{}{}", intercept.title(), intercept.body());
            for term in ["chain-in", "chain-hop", "detour", "dialerProxy", "sockopt"] {
                assert!(!text.contains(term), "{term} reached the interface: {text}");
            }
        }
    }

    // ── the QUIC-over-QUIC line (§7.5's last paragraph, `R2`) ───────────────────────────────────

    /// A plan with a Primary and the named AUX members, which is what the line's two ends need.
    fn plan_of(primary: ServerId, aux: Vec<ServerId>) -> DesiredRuntime {
        let mut plan = plan(Some(primary));
        plan.connections
            .extend(aux.into_iter().map(|server_id| RuntimeConnection {
                group_id: GroupId::new(),
                server_id,
                profile_id: ProfileId::new(),
                socks_port: None,
                primary: false,
                share_lan: false,
                parent_port: None,
            }));
        plan
    }

    /// The predicate is **both** ends (`R2`: «в обеих ролях»). The three negative cases are the point:
    /// a single QUIC end is M-10's warning, and a line that fired on it would be a second, weaker copy
    /// of a modal the user has already read.
    #[test]
    fn the_quic_predicate_requires_both_ends() {
        use ProtocolKind::{Hysteria2, Tuic, Vless};
        assert!(quic_over_quic(Some(Hysteria2), [Tuic]));
        assert!(quic_over_quic(Some(Tuic), [Hysteria2, Vless]));
        assert!(
            !quic_over_quic(Some(Hysteria2), [Vless]),
            "a QUIC primary alone is not QUIC over QUIC"
        );
        assert!(
            !quic_over_quic(Some(Vless), [Hysteria2]),
            "a QUIC aux alone is M-10's, not this one"
        );
        assert!(
            !quic_over_quic(None, [Hysteria2]),
            "no primary is not a pairing"
        );
        assert!(
            !quic_over_quic(Some(Hysteria2), []),
            "no AUX is not a pairing"
        );
    }

    /// M-2 carries the line exactly when the plan's two ends are QUIC, and the lookup is read from the
    /// **plan** — which is what makes the answer true at enable time, when nothing is applied yet.
    #[test]
    fn the_enable_prompt_carries_the_quic_line_only_for_a_quic_pairing() {
        let primary = ServerId::new();
        let aux = ServerId::new();
        let snapshot_of = |plan: DesiredRuntime| snapshot(ChainSnapshot::default(), Some(plan));

        let both = snapshot_of(plan_of(primary, vec![aux]));
        let prompt = ChainPrompt::for_press(
            &both,
            &protocols(&[
                (primary, ProtocolKind::Hysteria2),
                (aux, ProtocolKind::Tuic),
            ]),
        );
        assert!(prompt.body.contains("QUIC over QUIC"), "{}", prompt.body);
        assert!(
            prompt.body.contains("restarts the primary"),
            "and nothing else moved"
        );

        let mixed = snapshot_of(plan_of(primary, vec![aux]));
        let prompt = ChainPrompt::for_press(
            &mixed,
            &protocols(&[
                (primary, ProtocolKind::Hysteria2),
                (aux, ProtocolKind::Vless),
            ]),
        );
        assert!(!prompt.body.contains("QUIC over QUIC"), "{}", prompt.body);
    }

    /// M-1 has no primary to pair with and M-3 is a disable, so neither can carry the line — and the
    /// lookup is not even consulted for them.
    #[test]
    fn the_other_prompts_never_carry_the_quic_line() {
        let no_primary = ChainPrompt::for_press(
            &snapshot(ChainSnapshot::default(), None),
            &protocols(&[(ServerId::new(), ProtocolKind::Hysteria2)]),
        );
        assert!(!no_primary.body.contains("QUIC over QUIC"));

        let disable = ChainPrompt::for_press(
            &snapshot(applied(ServerId::new(), Vec::new()), None),
            &protocols(&[]),
        );
        assert!(!disable.body.contains("QUIC over QUIC"));
    }

    /// M-4 carries the **same** line from the **same** constant, so a user who reads it in one modal
    /// and again in the other is told one thing about one pairing.
    #[test]
    fn the_switch_prompt_carries_the_same_quic_line() {
        let with = ChainIntercept::SwitchPrimary {
            id: ServerId::new(),
            from: "Tokyo".to_owned(),
            to: "Oslo".to_owned(),
            quic_over_quic: true,
        };
        assert!(with.body().contains("QUIC over QUIC"), "{}", with.body());

        let without = ChainIntercept::SwitchPrimary {
            id: ServerId::new(),
            from: "Tokyo".to_owned(),
            to: "Oslo".to_owned(),
            quic_over_quic: false,
        };
        assert!(
            !without.body().contains("QUIC over QUIC"),
            "{}",
            without.body()
        );
    }

    // ── M-8 and M-9 (§7.5, §8.3) ────────────────────────────────────────────────────────────────

    /// M-8 names the row and the cost, and confirms.
    #[test]
    fn the_disconnect_prompt_names_the_row_and_its_cost() {
        let intercept = ChainIntercept::DisconnectPrimary {
            id: ServerId::new(),
            name: "Tokyo".to_owned(),
            and_delete: false,
        };
        assert_eq!(intercept.title(), " Disconnect the primary? ");
        assert_eq!(intercept.confirm_label(), Some("disconnect"));
        let body = intercept.body();
        assert!(body.contains("\"Tokyo\""), "{body}");
        assert!(body.contains("AUX server"), "the cost is named: {body}");
        assert!(
            body.contains("stays on as a plan"),
            "the mode survives the disconnect: {body}"
        );
    }

    /// The delete route into M-8 is a different act, so it reads as one: the title, the verb and the
    /// body all say delete rather than disconnect.
    #[test]
    fn the_delete_route_into_m8_is_a_different_title_and_verb() {
        let intercept = ChainIntercept::DisconnectPrimary {
            id: ServerId::new(),
            name: "Tokyo".to_owned(),
            and_delete: true,
        };
        assert_eq!(intercept.title(), " Delete the primary? ");
        assert_eq!(intercept.confirm_label(), Some("delete"));
        assert!(
            intercept.body().contains("Delete \"Tokyo\""),
            "{}",
            intercept.body()
        );
    }

    /// M-9 is a refusal whose body **is** the daemon's sentence, verbatim: the modal and the refusal
    /// cannot describe the same block differently if the modal has nothing of its own to say.
    #[test]
    fn m9_is_a_refusal_that_carries_the_daemons_sentence() {
        let reason = "A chain of one server gives no benefit. Use another server as the AUX channel, \
                      or disconnect the primary first.";
        let intercept = ChainIntercept::AuxIsPrimary {
            reason: reason.to_owned(),
        };
        assert_eq!(intercept.title(), " This server is the primary ");
        assert_eq!(intercept.confirm_label(), None);
        assert_eq!(intercept.body(), reason);
        assert!(!intercept.is_actionable());
    }
}
