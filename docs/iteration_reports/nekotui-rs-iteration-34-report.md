# nekotui-rs — iteration 34 report (the sweep never stops on a strategy, a refusal is a verdict with a reason, and a strategy that breaks the controls says so)

**Status: SUCCESS — all three reported classes are explained and fixed, with the reasons measured rather than inferred. Two further causes were found by the new reporting, one of them ours and fixed; the other two are isolated, measured and carried into iteration 35.**

The maintainer's request:

> «теперь почини что на некоторые конфиги тестер падает и останаливается цикл теста (на некоторые error
> дает а на некотоыре падет совсем)
>
> 1 на следующие пишет error но восстаналивается и переходит тестер к следующим — `1:general FAKE TLS
> AUTO 1.9.9a game filter [zapretgui]`, `1:original_bolvan_v2_badsum_3 [bolvan]`; на следующие иногда
> ошибка пишет но иногла нормально — `1:original_bolvan_v2_badsum_2 [bolvan]`. И в цедом можешь
> подключиться к продакшен бд посмотреть где ошибка на каких, на какиз востановилось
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

and, once class 2 turned out to be about non-ASCII profile names:

> «по кириллице подумай как грамтнее и оптимальнее будет — может конвертация в `\uXXXX` текст, может еще
> как-то через % url кодировку или иная либа парсера — чтобы никакие нестандартьыне символы не могли
> уровнить систему нашу» … «едиснвенное заметили что ты киррилицу и символы зашиваешь в хардкод —
> подумай правильно ли или есть некие либы/методы правильнее конвертировать (вдоруг иные нестанлартые
> символы типа арабского, киррилицы, эмоджи) система должна привести к форме станлартизованной и не
> упасть»

**Short answer.** All three classes were real and all three are fixed.

* **Class 2** was one token. `2:general ALT9 1.9.4`'s command line carries `--name=Все сайты (айпи)` —
  ZapretGUI's own prose label. The entrypoint read `argv.txt` with `$(cat …)`, which word-splits and then
  pathname-expands, so the label arrived as three arguments; `exit::write` compensated by *refusing the
  strategy*, which aborted the sweep and left the row at `unknown`. The entrypoint now reads the file as
  lines, and a label is canonicalised to an ASCII slug by a function that is **total** — no upstream name
  can fail the transport again. (`ADR-0094`.)
* **Class 3** is a property of the presets, not of the activation. `2:general ALT11` and `2:general ALT7`
  reach **0 of 9** *including the two control endpoints that answer on the machine's own path*: their last
  TCP profile's only filter is `--ipset-exclude=…`, so it claims Google and Cloudflare, and its recipe is
  fatal to unblocked traffic. `0/9` meant "breaks everything", and the verdict vocabulary had no word for
  it. There is now one — `harmful` — and the claim is only made when the tester has **measured** that the
  controls answer directly. (`ADR-0095`.)
* **Class 1** was two defects stacked. A container that started and stopped was reported as a healthy exit
  whose probes all timed out — and the engine's own reason was on the container's **stderr**, which the log
  reader never looked at, so the message named the routine output instead. Both are fixed, and the nine
  `error` rows now each carry their cause. (`ADR-0096`.)

The new reporting immediately found **two further causes** in the same nine rows. One was ours — the
engine's working directory was mounted read-only while `--hostlist-auto` writes there — and is fixed. The
other two are isolated with an A/B/C against the engine itself and are carried into iteration 35 with the
fix already designed.

---

## 1. The measurement

### 1.1 The production catalogue, before anything was changed

| `test_outcome` | rows | engines |
|---|---|---|
| `unreachable` | 171 | both |
| `reachable` | 10 | both |
| `error` | **9** | all `nfqws1` |
| `unknown` | **2** | both `nfqws2` |

The two `unknown` are exactly the ALT9 pair — class 2. The nine `error` rows are class 1. The 43 rows at
`0/9` (35 `nfqws1`, 8 `nfqws2`) are class 3.

### 1.2 Class 3: one port, four strategies, nine probes

The direct path is the baseline, taken with the sandbox's `HTTP_PROXY`/`HTTPS_PROXY` explicitly ignored.

