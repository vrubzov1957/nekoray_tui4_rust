# nekotui-rs — iteration 33 report (a service is whole, partly or absent; and the zapret2 flakiness is the address, not the engine)

**Status: SUCCESS — the flakiness is explained, it is not the engine, and it is no longer destructive.**

The maintainer's request:

> «и немного поправь код — почему-то flaky тесты zapret2 стратегий: то открывает ютуб, то нет, хотя
> zapret1 стабильнее. По замерам флоки эти даже когда в тестах пропадает ютуб — в браузере работает.
> Сможешь улучшить?»

and then, narrowing it:

> «может, если редиректор ютуба блокируется, тестер может учитывать это и, например, вместо `Y` писать
> `y` в отчёте тестера в таблице. Оцени и подумай; если непонятно, почему запрет2 именно нестабилен,
> что у нас не так блокирует и почему запрет1 стабилен в этом плане — какие-то отличия, может, опыт из
> запрет1 можем аккуратно пофиксить».

**Short answer.** `redirector.googlevideo.com` is the only one of the nine probe targets that resolves to
a **single** address, and that address is drawn at random from a pool of at least six — one of which,
`64.233.163.198`, is unreachable from this network **with no strategy involved at all**. Both engines
behave identically on it; the apparent zapret1/zapret2 difference is the two exit containers having
separate resolver caches. There is nothing to fix in the pack, and ADR-0089 stands. What *was* wrong was
the badge: `clear_groups` required **all four** YouTube endpoints, so one endpoint's lottery decided
whether the group was named at all, and `8/9` with YouTube three-quarters served rendered identically to
`8/9` with YouTube entirely cut. The maintainer's own `y` proposal is implemented: a service is now
**whole** (uppercase), **partly** (lowercase) or **absent** (neither). Live, four consecutive runs of
`2:general ALT` now read:

```
test     unreachable — 8/9 endpoints answered, 1 cut
  cut      YouTube      youtube-video-redirect   -        5002ms       0B  attempt 2: operation timed out
groups   whole: Discord, Google, Cloudflare · partly: YouTube
```

---

## 1. The measurement

### 1.1 The control: the direct path with no proxy

TUN off, DPI active, three probes each, no proxy. This is what makes the target set a measurement rather
than a ping — the seven Discord/YouTube endpoints must fail without a strategy, and the two controls must
not.

| endpoint | direct | through a working exit |
|---|---|---|
| `discord.com`, `gateway.discord.gg`, `cdn.discordapp.com` | `000` ×3 | `200`/`404`/`403` |
| `www.youtube.com`, `youtu.be`, `i.ytimg.com`, `redirector.googlevideo.com` | `000` ×3 | `200`/`303`/`404`/`404` |
| `www.google.com`, `www.cloudflare.com` | `200` ×3 | `200` |

### 1.2 Two exits, side by side

| exit | strategy | port |
|---|---|---|
| z2 | `2:general ALT [flowseal]` | `127.0.0.1:2081` |
| z1 | `1:general ALT12 [flowseal]` | `127.0.0.1:2082` |

### 1.3 `redirector.googlevideo.com` is the only target that is a lottery

Eight resolutions of each name, from inside the exit:

| name | addresses per resolution | distinct answers over 8 resolutions |
|---|---|---|
| `redirector.googlevideo.com` | **1** | **6** |
| `i.ytimg.com` | 11–15 | 11–15 |
| `youtu.be` | 4 | 5 prefix variants |
| `www.google.com` | 8 | 1 set |
| `www.cloudflare.com` | 2 | 1 set |

The six: `108.177.14.198`, `173.194.73.198`, `64.233.161.198`, `64.233.162.198`, `64.233.163.198`,
`74.125.131.198`; the name CNAMEs to `wide-youtube.l.google.com`. Every *other* target returns several
addresses, and a client walks them in turn. This one returns exactly one, so there is no second chance.

### 1.4 One address in that pool is dead, and it is dead for everybody

Literal IPs, so no name resolution is involved. Three probes each:

| address | direct from the host | through the z1 exit | through the z2 exit |
|---|---|---|---|
| `74.125.205.198` | `301` 0.14 s ×2 | `301` ×3 | `301` ×3 |
| `64.233.163.198` | **timeout** ×2 | **timeout** ×3 | **timeout** ×3 |
| `108.177.14.198` | `301` 0.13 s ×2 | `301` ×3 | `301` ×3 |

**This is the answer to "почему запрет2 именно нестабилен".** It is not. The same three literal
addresses give the same three results through both exits at the same instant.

### 1.5 Why the interleaved run *looked* like an engine difference

