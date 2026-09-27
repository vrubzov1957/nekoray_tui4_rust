# ADR-0027: The zapret raw-tier plane — one plane, three engines, one active strategy

Status: Accepted
Date: 2026-09-26

## Context

Base Handbook §25 rule 13 fixes the runtime as **three** independently planned and supervised planes:
Primary, TUN and AUX. `crates/neko-domain/src/runtime.rs` encodes exactly that
(`RuntimeSlot { Primary, Tun, Aux }`, `SlotStates { primary, tun, aux }`), and the coordinator owns one
`Option<RunningSlot>` per plane.

The Zapret Handbook §11.1 adds a plane that is not one of the three:

```text
Primary | privileged TUN sidecar | AUX | System proxy | Zapret raw-tier   ← NEW
```

A fourth supervised plane is a change to rule 13, so it cannot be introduced as an implementation detail
of one PR. This ADR is that change, and it is the prerequisite §4 names for Bootstrap Z3.

Three properties make the new plane genuinely different from the existing three, and each one is a reason
the existing machinery cannot simply absorb it:

1. **It owns no socket and no port.** `WinDivert`, `NFQUEUE` and `pf` operate at the packet level, below the
   layer at which "a proxy port" exists. The three existing planes are separated because they compete for
   sockets, ports and the local SOCKS endpoint; the zapret plane competes for none of them, so the
   existing "resolve → plan → bind → preflight → ready" slot lifecycle does not describe it. Its only
   interaction with the other planes is a *packet-level* one, and that is exactly what mutual exclusion
   has to express.
2. **Its engine is a vendored third-party program, not our config format.** The other planes hand a
   generated sing-box config to a binary we only invoke. The zapret plane hands a *different* artifact to a
   *different* binary on each OS (argv for `nfqws`/`winws`, a TOML file for `zapretd`), and the artifact's
   shape is a hard contract with that program's loader — Z2 established that `zapretd` fails the whole load
   on any undeclared TOML key.
3. **The database, not the desired-runtime record, is the source of truth for what is active.** The
   handbook §7.1 puts a `idx_zapret_strategies_one_active` unique index on `zapret_strategies`, so "at most
   one active strategy per machine" is enforced by a schema constraint rather than by a desired-state
   reducer. The plane therefore has to agree with a database invariant, not only with an in-memory plan.

The plane also has to satisfy four rules that already exist and are not negotiable: §25 rule 1 (no engine
is rewritten in Rust), §25 rule 2 (`unsafe_code = "forbid"` is not relaxed), §25 rule 5 (`Enable` never
degrades silently) and §1 п.7 (never reuse upstream `zapret-for-mac` paths).

## Decision

1. **The runtime gains a fourth plane, `RuntimeSlot::Zapret`, and rule 13 is extended to four planes.**
   `Primary`, `TUN`, `AUX` and `Zapret` are independently planned and supervised. `System proxy` is not a
   plane in this sense and remains as it is — it is a state toggle with snapshot/restore, not a supervised
   process, and §11.1 lists it only to show where the new plane sits. The zapret plane holds at most one
   running engine at a time and never routes through Primary's local SOCKS endpoint.