| run | D1 | D2 | D3 | Y1 | Y2 | Y3 | Y4 | G | C |
|---|---|---|---|---|---|---|---|---|---|
| **no exit at all** | 6.00 s | 6.00 s | 6.00 s | 6.00 s | 6.00 s | 6.00 s | 6.00 s | **200 @ 0.25 s** | **200 @ 1.33 s** |
| `1:general ALT12 [flowseal]` (nfqws) | 200 | 404 | 403 | 200 | 303 | 404 | 404 | 200 | 200 |
| `2:general ALT4 [flowseal]` (nfqws2) | 200 | 404 | 403 | 200 | 303 | 404 | **6.00 s** | 200 | 200 |
| `2:general ALT11 [flowseal]` (nfqws2) | 6.00 s | 6.00 s | 6.00 s | 6.00 s | 6.00 s | 6.00 s | 6.00 s | **6.00 s** | **6.00 s** |
| `2:general ALT7 [flowseal]` (nfqws2) | 6.00 s | 6.00 s | 6.00 s | 6.00 s | 6.00 s | 6.00 s | 6.00 s | **6.00 s** | **6.00 s** |

The machine is censored — Discord and YouTube time out on the direct path while Google and Cloudflare answer
in a quarter of a second — so the target set really is two controls plus seven discriminating endpoints, and
`ALT12` proves the exit machinery works end to end at 9 of 9 through a container.

### 1.3 The activation is correct, and the mechanism is in the preset

Checked on `2:general ALT11` while it was running: `rule.nft` installed (`hook postrouting priority srcnat -
1`, `tcp dport { 80, 443, 2053, 2083, 2087, 2096, 8443 } queue flags bypass to 200`), the engine alive and
bound (`binding this socket to queue '200'`, and `nfprobe` peer portid present with
`NFQA_CFG_F_FAIL_OPEN`), and `verify-z2-apply.py` reporting 21/21 exported, 203 profiles token-identical, 0
substantive differences. Deleting the capture rule from the container's netns does **not** restore the
controls, which rules out "the queue is holding packets" and leaves the strategy.

`ALT11` and `ALT7` end their TCP profile list with a profile whose **only** filter is
`--ipset-exclude=ipset-exclude.txt` (11 private subnets, nothing else). A profile whose only filter is
negative matches everything unclaimed — including unblocked Google and Cloudflare — and its
`fake:blob=tls_max:…:tcp_ts=-600000` recipe is fatal there. `ALT4` has a positive hostlist in that slot and
reaches 8 of 9.

### 1.4 Class 1: the container dies 1.1 s after `docker run -d` returns

`exits/2089` (`1:original_bolvan_v2_badsum_3 [bolvan]`) run directly, six times, polling
`docker inspect -f {{.State.Status}}` every 200 ms exactly as the product does:

```
run 1..6: polls=6 first-non-running='exited' | early: 3 engine lines, refusal=1 | settled: 3 engine lines, refusal=1
```

Never `created`, and the log is complete the moment it is read. From the outside the failure looks like:

```
exit up rc=0                        ← the launcher reports success
container alive: NO
D1=000(0.000263) … C=000(0.000170)  ← nine probes, all `000`, all in ~0.3 ms
```

`000` in 0.3 ms is a connection refused by a port with nothing behind it, not a timeout. So the tester was
filing nine timeouts under a strategy that had never run.

### 1.5 The reason was on stderr, and the reader only looked at stdout

`docker logs` demuxes the container's two streams onto the CLI's **own** two. Separated with file
redirection, which is the only unambiguous way:

| stream | lines |
|---|---|
| the CLI's **stdout** (5) | `zapret-exit: capture rule installed` · `zapret-exit: socks on :1080 · nfqws pid 10` · `github version v72.13 (87e058624c72863db53bdaf7fb6f16576dddb6ab)` · *(blank)* · `we have 5 user defined desync profile(s) and default low priority profile 0` |
| the CLI's **stderr** (2) | **`could not mod tls`** · `zapret-exit: a child exited; stopping the other` |