```
redirector.googlevideo.com, 20 probes, alternating z1 then z2, 5 s budget
z1: 20/20  oooooooooooooooooooo
z2: 15/20  ooooo.o.oooo.o.oooo.
yt3.ggpht.com, 12 probes, alternating, same run
z1: 12/12   z2: 12/12
```

The exits are separate containers with **separate resolver caches**, so alternating the probes does not
alternate the addresses — each container rolls its own dice. A target with a stable address set
(`yt3.ggpht.com`) is 12/12 on both. §1.4 is the experiment that removes the doubt, because it takes the
resolver out of the picture entirely.

### 1.6 Neither a longer budget nor a retry rescues it

* At a 20 s budget `redirector.googlevideo.com` still hung the full 20 s (4/4 rounds) while every other
  endpoint answered in 0.10–1.03 s. When it does answer it answers in 0.12–0.22 s — the failures are
  **hard hangs**, not slow responses.
* The route is `socks5h`, so resolution happens **inside** the exit; `ATTEMPTS_PER_TARGET = 2`
  re-resolves through the same cache and gets the same dead address. The live runs show this: every one
  reports `attempt 2: operation timed out`.

### 1.7 The flap, in one session, on one exit

`redirector.googlevideo.com` through the z2 exit, in order: `4/6`, `0/6`, `0/8`, `0/4`, `11/12`, `15/20`.
Same exit, same strategy, minutes apart.

---

## 2. What upstream actually does, for comparison

`Flowseal/zapret-discord-youtube` runs **two** suites and never mixes them.

* `utils/targets.txt` is the **standard** suite: 12 URL targets (the nine here plus `updates.discord.com`,
  `www.gstatic.com`, `cdnjs.cloudflare.com`) plus four ping-only DNS entries. It is probed with
  `curl -I` — a **HEAD**, no `Range` — at `$standardCurlTimeout = 4` and `--connect-timeout 2`, running
  three sub-tests per URL (`--http1.1`, TLS 1.2, TLS 1.3). Its analytics are token counts
  (`HTTP OK: n, ERR: n, UNSUP: n`); it never produces a per-strategy `9/9`.
* The **DPI** suite is a *different host set*, fetched live from `hyperion-cs.github.io/dpi-checkers`, and
  it is the one that uses a ranged request — a 64 KiB **POST** of random bytes at `$dpiTimeoutSeconds =
  5`, judged `LIKELY_BLOCKED` when `upBytes > 0 && downBytes == 0 && time >= timeout && exit != 0`.

Our `MVP_TARGETS` takes the **targets** from the first suite and the **method** from the second. That
fusion is ours, it is deliberate, and `tester.rs` already says why (a HEAD reports `Reachable` for a
connection cut after the `ClientHello`, which is the exact failure this subsystem exists to defeat). It
is recorded here because it is worth knowing when comparing our numbers to upstream's.

---

## 3. What was decided

Full reasoning in `docs/adr/ADR-0093-a-service-is-whole-partly-or-absent.md`. In brief:

1. **A service is reported in one of three states.** `ZapretTestDegree` gains `partial_groups` — the
   groups that answered at least one endpoint but not all, disjoint from `clear_groups` by construction
   (both are built in one pass, by a `match` whose arms are the three cases). The badge renders whole
   services uppercase and partial ones lowercase: `8/9 D+G+C y`.
2. **`redirector.googlevideo.com` stays in `MVP_TARGETS`.** A swap was measured and works
   (`yt3.ggpht.com` 12/12 through both exits, `i.ytimg.com` 12/12, `m.youtube.com` 12/12/11/12,
   `music.youtube.com` 12/12/10/12, `s.ytimg.com` 1/8) and was still rejected: it fixes the symptom for
   one name, and the next rotating-anycast target would reintroduce exactly this. The target is
   upstream's own, it is covered by the strategy's YouTube hostlist (`wide-youtube.l.google.com` is in
   `youtube.txt`), and it is blocked on the direct path — so it is a real measurement, and it is the
   only probe of the video plane.
3. **Nothing in the zapret2 pack changes.** ADR-0089 stands.
4. **`PROBE_TIMEOUT` stays at 5 s.** The reference tester's value is a deliberate calibration and §1.6
   says a larger budget buys nothing.
5. **The retry stays a second wave** (every first attempt before any retry), so a retry is a second
   sample of a burst rather than a repeat of the first sample's conditions. The code says explicitly
   that this does **not** rescue the dead-address case.

### Alternatives rejected

| alternative | why |
|---|---|
| Swap the target for a stable host | Fixes the symptom for one name; the three-state badge fixes the reporting for every name, including ones nobody has measured. |
| Change `clear_groups` to a quorum (3 of 4) | Would report a group with a genuinely blocked endpoint as working — the optimistic reading §25 forbids. |
| Make the probe resolve and pin an address | The route is `socks5h` precisely so resolution happens inside the exit (ADR-0044). Moving it to the host makes the probe measure the host's DNS, not the exit's path. |
| Give the retry a longer budget | 20 s did not clear the hang; it would only make a blocked strategy's sweep four times slower. |
| Raise `ATTEMPTS_PER_TARGET` | The resolver cache pins the address across attempts seconds apart, so a third attempt is the same coin. |

