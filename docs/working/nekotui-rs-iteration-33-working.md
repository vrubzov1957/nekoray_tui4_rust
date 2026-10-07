# nekotui-rs — iteration 33 working notes (the zapret2 test flakiness)

Scratch notes for the iteration that answers the maintainer's request:

> «и немного поправь код — почему-то flaky тесты zapret2 стратегий: то открывает ютуб, то нет, хотя
> zapret1 стабильнее. По замерам флоки эти даже когда в тестах пропадает ютуб — в браузере работает.
> Сможешь улучшить?»
>
> and later: «может если редиректор ютуба блокируется, тестер может учитывать это и, например, вместо `Y`
> писать `y` в отчёте тестера в таблице. … если непонятно, почему запрет2 именно нестабилен, что у нас
> не так блокирует и почему запрет1 стабилен — какие-то отличия, может опыт из запрет1 можем аккуратно
> пофиксить».

The deliverable is ADR-0093 plus the code in §4. This file is the evidence behind it.

---

## 1. Facts

**F1. The direct path is a clean baseline.** With TUN off (DPI active) and no proxy, three probes each:
every Discord host and every YouTube host returned `000`; `www.google.com` and `www.cloudflare.com`
returned `200`. So the nine targets split into **two controls that must always answer** (Google,
Cloudflare) and **seven endpoints that only answer through a working strategy**. This is what makes the
target set a measurement rather than a ping.

**F2. Two exits were held open side by side for the whole investigation.**

| exit | strategy | port |
|---|---|---|
| z2 | `2:general ALT [flowseal]` | `127.0.0.1:2081` |
| z1 | `1:general ALT12 [flowseal]` | `127.0.0.1:2082` |

`NEKOTUI_CTR_RUNTIME`/`DOCKER_HOST` point at Colima; `docker` is at `/usr/local/bin/docker`, which is
**not** on this shell's default `PATH` — a bare `export PATH="/opt/homebrew/bin:$PATH"` is not enough and
produces `no container runtime found (tried docker)` from `nekotui`. `zapret exit up` also refuses a
non-AUX port (`9101 is not a zapret exit port`); the AUX block is `2081..=2095`.

**F3. `redirector.googlevideo.com` is the only target that resolves to a single rotating address.** Eight
resolutions of each name from inside the exit:

| name | addresses per resolution | distinct answers over 8 resolutions |
|---|---|---|
| `redirector.googlevideo.com` | **1** | **6** |
| `i.ytimg.com` | 11–15 | 11–15 |
| `youtu.be` | 4 | 5 prefix variants |
| `www.youtube.com` | — | (`getent` returned nothing; `curl` works, so this is an NSS quirk, not a DNS one) |
| `www.google.com` | 8 | 1 set |
| `www.cloudflare.com` | 2 | 1 set |

The six: `108.177.14.198`, `173.194.73.198`, `64.233.161.198`, `64.233.162.198`, `64.233.163.198`,
`74.125.131.198`. The name CNAMEs to `wide-youtube.l.google.com`.

**F4. One address in that pool is dead, and it is dead for everybody.** Literal IPs, so no name
resolution is involved:

| address | direct from host | through z1 (2082) | through z2 (2081) |
|---|---|---|---|
| `74.125.205.198` | `301` 0.14 s ×2 | `301` ×3 | `301` ×3 |
| `64.233.163.198` | **timeout** ×2 | **timeout** ×3 | **timeout** ×3 |
| `108.177.14.198` | `301` 0.13 s ×2 | `301` ×3 | `301` ×3 |

**F5. There is therefore no zapret1/zapret2 difference on this endpoint.** The same three literal
addresses give the same three results through both exits, at the same instant. The measurement that
*looked* like a difference:

```
redirector.googlevideo.com, 20 probes, alternating z1 then z2, 5 s budget
z1: 20/20  oooooooooooooooooooo
z2: 15/20  ooooo.o.oooo.o.oooo.
yt3.ggpht.com, 12 probes, alternating, same run
z1: 12/12   z2: 12/12
```

is explained by the exits having **separate resolver caches**: each container rolls its own dice, so
alternating the probes does not alternate the addresses. `yt3.ggpht.com` — a stable address set — is
12/12 on both.