And every error the engine reports is on that stderr, by the engine's own construction — both engines route
the console logger by severity (`nfq/nfqws.c`, `nfq2/params.c`):

```c
int DLOG_CON(const char *format, int syslog_priority, va_list args)
{
    return DLOG_FILE(syslog_priority==LOG_ERR ? stderr : stdout, format, args);
}
```

`Carrier::logs` returned the CLI's stdout. End-to-end through `nekotui zapret exit up`, five runs each:

| | the engine's own reason in the message |
|---|---|
| before | **0 of 5** — `(github version … · we have 5 user defined desync profile(s) and default low priority profile 0)` |
| after | **5 of 5** — `(could not mod tls)` |

Deterministic, not flaky. That is the mechanism behind all nine rows reading `error` with nothing attached.

### 1.6 All nine rows, after both fixes, measured twice each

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

Three causes, not one — and two of the seven were ours until §1.8.

### 1.7 `could not mod tls` is isolated against the engine itself

One profile, one queue:

| argv | the engine |
|---|---|
| `--dpi-desync-fake-tls=0x0F0F0E0F` | accepts |
| `--dpi-desync-fake-tls=0x0F0F0E0F --dpi-desync-fake-tls-mod=rnd,dupsid` | **`could not mod tls`** |
| `--dpi-desync-fake-tls=tls_clienthello_14.bin --dpi-desync-fake-tls-mod=rnd,dupsid` | accepts |

`nfqws.c`'s `IDX_DPI_DESYNC_FAKE_TLS` attaches a `fake_tls_mod` to **every** `--dpi-desync-fake-tls` blob it
loads and ORs in `FAKE_TLS_MOD_CUSTOM_FAKE`, so once any real mod bit is set — `rnd`, `dupsid`, `sni` —
every fake TLS in that profile must be a valid ClientHello with a session id, and `onetime_tls_mod` returns
false for the whole command line otherwise. `badsum_3` genuinely declares both halves, so for **this** exit
`unusable` is the honest verdict. The line that names the cause is
`DLOG("profile %d fake[%d] tls mod set but tls fake structure invalid.\n", …)` — `DLOG`, not `DLOG_ERR` —
so it is invisible unless `params.debug` is set, and enabling debug for a whole run emits a line per packet.

### 1.8 The engine's working directory was read-only, and one of its features writes there

`1:YTDisBystro_34_2` and `_34_4` refused with `cannot create autohostlist.txt` while the capture rule
installed and the queue bound. `--hostlist-auto=autohostlist.txt` is a discovery cache the engine **creates
and appends to** in its working directory; upstream runs the engine from the zapret directory, which is
writable. Both strategies are in the vendored corpus with correct argv — the mount was wrong. The working
directory is now the one mount that is writable. Both strategies get past it and fail at `could not mod tls`:
the cause was removed, the strategy still does not run.

### 1.9 The second staging bug: a file reference the IR types as a literal

`Technique::FakedSplit.pattern` is `Option<String>` — documented as a raw byte pattern like `"0x00"` — and
`batconv::ProfileFlags::asset_names()` resolves `seqovl_pattern` and the seven fake-payload lists but **not**
`faked_pattern`:

```
bystro292_2 [zapretgui]   --dpi-desync-fakedsplit-pattern=bin/tls_clienthello_1.bin   ← never resolved
                          --dpi-desync-fake-syndata=tls_clienthello_4.bin            ← resolved, staged
                          --dpi-desync-split-seqovl-pattern=tls_clienthello_7.bin    ← resolved, staged
```

The engine's own documentation for the option is `--dpi-desync-fakedsplit-pattern=[+ofs]@<filename>|0xHEX`,
and upstream's `blockcheck.sh` passes a path, so a file name is legal. Across the whole vendored zapret1
corpus the file-naming values of `--dpi-desync-*` use **exactly one prefix** — `bin/`, 4602 occurrences —
and `--dpi-desync-fakedsplit-pattern` is the only such option our IR types as a literal
(`--dpi-desync-split-seqovl-pattern` appears 661 times with the same prefix and is handled correctly). The
asset is present: `fixtures/zapret/assets/tls_clienthello_1.bin` and
`exe_Zapret/Stable/bin/tls_clienthello_1.bin` both exist.

