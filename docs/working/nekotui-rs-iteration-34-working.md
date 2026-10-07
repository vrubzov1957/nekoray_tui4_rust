# nekotui-rs — iteration 34 working notes (the tester stops, and what it refuses to say)

Scratch notes for the iteration that answers the maintainer's request:

> «теперь почини что на некоторые конфиги тестер падает и останаливается цикл теста (на некоторые error
> дает а на некотоыре падет совсем)
>
> 1 на следующие пишет error но восстаналивается и переходит тестер к следующим —
> `1:general FAKE TLS AUTO 1.9.9a game filter [zapretgui]`, `1:original_bolvan_v2_badsum_3 [bolvan]`
> на следующие иногда ошибка пишет но иногла нормально — `1:original_bolvan_v2_badsum_2 [bolvan]`
> И в цедом можешь подключиться к продакшен бд посмотреть где ошибка на каких, на какиз востановилось
>
> 2 на некототорые совсем не верно работет — останаливая тестер не позволяя перейти к иным, и даде не
> написано error в результатах теста `a token in the compiled command line cannot be handed to a
> container` — `2:general ALT9 1.9.4 [zapretgui]`, `2:general ALT9 1.9.5 [zapretgui]`
>
> 3 по некоторым доступность 0 (см бд), особенно для zapret2 — это не значит что стратегии плохие, но
> нужно тебе проверить врено ли активируем, произвести замеры через контейнеры с такими конфигами,
> понять в чем л дело, чт оименно как и почему блокируется и починить
>
> --- твоя задача — и усилить работу со стратегиями, лучше понимая и верно zapret1 и zapret2 включая, см
> исъодники запрета самого — `/Users/user/Dev/zapret2` и `/Users/user/Dev/zapret` — и усилить тестер —
> как минимум чтобы не падал а мог переходить к следующему чтобы не падал, а также может еще какие-то
> баги или неоптимальности теста доступности сервисов»

and later, on the non-ASCII names that class 2 turned out to be about:

> «по кириллице подумай как грамтнее и оптимальнее будет — может конвертация в `\uXXXX` текст, может еще
> как-то через % url кодировку или иная либа парсера — чтобы никакие нестандартьыне символы не могли
> уровнить систему нашу» … «едиснвенное заметили что ты киррилицу и символы зашиваешь в хардкод — подумай
> правильно ли или есть некие либы/методы правильнее конвертировать (вдоруг иные нестанлартые символы
> типа арабского, киррилицы, эмоджи) система должна привести к форме станлартизованной и не упасть»

The deliverable is ADR-0094, ADR-0095 and ADR-0096 plus the code in §2. This file is the evidence.

---

## 1. Facts

**F1. The production catalogue, before anything was changed.**

| `test_outcome` | rows | engines |
|---|---|---|
| `unreachable` | 171 | both |
| `reachable` | 10 | both |
| `error` | **9** | all `nfqws1` |
| `unknown` | **2** | both `nfqws2` |
| `unusable`, `harmful` | 0 | — |

`SELECT … WHERE test_outcome = 'error'` returns exactly the nine names in F9. The two `unknown` are exactly
`2:general ALT9 1.9.4 [zapretgui]` and `1.9.5` — the user's class 2.

**F2. The schema could not store two of its own verdicts.** `PRAGMA`-level check on the production
`catalog-v1.sqlite3`: the `CHECK(test_outcome IN (…))` constraint admitted `unknown`, `testing`, `reachable`,
`unreachable` and `error`, and **rejected** `unusable` (added earlier in this iteration) and `harmful` (added
by ADR-0095). `UPDATE … SET test_outcome='unusable'` → `CHECK constraint failed`, rc 19. The write path for
`unusable` was dead code from the moment it was written, and only the fact that the sweep stopped before
reaching one kept it from failing in the field. Fixed by migration `0014`.

**F3. Class 2 is one token.** `2:general ALT9 1.9.4 [flowseal]`'s compiled command line carries
`--name=Все сайты (айпи)` — a profile label taken verbatim from ZapretGUI's own preset, in prose. `exit::write`
refused the whole strategy with `a token in the compiled command line cannot be handed to a container`, which
aborted the sweep and left the row at `unknown` rather than `error`. The refusal was correct about the
*reader* (`$(cat argv.txt)` word-split, so the label arrived as three arguments) and wrong about the world.

**F4. The refusal shape, measured.** A strategy the engine rejects looks like this from the outside:

