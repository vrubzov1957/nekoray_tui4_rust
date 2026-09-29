## The reference

`Flowseal/zapret-discord-youtube`, `utils/test zapret.ps1` + `utils/targets.txt` (local clone at `/Users/user/Dev/zapret-discord-youtube`). Our own record of it is `docs/architecture/zapret-open-work.md` §3 ("Defect B — the tester does not test the way the reference tester does"), which has the side-by-side table; §3.1 is the rustls-divergence question.

What Flowseal actually does, per target:

- **`curl` directly against `https://<host>` — no proxy of any kind.** I grepped the whole script for `--proxy`, `-x`, `127.0.0.1`: nothing.
- Three variants per host — `--http1.1`, `--tlsv1.2 --tls-max 1.2`, `--tlsv1.3 --tls-max 1.3`.
- A **ranged POST of 64 KiB of random bytes** (`--range 0-65535 -X POST --data-binary @payload`), not a HEAD. The DPI trigger is the payload after the handshake, so a connect-only or HEAD probe reports success on exactly the case you are complaining about.
- Four verdicts: `OK`, `UNSUPPORTED`, `FAIL`, and `LIKELY_BLOCKED` (`up>0 && down==0 && time>=timeout && exit!=0` — "the request went out and nothing came back").
- It starts the strategy (runs the `.bat` → `winws`), waits for the process, probes, then restores the previously-running `winws` instances. Same activate-probe-restore shape as our sweep.

**The load-bearing assumption is that `curl` is direct *and* the engine is in the same stack.** On Windows that is true: `winws` uses WinDivert, which intercepts the host's own traffic transparently. So a plain `curl` really does traverse the strategy. Our old host engine worked the same way — `enable` installed a host `nftables` rule and `nfqws`/`zapretd` desynced the host's own packets.

## Why you now get a stable 2/9

That assumption died with ADR-0044. A container exit's **netns is the scope** — that is the whole reason it is cheap and why teardown is free. Nothing host-side is touched: the rule lives in `rule.nft` *inside* the container, and `nfqws` runs there. The probe is `HttpsProbe` with `.no_proxy()` (`tester.rs:733`), i.e. an ordinary request through the host stack — and there is no longer an engine in the host stack.

So the probe measures the **direct** path no matter which strategy the sweep activates. The 2/9 is simply "two of the nine endpoints answer from this machine unproxied", and it is stable because nothing the sweep does can change it. The exit sits on `127.0.0.1:2081` with nothing ever connecting to it. The previous variation — including your 9/9 — came from the host engine actually being in the path.

That is the same class of lie ADR-0037 exists to prevent, and ADR-0040 already states the rule correctly: *the probe measures whatever datapath is steering*. The datapath just moved from "host rule" to "the exit's SOCKS listener".

## The fix

The probe has to enter the exit at its **published port** — the second hop of the documented path (`app → 127.0.0.1:<208x> → nfqws → out`; the published port now comes from the same 208x AUX pool, ADR-0047). Then the request terminates at the container's SOCKS listener and `sing-box` opens a new connection inside the netns, where the rule and `nfqws` are — the scope, exactly as designed.