### 1.10 What the settle window costs

| | wall time |
|---|---|
| `exit up` a healthy strategy (`2:general ALT4`) | 4.05 s / 4.37 s / 4.54 s |
| `exit up` a refusing strategy (`1:original_bolvan_v2_badsum_3`) | 2.31 s |

2.6 s of the healthy figure is the settle window, which closes rather than opens. The refusal path is
*cheaper*, because the poll returns as soon as the status is not `running`.

---

## 2. What upstream actually does, for comparison

* **The console logger routes by severity.** `DLOG_CON` picks `stderr` for `LOG_ERR` and `stdout` for
  everything else, in both engines. So "the engine's stderr" is "the engine's errors" by construction, and
  reading it is not a heuristic about which line looks like a failure.
* **`argv.txt` is one token per line, and the engine gets `"$@"`.** The host writes one token per line; the
  entrypoint used `$(cat …)`, which is word-splitting and then pathname expansion. The fix is the reader, not
  a narrower set of names — which is what made a canonical label the right answer rather than a wider refusal.
* **A profile label is free text and the engine only logs it.** `dp->name` appears in the engine's own log
  lines and in the `profile_name` field of the table handed to a Lua function, and no function in the pinned
  index reads that field. So rewriting a label cannot change what a strategy does — which is why
  canonicalisation is applied to `--name` and nowhere else.
* **`--dpi-desync-fake-tls-mod` attaches to the blob it follows**, and `FAKE_TLS_MOD_CUSTOM_FAKE` is always
  ORed in, so the validity check is armed as soon as any real mod bit is set.
* **`--hostlist-auto=<file>` is a file the engine writes.** Upstream's own run directory is writable.
* **The zapret1 corpus is a Windows/WinDivert corpus.** Its file references are written relative to the
  zapret root, where payloads live under `bin/`; the vendored asset corpus stores them flat.

---

## 3. What was decided

1. **`argv.txt` is read as lines**, and the engine is resolved **before anything is started**, so a bundle
   asking for an engine the image lacks cannot leave a `sing-box` behind on a netns nothing steers.
   (`ADR-0094`.)
2. **A profile label is canonicalised to an ASCII slug** by `compile_nfqws2::canonical_label`: a
   transliteration table for Cyrillic and accented Latin, an `u<hex>` escape for any other alphabetic or
   numeric character — Arabic, Greek, CJK, anything the table has never heard of — and `-` for the rest.
   Deterministic and **total**, so no upstream name can fail the transport again. The escape layer is what
   makes it total: a table that silently passed unknown characters through was the bug. No
   Unicode-normalisation dependency is taken, because `NFKD` would fold accented Latin but not Cyrillic —
   the script that actually needs folding here — so the table stays either way.
3. **A strategy that cannot run is a verdict, not the end of a sweep.** (`ADR-0094`.)
4. **`TestOutcome::Harmful`**, ordered before the Cut/Error split, and only claimed when the controls
   answered **on the direct path** — a reference the tester now measures before the exit is started.
   (`ADR-0095`.)
5. **A container that started and stopped is a refusal, not an exit.** `confirm_running` polls
   `docker inspect` for 13 × 200 ms; a non-`running` status tears the container down and returns
   `ZapretIncompatibleField`, which `is_strategy_fault` reads as the strategy's property. The settle window
   is a liveness poll, not a health probe: a container is `running` from the moment its process starts, so
   the only thing it can detect is a container that *stopped*, and a slow start can never be mistaken for a
   failure. (`ADR-0096`.)
6. **`Carrier::logs` reads both streams** and `engine_last_words` reports the engine's errors first,
   falling back to its routine output only when it said nothing on stderr. The engine's reason goes in the
   error **message**, not the `detail`, because `PublicError::Display` is message-only and `nekotui`
   converts with `anyhow::Error::msg` — a `detail` never reaches a terminal. (`ADR-0096`.)