**F6. Neither a longer budget nor a retry rescues it.**

- At a 20 s budget `redirector.googlevideo.com` still hung the full 20 s (4/4 rounds), while every other
  endpoint answered in 0.10–1.03 s. When it does answer it answers in 0.12–0.22 s, so the failures are
  **hard hangs**, not slow responses.
- The route is `socks5h`, so resolution happens **inside** the exit; `ATTEMPTS_PER_TARGET = 2`
  re-resolves through the same cache and gets the same dead address.

**F7. The flap is visible in a single session on one exit.** `redirector.googlevideo.com` through the z2
exit scored, in order: `4/6`, `0/6`, `0/8`, `0/4`, `11/12`, `15/20`. Same exit, same strategy, minutes
apart.

**F8. `i.ytimg.com` and `www.youtube.com` are not stable either, but far less so.** `i.ytimg.com` scored
`1/6` in one matrix and `12/12` in another; `www.youtube.com` lost one round of six. Both return several
addresses, so a client walks them — which is the whole difference from `redirector.googlevideo.com`.

**F9. Upstream runs two suites and never mixes them.** `Flowseal/zapret-discord-youtube`:

- `utils/targets.txt` is the **standard** suite: 12 URL targets (the nine here plus `updates.discord.com`,
  `www.gstatic.com`, `cdnjs.cloudflare.com`) plus four ping-only DNS entries. It is probed with
  `curl -I` — a **HEAD**, no `Range` — at `$standardCurlTimeout = 4` and `--connect-timeout 2`, and it
  runs three sub-tests per URL (`--http1.1`, TLS 1.2, TLS 1.3). Its analytics are token counts
  (`HTTP OK: n, ERR: n, UNSUP: n`), never a per-strategy `9/9`.
- The **DPI** suite is a different host set, fetched live from `hyperion-cs.github.io/dpi-checkers`, and
  it is the one that uses a ranged request — a 64 KiB **POST** of random bytes at
  `$dpiTimeoutSeconds = 5`, judged `LIKELY_BLOCKED` when `upBytes > 0 && downBytes == 0 && time >=
  timeout && exit != 0`.

Our `MVP_TARGETS` takes the **targets** from the first suite and the **method** from the second. That
fusion is deliberate and documented in `tester.rs` (a HEAD would report `Reachable` for a connection cut
after the `ClientHello`, which is the exact failure the subsystem exists to defeat), but it is ours and
not upstream's — worth knowing when comparing our numbers to theirs.

**F10. `yt3.ggpht.com` is in the strategy's own YouTube hostlist.** `youtube.txt` (21 entries, staged into
the exit as `assets/youtube.txt`) contains `ggpht.com` on line 3, alongside `wide-youtube.l.google.com`
— so both the incumbent target and the candidate are covered by the profile, and the difference between
them is address stability, not coverage.

**F11. z1 covers the video plane through a hostlist entry, z2 through `--hostlist-domains`.**

| engine | how `googlevideo.com` is matched |
|---|---|
| z1 `general ALT12` | `--hostlist=list-google.txt`, which contains `googlevideo.com`, `yt3.ggpht.com`, `wide-youtube.l.google.com` |
| z2 `general ALT` | `--hostlist-domains=googlevideo.com`, plus `--hostlist=youtube.txt` |

Both are valid coverage. Per F5 there is no measured consequence, and per ADR-0089 neither may be
patched.

**F12. A candidate swap was measured and works, and was still rejected.** 12 tries each through both
exits at 5 s:

| candidate | z1 | z2 | blocked on the direct path |
|---|---|---|---|
| `yt3.ggpht.com` | 12/12 | 12/12 | yes (`000` ×3) |
| `i.ytimg.com` (incumbent) | 12/12 | 12/12 | yes |
| `m.youtube.com` | 12/12 | 11/12 | yes |
| `music.youtube.com` | 12/12 | 10/12 | yes |
| `s.ytimg.com` | — | 1/8 | yes |
| `redirector.googlevideo.com` (incumbent) | 20/20 | 15/20 | yes |