---

## 4. Files

| path | what and why |
|---|---|
| `crates/neko-domain/src/zapret.rs` | `ZapretTestDegree` gains `partial_groups`. Doc explains the three states and why the distinction is data rather than a rendering rule — the TUI holds no probe results, so it *cannot* derive "some" from `answered`/`total`/`clear_groups`. |
| `crates/neko-runtime/src/zapret/tester.rs` | `degree()` classifies each group once via `match (answered, total)` into clear / partial / neither. Guard tests extended with the partial case, the leading-target case, and a whole-group-cut case asserting the group is in **neither** list. `probe_all`/`probe_wave`/`probe_once` (the wave restructure) kept and re-verified. |
| `crates/neko-store/migrations/0013_zapret_partial_groups.sql` | New. `ALTER TABLE zapret_strategies ADD COLUMN test_partial_groups TEXT NOT NULL DEFAULT ''`, with the reasoning for a second column rather than a re-reading of the first. |
| `crates/neko-store/src/migrations.rs` | `MIGRATION_13`, `CURRENT_SCHEMA_VERSION` 12 → 13, the `if current < 13` block, an `open_v12` fixture, and `upgrading_a_v12_database_adds_the_partial_group_list`. |
| `crates/neko-store/src/zapret.rs` | Column added to `ZAPRET_SUMMARY_COLUMNS`, read at index 13, both lists decoded through one encoder. `clear_groups_to_db`/`from_db` renamed `group_list_to_db`/`from_db`. |
| `crates/neko-store/src/actor.rs` | `zapret_record_test` writes both lists; `test_degree_partial` helper; new end-to-end test `a_partly_answered_service_survives_the_round_trip_in_its_own_column`, which fails if the two lists ever share a column. |
| `crates/neko-tui/src/table.rs` | `clear_group_badge` → `group_badge(clear, partial)`. Tests updated and extended, including `a_service_that_answered_nothing_is_named_in_neither_case`. |
| `bins/nekotui/src/zapret.rs` | The report gains a `groups  whole: … · partly: …` line, by name rather than by initial so the CLI is not a second copy of the TUI's initials rule. |
| `scripts/verify-static.py` | Two invariants hard-coded `CURRENT_SCHEMA_VERSION: i64 = 12` while the comment beside one claimed the number was "read from the source rather than restated here". Both now call a new `schema_step_is_current`, which parses the constant, asserts it equals the highest registered `MIGRATION_n`, **and** asserts a `.sql` file exists for it. |
| `docs/adr/ADR-0093-a-service-is-whole-partly-or-absent.md` | New. |
| `docs/working/nekotui-rs-iteration-33-working.md` | New. The evidence behind the ADR. |
| `CHANGELOG.md` | `## Unreleased — iteration 33`. |

**Not changed, deliberately:** `MVP_TARGETS` (nine targets, same URLs), `PROBE_TIMEOUT` (5 s),
`PROBE_RANGE_BYTES`, `ATTEMPTS_PER_TARGET` (2), `MIN_INTERVAL_PER_STRATEGY`, and every byte of
`fixtures/zapret2` and `packaging/zapret-pack`.

---

## 5. Checks

| command | result |
|---|---|
| `cargo fmt --all -- --check` | **passed** (clean) |
| `cargo check --workspace --all-targets --all-features --locked` | **passed** (clean, warning-free) |
| `cargo test --workspace --locked --no-fail-fast` | **926 passed / 2 failed / 1 ignored**. The two are `neko-platform::identity`'s `the_running_process_has_a_creation_time_identity` and `a_pid_no_process_can_hold_is_gone`, both failing with `ps failed: Operation not permitted` — the documented sandbox pair, unchanged from iteration 30's baseline (~895/2/1) and iteration 32's (922/2/1). +4 tests, same 2 known failures. |
| `python3 scripts/verify-static.py` | **173 passed / 1 failed**. The one is the known "repository has no generated build caches" check (`dist`, `target`, `.git` are present in this workspace). Before the two verifier fixes above it was 171/3. |
| `python3 scripts/verify-z2-apply.py` | **passed** — 19/19 exported, **165/165 profiles token-identical, 0 substantive differences** (unchanged, as expected). |
| `just zapret-pack-check` | **passed** — `fixtures/zapret2/ir` up to date (19 files); `pack-v1.jsonl.deflate` up to date (19 strategies, 59 assets, 0 excluded, 110275 bytes). |
| Live end-to-end | **passed** — see §7. |