7. **The engine's working directory is writable**, and it is the only mount that is. It is derived state:
   `exit::reset` removes the whole bundle before every export and the assets are re-materialised from the
   content-addressed store, which is never mounted. (`ADR-0096`.)
8. **`Carrier::exit_argv` is a pure function**, so the mount modes are testable. It had been inline for as
   long as it existed and no test could see any of it — which is how a read-only working directory survived.
9. **Schema step `0014`** widens `CHECK(test_outcome …)` to admit `harmful` and `unusable`.

### Alternatives rejected

* **Recognise an error line by its wording.** A phrase table kept in step with an upstream project this
  product does not own, and it goes stale silently.
* **Merge the two log streams into one string.** Cheap, and it throws away exactly the distinction that
  answers "why".
* **Merge the streams by timestamp.** Reconstructs the true order, and the true order is not what is wanted:
  the engine's routine output is what it printed *first*, so the correct answer still needs the streams kept
  apart.
* **Run the CLI through a shell to get `2>&1`.** Changes the invocation model (the WSL2 carrier already
  spells a command as `wsl -d <distro> -u root -- docker …`) and loses the distinction anyway.
* **Report the container's exit code instead of its log.** Stable and structural, and it says only that the
  engine exited 1.
* **Treat a non-`running` status as a runtime fault.** Classifies the strategy's own refusal as a fault of
  the machine, and `is_strategy_fault` would file it as `error` again.
* **Wait until the exit is "ready" instead of polling for a stop.** A readiness budget can fail a slow
  start, turning a working strategy into a reported failure.
* **Derive `harmful` from the cut count alone.** Cheaper by two probes and a guess — specifically the guess
  that this machine's path to Google and Cloudflare works, which is a property of the *network*.
* **Suppress a harmful strategy from the catalogue.** Hiding a strategy because it behaves badly on one
  network is the silent-degradation shape this subsystem exists to remove, and the same preset is the right
  answer on a different network.
* **A `\uXXXX`-only or URL-encoding escape for the label.** Both are total, and both leave a label that is
  unreadable in an engine log; the transliteration table costs forty lines and buys a name a human can read.
* **An IR change for `FakedSplit.pattern`.** `IR_SCHEMA_VERSION` is 1 and `codec.rs` refuses a spec whose
  version differs, so bumping it makes every stored `ir_json` unreadable. The fix is in the importer, and it
  is not in this iteration because it needs a corpus re-import to take effect.

---

## 4. Files

| path | what changed |
|---|---|
| `packaging/zapret-ctr/entrypoint.sh` | `$(cat argv.txt)` → `IFS= read -r` into `set --`; engine resolution moved before anything is started |
| `crates/neko-runtime/src/zapret/exit.rs` | `check_tokens` refuses only what the file format cannot carry — a line break, an empty token |
| `crates/neko-runtime/src/zapret/compile_nfqws2.rs` | `canonical_label` + `transliterate` |
| `crates/neko-runtime/src/zapret/carrier.rs` | `ExitLog`, `output_streams_owned`, `engine_last_words(&ExitLog)`, `confirm_running` + `SETTLE_POLLS`/`SETTLE_INTERVAL`, `exit_argv`, the writable working directory |
| `crates/neko-runtime/src/zapret/tester.rs` | `TestTarget::control`, `probe_baseline`, `controls_answered_directly`, `overall_outcome(probes, baseline)`, `ZapretTestReport::baseline`, empty `degree()` for `Harmful` |
| `crates/neko-runtime/src/zapret/mod.rs` | re-exports `ExitLog` |
| `crates/neko-domain/src/zapret.rs` | `TestOutcome::Harmful`; the control-group docs |
| `crates/neko-store/migrations/0014_zapret_outcome_vocabulary.sql` | new |
| `crates/neko-store/src/migrations.rs` | `MIGRATION_14`, `CURRENT_SCHEMA_VERSION` 13 → 14, `open_v13`, the upgrade test |
| `crates/neko-store/src/zapret.rs` | `harmful` in the outcome codec |
| `crates/neko-tui/src/table.rs` | `harmful` in the `RED` band |
| `bins/nekotui/src/zapret.rs` | `harmful`; the `baseline` block; exit code 1 for `Harmful` |
| `crates/neko-control/src/app.rs` | the sweep counts `harmful` apart from `partial` |
| `crates/neko-control/src/zapret.rs` | `ZapretExit.logs` carries both streams |
| `scripts/verify-z2-apply.py` | `--name=<label>` compared as a count and a shape; the emitted side must be a slug |
| `scripts/test-zapret-entrypoint.sh` | contract tests for the line reader and the resolution ordering |
| `docs/adr/ADR-0094…`, `ADR-0095…`, `ADR-0096…` | new |
| `docs/working/nekotui-rs-iteration-34-working.md` | new |
| `CHANGELOG.md` | `## Unreleased — iteration 34` |