2. **One plane, three engines, selected by platform — never by user choice.** `RawEngineKind` already has
   exactly three variants (`Winws`, `Nfqws`, `Zapretd`), one per OS, and the plane resolves the one that
   matches the host. There is no user-facing engine picker, because the engines are not interchangeable:
   each one's artifact format is fixed by its own upstream. `CompileTarget { WinwsArgv, NfqwsArgv,
   ZapretdToml }` and `RawEngineKind` therefore stay in 1:1 correspondence, and the compiler's target is
   derived from the resolved engine rather than passed in independently — a mismatch between them is a
   programming error, not a user error, and is rejected before any process is started.

3. **The compiler is a pure function over the IR with one entry point, and it reports *all*
   incompatibilities.** Per §11.2:
   `compile(spec, target) -> Result<CompiledZapretConfig, CompileError>` where
   `CompileError { incompatible: Vec<IncompatibleField> }` and
   `IncompatibleField { profile, op, reason }`. Returning every incompatibility rather than the first is a
   deliberate requirement: the caller (`Enable`) decides whether to refuse or to warn, and it cannot make
   that decision from a truncated list. The compiler performs no I/O — writing the TOML file is the
   supervisor's job — which keeps every target golden-testable without root, on any host.

4. **`Enable` performs a capability preflight and refuses rather than degrading.** In order: load the spec;
   resolve the engine for the host; compute the required platform bit; if the spec's derived platform mask
   lacks it, return `ZapretCapabilityUnsupported` for a `RawRequired` strategy (hard refusal) and warn but
   continue for a `RawSupported` one; compile; start the supervisor; and only then persist
   `zapret_set_active` in the same logical operation, so a failed start never leaves the database pointing
   at a strategy that is not running. There is no automatic fallback from `RawRequired` to the degraded
   macOS `proxy` transport.

5. **Mutual exclusion with TUN is explicit on Windows and Linux, and interface-aware on macOS.**
   On Windows and Linux, activating the zapret plane while a TUN profile is active is refused, and
   activating a TUN profile while the zapret plane is active is refused symmetrically; neither direction
   silently stops the other plane. On macOS the two can coexist because `zapretd` accepts an explicit
   excluded-interface list, and the plane passes our TUN interface through it.

   > **Corrected by ADR-0030.** The macOS half of this decision does not hold: the pinned upstream
   > (`naladwepo/zapret-for-mac` v0.2.0) has no `--exclude-if` flag, and its actual gate is whether a
   > tunnel holds the IPv4 default route — which our own `auto_route: true` TUN profile is. The
   > exclusion is now uniform on all three platforms. The rest of this decision (symmetry, and the
   > choice of `ZapretMutualExclusionTun` over `RuntimeConflict`) stands unchanged.

   The refusal uses `ErrorCode::ZapretMutualExclusionTun`. The handbook names two codes for this one
   situation — §1 п.11 and §9.3 step 6 say `RuntimeConflict`, §9.6 defines the dedicated
   `ZapretMutualExclusionTun` for it — and this ADR resolves that in favour of the specific code, because
   the generic code discards the reason and §9.6 is the section whose whole purpose is the zapret error
   contract. Both map to the same HTTP status in `neko-api`, so a client that treats them alike is
   unaffected.

6. **The privilege boundary is crossed by the engine and by nothing else.** Only the zapret engine runs
   elevated; the TUI, the daemon, Primary and AUX stay unprivileged. On Linux the engine gets its own
   private capability copy of its binary, obtained by generalising ADR-0014's existing mechanism rather
   than by writing a second one — the copy is per-engine and is **never** the binary that Primary or AUX
   execute, preserving the plane separation that ADR-0014 was written to protect. On Windows the engine is
   a per-session elevated sidecar through the existing helper boundary. On macOS the engine is a
   system-scoped daemon with its own label, socket and pf anchor (§1 п.7), and stopping the plane means
   returning that daemon to idle, never uninstalling it.

7. **No engine is rewritten in Rust, and `unsafe_code = "forbid"` is not relaxed.** All three engines stay
   vendored upstream programs pinned by tag and checksum. No file under `neko-runtime::zapret` or
   `neko-platform::zapret_daemon` contains `unsafe`. Nothing in this plane parses or constructs packets in
   Rust; that work is delegated to the engines, which is the entire reason they are vendored.

8. **The plane is supervised through one contract, and its health is never inferred from "the process is
   alive".** §11.4's `ZapretEngineSupervisor` (`start`/`stop`/`health`) has one implementation per engine.
   A process that is running but whose engine reports a version mismatch against the pin, or whose
   readiness handshake failed, is `Degraded { reason }`, not `Running`.

## Consequences

- `RuntimeSlot` and `SlotStates` gain a `Zapret` variant and a `zapret` field. Both are serialized into
  `RuntimeSnapshot` and carried by events, so this is a wire-visible addition. It is additive — the three
  existing fields keep their names and meaning — but every exhaustive match on `RuntimeSlot` in the
  workspace must handle the new variant, which is the intended forcing function.
- The plane does not appear in `DesiredRuntime`. That structure describes the Primary/TUN/AUX plan, and the
  active strategy is a database fact (§7.1). The coordinator therefore has two sources of desired state,
  and the ADR fixes the boundary between them: the database says *which strategy*, the plan says *how the
  three socket-owning planes are configured*. Crash recovery re-reads the database, not a plan hash.
- A `zapret` group is never planned together with a TUN profile on Windows or Linux. This makes the
  mutual-exclusion rule a coordinator-level check rather than a UI-level one, so the API and the TUI cannot
  diverge on it.
- Because the compiler is pure and reports all incompatibilities, every platform's compile path is
  unit-testable on any host, including a macOS host with no Linux engine installed. This is what allows
  Z3's Linux work to be developed and reviewed on the machine this repository is being built on.
- The version pin becomes load-bearing: `zapretd`'s ctl protocol and TOML schema, `nfqws`' flag set and
  `winws`' flag set are all contracts with a specific upstream revision. §22.2's rule that a pin bump is
  its own PR, never bundled with feature work, now applies to three pins instead of one.
- Adding a plane raises the number of processes the coordinator can have alive at once, so §25 rule 11's
  bounded-concurrency requirement now covers four planes. Each plane still owns at most one process.
- The degraded macOS `proxy` transport remains unimplemented, and `Enable` never selects it. A strategy
  that needs injection on a host where only `proxy` is available is refused with a message naming the
  technique, not silently degraded into something that appears to work.