---

## 6. Known limitations

1. **`y` still moves to `Y` and back on zapret2 rows**, because the underlying observation does. That is
   now a legible downgrade rather than a disappearing badge, and it is a statement about the path, not
   about the engine.
2. **`i.ytimg.com` and `www.youtube.com` are not perfectly stable either** — `i.ytimg.com` scored `1/6`
   in one matrix and `12/12` in another; `www.youtube.com` lost one round of six. Both return several
   addresses, so a client walks them, which is the whole difference from `redirector.googlevideo.com`.
   The three-state badge covers this too, but it is not a claim that they never flap.
3. **The dead address may leave the rotation.** `64.233.163.198` is unreachable from this network today;
   nothing guarantees it stays in the pool, and nothing guarantees its replacement is not also dead.
4. **The `attempt 2` note is the only visible sign of the retry**, and on the dead-address case it is
   always there. A reader who does not know §1.6 could read "attempt 2: operation timed out" as
   congestion rather than as a dead address.
5. **`neko-platform::identity`'s two tests need `/bin/ps`**, which this sandbox refuses. Environmental,
   not new.

---

## 7. How to reproduce

### The exits

```sh
export PATH="/usr/local/bin:/opt/homebrew/bin:$PATH"   # docker is at /usr/local/bin/docker
export DOCKER_HOST=unix:///Users/user/.colima/default/docker.sock

./target/debug/nekotui zapret exit up '2:general ALT [flowseal]'   --port 2081
./target/debug/nekotui zapret exit up '1:general ALT12 [flowseal]' --port 2082
```

A non-AUX port is refused (`9101 is not a zapret exit port`); the AUX block is `2081..=2095`. A `PATH`
without `/usr/local/bin` makes `nekotui` report `no container runtime found (tried docker)`.

### The measurement, per endpoint

```sh
probe() { curl -sS -o /dev/null --max-time "$3" -w '%{http_code} %{time_total}\n' \
            -H 'Range: bytes=0-65535' --proxy "socks5h://127.0.0.1:$2" "$1"; }

# The direct control (TUN off):
probe https://www.youtube.com/ ...            # 000 — blocked
probe https://www.google.com/                # 200 — not blocked

# Through an exit:
probe https://redirector.googlevideo.com/ 2081 5   # 404 in ~0.15 s, or 000 after exactly 5.00 s
```

macOS `curl` has no `--socks5h`; use `--proxy 'socks5h://127.0.0.1:PORT'`.

### The experiment that removes the resolver

```sh
for ip in 74.125.205.198 64.233.163.198 108.177.14.198; do
  curl -sS -o /dev/null -k --max-time 8 -w "$ip %{http_code}\n" \
    --proxy socks5h://127.0.0.1:2081 "https://$ip/"
done
# 301 / timeout / 301 — identical through 2082.
```

### The end-to-end run

```sh
./target/debug/nekotui zapret test '2:general ALT [flowseal]' --refresh
```

Four consecutive runs, 2026-10-07:

```
test     unreachable — 8/9 endpoints answered, 1 cut
  cut      YouTube      youtube-video-redirect   -        5002ms       0B  attempt 2: operation timed out
groups   whole: Discord, Google, Cloudflare · partly: YouTube
```

and one run at `9/9`, where the line reads
`groups   whole: Discord, YouTube, Google, Cloudflare · partly: none` and three endpoints answered on
`attempt 2`.

### Tear-down

```sh
./target/debug/nekotui zapret exit down
```

---

## 8. What the next iteration needs

1. **Decide whether the `y`/`Y` movement is acceptable.** If it is judged worse than the lost video-plane
   probe, §3.2's swap is measured and available: `yt3.ggpht.com` is in the strategy's own `youtube.txt`
   and scored 12/12 through both engines. This is the one open decision this iteration deliberately did
   not take.
2. **`neko-platform::identity`'s two tests need `/bin/ps`.** They are the only failures in the suite and
   they have been for at least four iterations; either the sandbox needs an allowance or the tests need a
   seam.
3. **`plan_test_route` still reuses an exit by `(strategy, engine)`, which is not unique across
   `NEKOTUI_HOME`s** (carried from iteration 30's HEADLINE 8). A probe left behind by one home serves
   another home's test. It is why every measurement in this iteration was preceded by
   `docker ps -aq --filter "name=nekotui-zapret-exit-" | xargs -r docker rm -f`, and the fix — putting
   the home into the exit's identity — is a decision with its own ADR.
4. **The failure reason is still not persisted.** The CLI shows `attempt 2: operation timed out`; the TUI
   cannot. A stored `error` or `cut` row still cannot say *why*. Carried from iteration 32.