See ADR-0093 for why the swap was not taken: it fixes the symptom for one name, and the three-state
badge fixes the reporting for every name including the ones nobody has measured.

**F13. The user's `y` idea is implementable exactly as proposed, and needs a column.** The TUI holds no
probe results, so it cannot derive "some but not all" from `answered`/`total`/`clear_groups`. The state
has to be recorded by the runtime while it still has the probes.

---

## 2. What was changed

| path | what and why |
|---|---|
| `crates/neko-domain/src/zapret.rs` | `ZapretTestDegree` gains `partial_groups`. Doc explains the three states and why the split is data rather than a rendering rule. |
| `crates/neko-runtime/src/zapret/tester.rs` | `degree()` classifies each group once, by `match (answered, total)`, into clear / partial / neither. Guard tests extended: the partial case, the leading-target case, and a whole-group-cut case asserting the group is in **neither** list. `probe_all`/`probe_wave`/`probe_once` (the wave restructure, carried over from the previous session and re-verified) keep the retry as a second sample. |
| `crates/neko-store/migrations/0013_zapret_partial_groups.sql` | New. `ALTER TABLE zapret_strategies ADD COLUMN test_partial_groups TEXT NOT NULL DEFAULT ''`. |
| `crates/neko-store/src/migrations.rs` | `MIGRATION_13`, `CURRENT_SCHEMA_VERSION` 12 → 13, the `if current < 13` block, an `open_v12` fixture and `upgrading_a_v12_database_adds_the_partial_group_list`. |
| `crates/neko-store/src/zapret.rs` | Column added to `ZAPRET_SUMMARY_COLUMNS`, read at index 13, both lists decoded. `clear_groups_to_db`/`from_db` renamed `group_list_to_db`/`group_list_from_db` — one encoding now serves two columns. |
| `crates/neko-store/src/actor.rs` | `zapret_record_test` writes both lists. `test_degree_partial` helper. New end-to-end test `a_partly_answered_service_survives_the_round_trip_in_its_own_column`, which fails if the two lists ever share a column. |
| `crates/neko-tui/src/table.rs` | `clear_group_badge` → `group_badge(clear, partial)`: uppercase for whole, lowercase for partial, whole first. Tests updated and extended. |
| `bins/nekotui/src/zapret.rs` | The report gains a `groups  whole: … · partly: …` line, by name rather than by initial so the CLI is not a second copy of the TUI's initials rule. |
| `docs/adr/ADR-0093-a-service-is-whole-partly-or-absent.md` | New. |
| `CHANGELOG.md` | `## Unreleased — iteration 33`. |

**Not changed, deliberately:** `MVP_TARGETS` (nine targets, same URLs), `PROBE_TIMEOUT` (5 s),
`PROBE_RANGE_BYTES`, `ATTEMPTS_PER_TARGET` (2), `MIN_INTERVAL_PER_STRATEGY`, and everything in the
zapret pack (ADR-0089).

---

## 3. Checkpoints

| command | result |
|---|---|
| `cargo fmt --all -- --check` | clean |
| `cargo check --workspace --all-targets --all-features --locked` | clean, warning-free |
| `cargo test --workspace --locked --no-fail-fast` | see the report — 928 passed / 2 failed / 1 ignored; the two are `neko-platform::identity`'s known sandbox pair |
| `python3 scripts/verify-static.py` | see the report |
| `just zapret-pack-check` | see the report |

---

## 4. Open work carried forward

1. **`y` still flaps on zapret2 rows**, because the observation does. A target with a stable address set
   is the only thing that would stop it, and the swap was measured and available if the flap is judged
   worse than the lost video-plane probe (F12).
2. **The dead address is in `redirector.googlevideo.com`'s rotation and may leave it.** `64.233.163.198`
   is unreachable from this network today; nothing guarantees it stays in the pool, and nothing
   guarantees the replacement is not also dead. A probe that pinned an address would be immune, and it
   is impossible on a `socks5h` route by design.
3. **`neko-platform::identity`'s two tests need `/bin/ps`**, which this sandbox refuses. They are the
   only failures in the suite and they are environmental, not new.