```
exit up rc=0                      ← the launcher reports success
container alive: NO               ← nothing is running
D1=000(0.000263) … C=000(0.000170)   ← nine probes, all `000`, all in ~0.3 ms
```

`000` in 0.3 ms is a connection refused by a port with nothing behind it, not a timeout. So the tester was
filing nine timeouts under a strategy that had never run.

**F5. The container dies about 1.1 s after `docker run -d` returns.** `exits/2089`
(`1:original_bolvan_v2_badsum_3 [bolvan]`) run directly, six times, polling
`docker inspect -f {{.State.Status}}` every 200 ms exactly as `confirm_running` does:

```
run 1..6: polls=6 first-non-running='exited' | early: 3 engine lines, refusal=1 | settled: 3 engine lines, refusal=1
```

Never `created`, never a partial log, and the answer is the same at the instant of the first non-`running`
poll as it is three seconds later. There is no race here — which is what makes a liveness poll sufficient.

**F6. `docker logs` demuxes the container's two streams onto the CLI's own two.** Separated with file
redirection, which is the only unambiguous way:

| stream | lines |
|---|---|
| the CLI's **stdout** (5) | `zapret-exit: capture rule installed` · `zapret-exit: socks on :1080 · nfqws pid 10` · `github version v72.13 (87e058624c72863db53bdaf7fb6f16576dddb6ab)` · *(blank)* · `we have 5 user defined desync profile(s) and default low priority profile 0` |
| the CLI's **stderr** (2) | **`could not mod tls`** · `zapret-exit: a child exited; stopping the other` |

**F7. And every error the engine reports is on that stderr, by the engine's own construction.** Both engines
route their console logger by severity — `nfq/nfqws.c` and `nfq2/params.c`:

```c
int DLOG_CON(const char *format, int syslog_priority, va_list args)
{
    return DLOG_FILE(syslog_priority==LOG_ERR ? stderr : stdout, format, args);
}
```

`DLOG_ERR` is the `LOG_ERR` entry point; the version banner, the profile count and the queue binding are not.
So "the engine's stderr" *is* "the engine's errors", and reading it is not a heuristic.

**F8. `Carrier::logs` returned the CLI's stdout only, so the reason was never visible.** End-to-end through
`nekotui zapret exit up`, five runs each:

| | the engine's own reason in the message |
|---|---|
| before | **0 of 5** — `(github version … · we have 5 user defined desync profile(s) and default low priority profile 0)` |
| after | **5 of 5** — `(could not mod tls)` |

Deterministic, not flaky. That is the mechanism behind all nine rows reading `error` with no reason attached.

**F9. The nine rows, each measured twice after both fixes.** Deterministic, 2/2 every time:

| strategy | the engine's own reason |
|---|---|
| `original_bolvan_v2_badsum_3 [bolvan]` | `could not mod tls` |
| `original_bolvan_v2_badsum_lite [bolvan]` | `could not mod tls` |
| `general FAKE TLS AUTO 1.9.9a game filter [zapretgui]` | `could not mod tls` |
| `YTDisBystro_31_4 [zapretgui]` | `could not mod tls` |
| `YTDisBystro_34_2 [zapretgui]` | `could not mod tls` *(was `cannot create autohostlist.txt`)* |
| `YTDisBystro_34_4 [zapretgui]` | `could not mod tls` *(was `cannot create autohostlist.txt`)* |
| `YTDisBystro_34_Amazon3 [zapretgui]` | `could not mod tls` |
| `YTDisBystro_31_2 [zapretgui]` | `could not read bin/tls_clienthello_5.bin` |
| `bystro292_2 [zapretgui]` | `could not read bin/tls_clienthello_1.bin` |

So the class is **three causes**, not one: seven at one engine check, two at a file our staging never wrote,
and two of those seven were ours until the working directory became writable (F12).

**F10. `could not mod tls` is isolated, and it is the engine refusing the strategy.** One profile, one queue,
against the engine itself:

| argv | the engine |
|---|---|
| `--dpi-desync-fake-tls=0x0F0F0E0F` | accepts |
| `--dpi-desync-fake-tls=0x0F0F0E0F --dpi-desync-fake-tls-mod=rnd,dupsid` | **`could not mod tls`** |
| `--dpi-desync-fake-tls=tls_clienthello_14.bin --dpi-desync-fake-tls-mod=rnd,dupsid` | accepts |