---

## 5. Checks

| command | result |
|---|---|
| `cargo fmt --all -- --check` | clean |
| `cargo check --workspace --all-targets --all-features --locked` | warning-free |
| `cargo test --workspace --locked --no-fail-fast` | one target failed: `neko-platform --lib` — `identity::tests::the_running_process_has_a_creation_time_identity` and `identity::tests::a_pid_no_process_can_hold_is_gone`, the known sandbox pair that needs `/bin/ps`. `neko-runtime` **281 passed / 0 failed**, `neko-store` **35 passed / 0 failed**, everything else green. |
| `python3 scripts/verify-static.py` | **173 passed, 1 failed** — the known "repository has no generated build caches" (the tree has `dist/`) |
| `python3 scripts/verify-z2-apply.py --binary target/debug/nekotui` | **21/21 exported, 203 profiles identical, 38 canonical labels, 0 substantive differences** |
| `sh scripts/test-zapret-entrypoint.sh` | **18 checks, all passed** |
| `just zapret-pack-check` | `fixtures/zapret2/ir` up to date (19 files); `pack-v1.jsonl.deflate` up to date (19 strategies, 59 assets, 0 excluded, 110275 bytes) |

**`cargo clippy … -- -D warnings` is not green, and was not before this iteration.** The baseline stops at
`neko-domain` (2 `doc_markdown` findings); with those fixed, ~60 further findings appear in
`crates/neko-store/src/actor.rs` (29), `crates/neko-platform` (23), `crates/neko-import` (15) and
`crates/neko-import/src/zapret/{batconv,codec}.rs` (6). **None of them is in a file this iteration touched**,
and the three in `neko-domain` — one of which this iteration introduced — are fixed. The rest are left as
found, because fixing unrelated crates is not this iteration's work; they are recorded here so the gate's
state is not mistaken for green.

---

## 6. Known limitations

1. **The nine stored `error` rows are not rewritten.** The next sweep records each as `unusable` with its
   reason in the log line. Nothing is relabelled from a measurement that did not happen.
2. **The 43 stored `0/9` rows are not relabelled either.** `harmful` needs a reference, and no stored row
   has one.
3. **`could not mod tls` is still a message a user cannot act on.** The cause is known (§1.7) and the host
   can decide it from the argv, but the fix is iteration 35's — it is designed, not implemented.
4. **`bin/tls_clienthello_N.bin` is still unresolved** for two strategies, and the fix needs a corpus
   re-import to take effect.
5. **A healthy `exit up` costs up to 2.6 s more than it did.** It is the price of telling "up" from "died
   1.1 s in", and it is paid on every activation — including every probe a sweep starts.
6. **`original_bolvan_v2_badsum_2 [bolvan]` was reported as intermittent and has not been reproduced as
   such.** It is not among the nine `error` rows; its row reads `unreachable`. If it is genuinely
   intermittent, the cause is probe-side and belongs with the address-pool work of ADR-0093.
7. **The exit image still needs a rebuild** for ADR-0094's reader change (`just zapret-ctr-build`).
   ADR-0095 and ADR-0096 need none.
8. **The known, unfixed exit-reuse bug.** `plan_test_route` reuses an exit by `(strategy, engine)`, which is
   not unique across `NEKOTUI_HOME`s, so a probe from one home can serve another's test.

---

## 7. How to reproduce

### The refusal, end to end

