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
mod tests;