`nfqws.c`'s `IDX_DPI_DESYNC_FAKE_TLS` attaches a `fake_tls_mod` to **every** `--dpi-desync-fake-tls` blob it
loads and ORs in `FAKE_TLS_MOD_CUSTOM_FAKE`, so once any real mod bit is set — `rnd`, `dupsid`, `sni` — every
fake TLS in that profile must be a valid ClientHello with a session id, and `onetime_tls_mod` returns false for
the whole command line otherwise. A 4-byte literal is not one. `badsum_3` genuinely declares both halves
(`--dpi-desync-fake-tls=0x0F0F0E0F` **and** `--dpi-desync-fake-tls-mod=rnd,dupsid`), so for *this* exit the
verdict `unusable` is the honest one.

**F11. The engine's inner reason for that refusal is unreachable.** The line that names it is
`DLOG("profile %d fake[%d] tls mod set but tls fake structure invalid.\n", …)` — `DLOG`, not `DLOG_ERR` — so it
is printed only when `params.debug` is set, and enabling debug for a whole run emits a line per packet. The
host can answer the same question from the argv alone, which is iteration 35's work.

**F12. The working directory was read-only, and one engine feature writes there.**
`1:YTDisBystro_34_2` and `_34_4` refused with `cannot create autohostlist.txt` while the capture rule
installed and the queue bound — the "up and unreachable" shape. `--hostlist-auto=autohostlist.txt` is a
discovery cache the engine **creates and appends to** in its working directory; upstream runs the engine from
the zapret directory, which is writable. Both strategies are in the vendored corpus with correct argv; the
mount was wrong. `--hostlist-auto` appears in 3 corpus files, always with the same value. After the mount
became writable, both strategies get past it and fail at `could not mod tls` — the cause was removed, the
strategy still does not run.

**F13. The second staging bug: a file reference the IR types as a literal.**
`Technique::FakedSplit.pattern` is `Option<String>` — documented as a *raw byte pattern* like `"0x00"` — and
`batconv::ProfileFlags::asset_names()` resolves `seqovl_pattern` and the seven fake-payload lists but **not**
`faked_pattern`. So a `--dpi-desync-fakedsplit-pattern=<file>` is never looked up, never staged, and emitted
verbatim:

```
bystro292_2 [zapretgui]   --dpi-desync-fakedsplit-pattern=bin/tls_clienthello_1.bin   ← never resolved
                          --dpi-desync-fake-syndata=tls_clienthello_4.bin            ← resolved, staged
                          --dpi-desync-split-seqovl-pattern=tls_clienthello_7.bin    ← resolved, staged
```

The engine's own documentation for the option is `--dpi-desync-fakedsplit-pattern=[+ofs]@<filename>|0xHEX`, and
upstream's `blockcheck.sh` passes a path, so a file name is legal. Across the whole vendored zapret1 corpus
(`exe_Zapret/Stable/winws1_builtin/` + `src/presets/builtin/winws1/`) the file-naming values of
`--dpi-desync-*` use **exactly one prefix**:

```
4602  bin/
```

`--dpi-desync-fakedsplit-pattern` is the only such option our IR types as a literal; `--dpi-desync-split-seqovl-pattern`
appears 661 times with the same prefix and is handled correctly. The asset is present —
`fixtures/zapret/assets/tls_clienthello_1.bin` and `exe_Zapret/Stable/bin/tls_clienthello_1.bin` both exist.

**F14. Class 3 is a mechanism, not a bad strategy.** One port, one image, one instant, four strategies, the
same nine probes, with the sandbox's `HTTP_PROXY`/`HTTPS_PROXY` explicitly ignored:

| run | D1 | D2 | D3 | Y1 | Y2 | Y3 | Y4 | G | C |
|---|---|---|---|---|---|---|---|---|---|
| **no exit at all** | 6.00 s | 6.00 s | 6.00 s | 6.00 s | 6.00 s | 6.00 s | 6.00 s | **200 @ 0.25 s** | **200 @ 1.33 s** |
| `1:general ALT12 [flowseal]` | 200 | 404 | 403 | 200 | 303 | 404 | 404 | 200 | 200 |
| `2:general ALT4 [flowseal]` | 200 | 404 | 403 | 200 | 303 | 404 | **6.00 s** | 200 | 200 |
| `2:general ALT11 [flowseal]` | 6.00 s | 6.00 s | 6.00 s | 6.00 s | 6.00 s | 6.00 s | 6.00 s | **6.00 s** | **6.00 s** |
| `2:general ALT7 [flowseal]` | 6.00 s | 6.00 s | 6.00 s | 6.00 s | 6.00 s | 6.00 s | 6.00 s | **6.00 s** | **6.00 s** |