```sh
# A strategy the engine rejects: the message carries the engine's own words.
./target/debug/nekotui zapret exit up '1:original_bolvan_v2_badsum_3 [bolvan]' --port 2090
# → Error: the exit started and stopped: the engine refused this strategy (could not mod tls)
```

### The engine's two streams, separated

```sh
B="$HOME/Library/Application Support/NekoTUI/zapret-ctr/exits/2089"
docker run -d --name diag --cap-add NET_ADMIN --cap-add NET_RAW --dns 1.1.1.1 \
  -p 127.0.0.1:12099:1080 \
  -v "$B:/etc/zapret:ro" -v "$B/assets:/zapret:ro" nekotui-zapret-exit:latest
sleep 3
docker logs diag > /tmp/o.txt 2> /tmp/e.txt   # 5 lines on stdout, 2 on stderr — the refusal is on stderr
docker rm -f diag
```

Note that Colima shares only `$HOME`: a bundle under `/tmp` mounts as an **empty** directory.

### The `could not mod tls` trigger, isolated

```sh
docker run --rm --entrypoint sh -v "$B/assets:/zapret:ro" -w /zapret nekotui-zapret-exit:latest -c '
  nfqws --qnum=200 --dpi-desync=fake --dpi-desync-fake-tls=0x0F0F0E0F                      # accepts
  nfqws --qnum=200 --dpi-desync=fake --dpi-desync-fake-tls=0x0F0F0E0F \
        --dpi-desync-fake-tls-mod=rnd,dupsid                                               # could not mod tls
  nfqws --qnum=200 --dpi-desync=fake --dpi-desync-fake-tls=tls_clienthello_14.bin \
        --dpi-desync-fake-tls-mod=rnd,dupsid                                               # accepts
'
```

### The writable working directory

```sh
# Before the fix this printed `cannot create autohostlist.txt`; now it gets past it.
./target/debug/nekotui zapret exit up '1:YTDisBystro_34_2 [zapretgui]' --port 2090
```

### The scratch scripts

Under `target/`, not committed: `diag-refusal.sh <runs> <spec-file>` (the end-to-end refusal message),
`diag-settle.sh` (§1.4), `diag-streams.sh` (§1.5), `diag/*.log` (the per-strategy container diagnostics,
§1.2).

### Tear-down

```sh
./target/debug/nekotui zapret exit down 2090
docker ps -aq --filter "name=nekotui-zapret-exit-" | xargs -r docker rm -f
```

---

## 8. What the next iteration needs

1. **`could not mod tls` deserves a message that names the cause, and the compiler can write it.** A profile
   that sets any real `fake-tls-mod` bit requires every fake TLS in it to be a valid ClientHello with a
   session id (§1.7). The compiler has the argv and the IR; refusing the strategy at export time with
   `p3 sets fake-tls-mod=rnd,dupsid but its fake TLS is the 4-byte literal 0x0F0F0E0F, which the engine
   will reject` is strictly better than a container that dies 1.1 s later. A literal shorter than the
   44-byte ClientHello header cannot be one, which is a **sound** test that catches exactly the measured
   class.
2. **`Technique::FakedSplit.pattern` must resolve a file reference the way `seqovl_pattern` does** — a
   `project_faked_pattern` mirroring `project_seqovl_pattern`, `asset_names()` gaining the field, and the
   resolved bare name emitted. Not an IR change: the importer can rewrite the value and register the asset
   in `spec.payloads`, which is exactly "the files this strategy stages". **It needs a corpus re-import.**
3. **Re-run the sweep against the production catalogue** and compare: the nine `error` rows should become
   `unusable` with reasons, and the 43 `0/9` rows should be re-measured with the control baseline, which is
   the first run that can say `harmful` about any of them.
4. **The known exit-reuse bug** (`plan_test_route` matching on `(strategy, engine)` only) should be closed
   before the sweep is trusted across two `NEKOTUI_HOME`s.
5. **The pre-existing `clippy` findings** in `neko-store`, `neko-platform` and `neko-import` are now visible
   rather than masked by `neko-domain`'s two. They are ~60 lines of small fixes and would restore
   `cargo clippy -- -D warnings` as a usable gate.