The machine is censored: Discord and YouTube time out on the direct path while Google and Cloudflare answer in
a quarter of a second. So the two controls are exactly what `MVP_TARGETS` says they are, and `ALT12` proves
the exit machinery works end to end — 9 of 9 through a container. `ALT11`/`ALT7` take the controls down with
them; their last TCP profile's **only** filter is `--ipset-exclude=ipset-exclude.txt`, so it claims Google and
Cloudflare and its `fake:blob=tls_max:…:tcp_ts=-600000` recipe is fatal to unblocked traffic. `0/9` meant
"breaks everything", not "unblocks nothing". See ADR-0095.

**F15. What the settle window costs.** `/usr/bin/time` on this machine, three runs of a healthy strategy and
one of a refusing one:

| | wall time |
|---|---|
| `exit up` a healthy strategy (`2:general ALT4`) | 4.05 s / 4.37 s / 4.54 s |
| `exit up` a refusing strategy (`1:original_bolvan_v2_badsum_3`) | 2.31 s |

2.6 s of the healthy figure is the settle window, which closes rather than opens. The refusal path is
*cheaper* than the healthy one because the poll returns as soon as the status is not `running`.

---

## 2. What was changed

| path | what and why |
|---|---|
| `packaging/zapret-ctr/entrypoint.sh` | `$(cat argv.txt)` → `IFS= read -r` loop into `set --` (ADR-0094): a token containing whitespace arrived as several arguments, and a token containing `*`/`?`/`[` was expanded against the engine's working directory. Engine resolution moved **before** anything is started, so a bundle asking for an engine the image lacks no longer leaves a `sing-box` behind. |
| `crates/neko-runtime/src/zapret/exit.rs` | `check_tokens` no longer refuses whitespace; it refuses only what the file format cannot carry — a line break, and an empty token. |
| `crates/neko-runtime/src/zapret/compile_nfqws2.rs` | `canonical_label` + `transliterate`: a profile label is transliterated to ASCII (table for Cyrillic and accented Latin), escaped as `u<hex>` for any other alphabetic/numeric character, and reduced to `-` for everything else. Deterministic and **total**, so no upstream name can take the transport down again. |
| `scripts/verify-z2-apply.py` | Compares `--name=<label>` as a **count and a shape** on both sides, and asserts every emitted label is a canonical slug. |
| `scripts/test-zapret-entrypoint.sh` | Contract tests for the line reader and for the engine-resolution ordering. |
| `crates/neko-domain/src/zapret.rs` | `TestOutcome::Harmful` (ADR-0095); docs for the control group. |
| `crates/neko-runtime/src/zapret/tester.rs` | `TestTarget::control`; `probe_baseline`; `controls_answered_directly`; `overall_outcome(probes, baseline)`; `ZapretTestReport::baseline`; `degree()` empty for `Harmful` as well as `Error`/`Unusable`. |
| `crates/neko-runtime/src/zapret/carrier.rs` | `ExitLog { stdout, stderr }` and `output_streams_owned` so `logs()` reads both streams (ADR-0096); `engine_last_words(&ExitLog)` reports the engine's errors first; `confirm_running` + `SETTLE_POLLS`/`SETTLE_INTERVAL`; `exit_argv` extracted so the mount modes are testable; the working directory made **writable**. |
| `crates/neko-store/migrations/0014_zapret_outcome_vocabulary.sql` | New. Rebuilds `zapret_strategies` to widen `CHECK(test_outcome …)` to include `harmful` and `unusable`; restates all 21 columns, recreates the three indexes, and needs `PRAGMA foreign_keys = OFF` because `zapret_engine_state.active_strategy_id` references it. |
| `crates/neko-store/src/migrations.rs` | `MIGRATION_14`, `CURRENT_SCHEMA_VERSION` 13 → 14, the `if current < 14` block, `open_v13`, and `upgrading_a_v13_database_widens_the_outcome_vocabulary_without_losing_a_column_or_a_selection`. |
| `crates/neko-store/src/zapret.rs` | `test_outcome_to_db`/`from_db` carry `"harmful"`. |
| `crates/neko-tui/src/table.rs` | `harmful` reads in the same `RED` band as `unreachable` and `error`. |
| `bins/nekotui/src/zapret.rs` | `harmful` in `outcome_name`; a `baseline` block under the strategy lines so the claim can be checked; exit code 1 for `Harmful`. |
| `crates/neko-control/src/app.rs` | The sweep's summary counts `harmful` apart from `partial`: `… ok · … partial · … harmful · … unusable · … error`. |
| `crates/neko-control/src/zapret.rs` | `ZapretExit.logs` carries both streams. |
| `docs/adr/ADR-0094…`, `ADR-0095…`, `ADR-0096…` | New. |
| `CHANGELOG.md` | `## Unreleased — iteration 34`. |

**Not changed, deliberately:** `MVP_TARGETS` (nine targets, same URLs), `PROBE_TIMEOUT`, `PROBE_RANGE_BYTES`,
`ATTEMPTS_PER_TARGET`, `MIN_INTERVAL_PER_STRATEGY`, `IR_SCHEMA_VERSION` (still 1 — see §4), and everything in
the zapret pack (ADR-0089).

---

## 3. Checkpoints

| command | result |
|---|---|
| `cargo fmt --all -- --check` | see the report |
| `cargo check --workspace --all-targets --all-features --locked` | see the report |
| `cargo test --workspace --locked --no-fail-fast` | see the report |
| `python3 scripts/verify-static.py` | see the report |
| `python3 scripts/verify-z2-apply.py --binary target/debug/nekotui` | see the report |
| `sh scripts/test-zapret-entrypoint.sh` | see the report |
| `just zapret-pack-check` | see the report |

Scratch measurements, all under `target/` and not committed: `diag-refusal.sh` (the end-to-end refusal
message), `diag-settle.sh` (F5), `diag-streams.sh` (F6), `diag/*.log` (the per-strategy container
diagnostics, F14).

---

## 4. Open work carried forward

1. **`could not mod tls` needs a message that names the cause, and the host can write it.**
   `--dpi-desync-fake-tls=<v>` attaches a TLS modifier to the blob it just loaded and ORs in
   `FAKE_TLS_MOD_CUSTOM_FAKE`, so a profile that sets any real `fake-tls-mod` bit requires **every** fake TLS
   in it to be a valid ClientHello with a session id (F10). The compiler has the argv and the IR; a pre-flight
   that refuses the strategy at export time with `p3 sets fake-tls-mod=rnd,dupsid but its fake TLS is the
   4-byte literal 0x0F0F0E0F, which the engine will reject` is strictly better than a container that dies
   1.1 s later. A literal shorter than the 44-byte ClientHello header cannot be one, which is a **sound** test
   (no false positives) that catches exactly the measured class.

2. **`Technique::FakedSplit.pattern` must resolve a file reference the way `seqovl_pattern` does.** The fix is
   `project_faked_pattern` mirroring `project_seqovl_pattern` (`lookup(AssetKind::Payload, name, refs)`),
   `asset_names()` gaining the field, and the resolved bare name emitted instead of the raw string. It is
   **not** an IR change: the field can keep its type if the importer rewrites the value to the resolved asset's
   name and registers the asset in `spec.payloads`, which is exactly "the files this strategy stages". An IR
   change is off the table — `IR_SCHEMA_VERSION` is 1 and `codec.rs` refuses a spec whose version differs, so
   bumping it makes every stored `ir_json` unreadable. **The fix needs a corpus re-import to take effect**,
   because the stored specs already hold the unresolved string; that is why it is not in this iteration.

3. **The nine stored `error` rows are not rewritten.** The next sweep records each as `unusable` with its
   reason in the log line. Nothing is relabelled from a measurement that did not happen.

4. **The 43 stored `0/9` rows are not relabelled either** (ADR-0095). `harmful` needs a reference, and no
   stored row has one.

5. **The exit image needs a rebuild for ADR-0094's reader change.** `just zapret-ctr-build`. ADR-0095 and
   ADR-0096 need none.

6. **`original_bolvan_v2_badsum_2 [bolvan]` was reported as intermittent and has not been reproduced as
   such.** It is not in the nine `error` rows; its row reads `unreachable`. If it is genuinely intermittent
   the cause is a probe-side observation and belongs with the address-pool work of ADR-0093, not here.

7. **The known, unfixed exit-reuse bug.** `plan_test_route` reuses an exit by `(strategy, engine)`, which is
   not unique across `NEKOTUI_HOME`s, so a probe from one home can serve another's test. Scrub before
   measuring: `docker ps -aq --filter "name=nekotui-zapret-exit-" | xargs -r docker rm -f`.
