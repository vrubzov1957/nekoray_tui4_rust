//! Deciding whether traffic is really going through WARP (handbook §12.4 — W-2).
//!
//! # The one honest question
//!
//! `GET https://www.cloudflare.com/cdn-cgi/trace` through the sidecar's own SOCKS port, and the
//! body must contain `warp=on` or `warp=plus`. Not "the request succeeded" — a request that succeeds
//! through a proxy which is not the tunnel proves only that *something* answered. `warp=off` is a
//! perfectly good HTTP 200 from a perfectly good edge, and treating it as success is how an indicator
//! ends up claiming a tunnel that carries nothing (rule §22.18).
//!
//! # `parse_trace` is pure, and is where the judgement lives
//!
//! The parser takes text and returns a [`WarpVerdict`]. No client, no timeout, no proxy. That is what
//! makes the difference between `off`, `unreachable` and `error` testable at all — three outcomes
//! that a network-touching test could not separate, and that the user needs separated, because they
//! mean three different problems.
//!
//! # Why one attempt and no redirects
//!
//! The request budget is 8 s, one attempt, no redirects (ADR-0051), and the retry lives one level up
//! in the actor rather than here. A probe that retries internally hides a slow variant behind a
//! patient one: `warp test` is a *comparison* of variants, and comparison requires each of them to
//! get the same chance.

use neko_domain::{ErrorCode, PublicError, warp::WarpProbeReport, warp::WarpVerdict};
use std::net::SocketAddr;
use std::time::{Duration, Instant};

/// What `cdn-cgi/trace` returns for a tunnelled client.
pub const TRACE_URL: &str = "https://www.cloudflare.com/cdn-cgi/trace";

/// The per-variant request budget. Handbook §12.4.
pub const PROBE_TIMEOUT: Duration = Duration::from_secs(8);

/// Read `warp=` out of a `cdn-cgi/trace` body.
///
/// The five verdicts are distinguished like this:
///
/// | body | verdict | meaning |
/// |---|---|---|
/// | `warp=on` | [`WarpVerdict::On`] | the tunnel is carrying this request |
/// | `warp=plus` | [`WarpVerdict::Plus`] | the same, on a paid plan |
/// | `warp=off` | [`WarpVerdict::Off`] | Cloudflare answered, and says this is not WARP |
/// | no `warp=` line at all | [`WarpVerdict::Error`] | something answered that is not a trace |
/// | another value | [`WarpVerdict::Error`] | a trace from something we do not know |
///
/// The last two are one verdict, not two. The interface cannot do anything differently for "an
/// unfamiliar warp value" and "not a trace at all", so splitting them would add a state the interface
/// has no rendering for.
///
/// The reported latency is the trace's own `warp_latency` when the body carries one, and `None`
/// otherwise. [`probe`] substitutes its own request time when the body has none, because an endpoint
/// scan needs a number to rank — but the parser itself does not invent one: it only reads the body.
#[must_use]
pub fn parse_trace(body: &str) -> WarpVerdict {
    parse_trace_body(body).verdict
}

/// Everything a `cdn-cgi/trace` body says that the runtime acts on (`ADR-0217`).
///
/// `verdict` is the tunnel question; `colo`/`loc`/`ip` are what the endpoint **is**, and the
/// scanner and the table need them. `latency_ms` is the body's own `warp_latency`, when it carries
/// one; the caller may substitute its request time when it does not.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Trace {
    pub verdict: WarpVerdict,
    /// `warp_latency=` from the body, when present. Cloudflare's number, not ours.
    pub latency_ms: Option<u32>,
    /// `colo=` — the point of presence the tunnel exits through (`ARN`, `DME`, …).
    pub colo: Option<String>,
    /// `loc=` — the country Cloudflare sees the client from. Not the same thing as `colo`.
    pub loc: Option<String>,
    /// `ip=` — the egress address Cloudflare reports for this device.
    pub ip: Option<String>,
}

impl Default for Trace {
    /// `Error` rather than `Unreachable`: a value constructed without a body has not failed to
    /// reach anything, and the parser is the only thing that may claim an unreachable edge.
    fn default() -> Self {
        Self {
            verdict: WarpVerdict::Error,
            latency_ms: None,
            colo: None,
            loc: None,
            ip: None,
        }
    }
}

/// Parse a trace body once into every field the product reads.
///
/// A line-oriented format, so the last value of a key wins for the same reason [`parse_trace`]
/// documents: a body that carries two is malformed either way, and the later one is the one the
/// tunnel's own answer ended with. Only `warp=` decides the verdict; `colo`/`loc`/`ip` are optional
/// and never make a body invalid — an edge that omits `colo` still tunnels.
#[must_use]
pub fn parse_trace_body(body: &str) -> Trace {
    let mut warp = None;
    let mut colo = None;
    let mut loc = None;
    let mut ip = None;
    for line in body.lines() {
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let value = value.trim();
        match key.trim() {
            "warp" => warp = Some(value),
            "colo" => colo = non_empty(value),
            "loc" => loc = non_empty(value),
            "ip" => ip = non_empty(value),
            _ => {}
        }
    }
    Trace {
        verdict: match warp {
            Some("on") => WarpVerdict::On,
            Some("plus") => WarpVerdict::Plus,
            Some("off") => WarpVerdict::Off,
            _ => WarpVerdict::Error,
        },
        latency_ms: parse_latency_ms(body),
        colo,
        loc,
        ip,
    }
}

fn non_empty(value: &str) -> Option<String> {
    (!value.is_empty()).then(|| value.to_owned())
}

/// The latency the same body reports, if it reports one.
#[must_use]
pub fn parse_latency_ms(body: &str) -> Option<u32> {
    body.lines()
        .find_map(|line| line.strip_prefix("warp_latency="))
        .and_then(|value| value.trim().parse::<u32>().ok())
}

/// One probe of one variant: the request, then [`parse_trace`] on whatever came back.
///
/// A transport failure or a timeout is [`WarpVerdict::Unreachable`], never [`WarpVerdict::Error`]:
/// "nothing answered" and "something answered with something we do not understand" are the two
/// answers the user acts on differently, and collapsing them is how a broken variant looks like a
/// misconfigured one.
///
/// # Errors
///
/// Never. A probe that cannot be performed is a verdict, not an exception — the caller puts verdicts
/// in a table and shows them, and an `Err` here would mean the one variant that failed to be probed
/// is the one missing from the table.
pub async fn probe(variant_id: &str, socks: SocketAddr, at_ms: i64) -> WarpProbeReport {
    let Ok(proxy) = reqwest::Proxy::all(format!("socks5h://{socks}")) else {
        return report(
            variant_id,
            at_ms,
            WarpVerdict::Unreachable,
            None,
            Some(format!("{socks} is not a usable SOCKS address")),
        );
    };
    let client = match reqwest::Client::builder()
        // SOCKS5 with remote DNS, so the probe's own name lookup goes through the tunnel too: a
        // local resolution would prove the local resolver works, not the tunnel.
        .proxy(proxy)
        // ADR-0051: a redirect is not an answer about this endpoint, and following one would let a
        // 302 to anywhere count as a successful probe.
        .redirect(reqwest::redirect::Policy::none())
        .timeout(PROBE_TIMEOUT)
        .build()
    {
        Ok(client) => client,
        Err(error) => {
            return report(
                variant_id,
                at_ms,
                WarpVerdict::Unreachable,
                None,
                Some(format!("cannot build the probe client: {error}")),
            );
        }
    };
    let started = Instant::now();
    match client.get(TRACE_URL).send().await {
        Ok(response) => {
            let status = response.status();
            let body = response.text().await.unwrap_or_default();
            if !status.is_success() {
                return report(
                    variant_id,
                    at_ms,
                    WarpVerdict::Unreachable,
                    None,
                    Some(format!(
                        "the trace endpoint answered HTTP {status} after {} ms; a redirect or an \
                         error page is not a tunnel",
                        started.elapsed().as_millis()
                    )),
                );
            }
            let trace = parse_trace_body(&body);
            let verdict = trace.verdict;
            let detail = if verdict == WarpVerdict::Error {
                Some(format!(
                    "the answer carried no `warp=` line this build understands ({} bytes)",
                    body.len()
                ))
            } else {
                None
            };
            // Cloudflare's `warp_latency` is preferred when the body carries one; otherwise the
            // request's own round trip is the only number the tunnel offered, and the scanner needs
            // a latency to rank an endpoint (`ADR-0217`). It is marked as ours by being the value
            // this function measured, not by a second field: a reader who cares can still tell from
            // the body, and the table only ranks.
            let elapsed = u32::try_from(started.elapsed().as_millis()).unwrap_or(u32::MAX);
            report_with_trace(variant_id, at_ms, trace, Some(elapsed), detail)
        }
        Err(error) => report(
            variant_id,
            at_ms,
            WarpVerdict::Unreachable,
            None,
            Some(format!(
                "{} after {} ms",
                crate::warp::redact::redact(&error.to_string()),
                started.elapsed().as_millis()
            )),
        ),
    }
}

fn report(
    variant: &str,
    at_ms: i64,
    verdict: WarpVerdict,
    latency_ms: Option<u32>,
    detail: Option<String>,
) -> WarpProbeReport {
    report_with_trace(
        variant,
        at_ms,
        Trace {
            verdict,
            latency_ms,
            ..Trace::default()
        },
        None,
        detail,
    )
}

/// Build the report from a parsed trace, with `elapsed_ms` as the latency when the body had none.
fn report_with_trace(
    variant: &str,
    at_ms: i64,
    trace: Trace,
    elapsed_ms: Option<u32>,
    detail: Option<String>,
) -> WarpProbeReport {
    WarpProbeReport {
        variant: variant.to_owned(),
        at_ms,
        verdict: trace.verdict,
        latency_ms: trace.latency_ms.or(elapsed_ms),
        colo: trace.colo,
        loc: trace.loc,
        ip: trace.ip,
        // Already redacted at the point of construction (handbook §15.2): this struct is serialized
        // into events and API responses, so there is no second place to filter.
        detail: detail.map(|text| crate::warp::redact::redact(&text)),
    }
}

/// The error an exhausted variant walk produces, with every attempt attached.
///
/// Handled here rather than in the caller because the shape is a contract: handbook §11.3 says the
/// incident carries the per-variant table so the user can tell "nothing answered" from "everything
/// answered and none of it was us". A caller that built its own message would eventually build one
/// without that distinction.
///
/// `attempts` empty is a different message from `attempts` full of failures. Since `ADR-0083` the
/// table is never empty, so the empty case is a guard rather than the state this product lives in.
///
/// # Errors
///
/// Always; the return type is `Result` so the call site reads as a fallible operation rather than as
/// a value that happens to be an error later.
pub fn unreachable(attempts: Vec<WarpProbeReport>) -> PublicError {
    let code = ErrorCode::WarpUnreachable;
    if attempts.is_empty() {
        return PublicError::new(code, "no WARP variant was tried").detail(
            "the variant walk produced no attempt — the table was empty or every entry was \
                 skipped before it could be probed",
        );
    }
    let summary: Vec<String> = attempts
        .iter()
        .map(|attempt| {
            let latency = attempt
                .latency_ms
                .map_or_else(String::new, |ms| format!(", {ms} ms"));
            format!("{}: {}{latency}", attempt.variant, attempt.verdict.as_str())
        })
        .collect();
    let (none_answered, none_tunnelled) = (
        attempts
            .iter()
            .all(|a| a.verdict == WarpVerdict::Unreachable),
        attempts.iter().all(|a| !a.verdict.is_tunnelled()),
    );
    let advice = if none_answered {
        "no variant answered at all — this is a network problem, not a WARP one; try another \
         network, or register through `--via`"
    } else if none_tunnelled {
        "the variants answered but none reported `warp=on`; try the other transport, or another network"
    } else {
        "try another variant, or another network"
    };
    PublicError::new(code, "WARP is not reachable through any variant")
        .detail(format!("{}; {advice}", summary.join(", ")))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The three bodies Cloudflare actually returns, as fixtures rather than as prose.
    const ON: &str = "fl=123abc\nh=www.cloudflare.com\nip=172.16.0.2\nts=1700000000.1\nwarp=on\nwarp_latency=42\ngateway=off\n";
    const PLUS: &str =
        "fl=123abc\nh=www.cloudflare.com\nip=172.16.0.2\nwarp=plus\nwarp_latency=17\n";
    const OFF: &str = "fl=123abc\nh=www.cloudflare.com\nip=203.0.113.7\nwarp=off\n";

    #[test]
    fn the_three_real_bodies_parse_to_three_verdicts() {
        assert_eq!(parse_trace(ON), WarpVerdict::On);
        assert_eq!(parse_trace(PLUS), WarpVerdict::Plus);
        assert_eq!(parse_trace(OFF), WarpVerdict::Off);
    }

    /// Only `on|plus` counts. This is the predicate rule §22.18 is written in terms of, and it is
    /// worth a test that fails if someone widens it.
    #[test]
    fn only_on_and_plus_are_a_tunnel() {
        assert!(WarpVerdict::On.is_tunnelled());
        assert!(WarpVerdict::Plus.is_tunnelled());
        assert!(!WarpVerdict::Off.is_tunnelled());
        assert!(!WarpVerdict::Unreachable.is_tunnelled());
        assert!(!WarpVerdict::Error.is_tunnelled());
    }

    #[test]
    fn a_body_without_a_warp_line_is_an_error_and_not_off() {
        // The distinction that matters: `off` is Cloudflare telling us the request was not tunnelled;
        // no line at all is something else entirely answering.
        for body in [
            "",
            "<html>blocked</html>",
            "fl=1\nh=www.cloudflare.com\n",
            "warp\n",
            "warp=\n",
            "notwarp=on\n",
            "warp=onx\n",
        ] {
            assert_eq!(
                parse_trace(body),
                WarpVerdict::Error,
                "body {body:?} must not read as a tunnel"
            );
        }
    }

    #[test]
    fn parsing_tolerates_the_ways_a_body_actually_differs() {
        // CRLF, stray spaces, a `warp=` line that is not the first, extra keys.
        assert_eq!(parse_trace("fl=1\r\nwarp=plus\r\n"), WarpVerdict::Plus);
        assert_eq!(parse_trace("fl=1\nwarp = on\n"), WarpVerdict::On);
        assert_eq!(
            parse_trace("a=1\nb=2\nc=3\nwarp=on\nd=4"),
            WarpVerdict::On,
            "position in the body must not matter"
        );
        // The last value wins, which is what a line-oriented format does.
        assert_eq!(parse_trace("warp=off\nwarp=on\n"), WarpVerdict::On);
    }

    #[test]
    fn the_latency_is_clouds_and_ours_when_the_body_has_one() {
        assert_eq!(parse_latency_ms(ON), Some(42));
        assert_eq!(parse_latency_ms(PLUS), Some(17));
        assert_eq!(parse_latency_ms(OFF), None, "no warp_latency line");
        assert_eq!(parse_latency_ms("warp_latency=not-a-number"), None);
    }

    /// The trace names the route, and the ranking number is Cloudflare's when the body carries it
    /// and ours when it does not (`ADR-0217`). An edge that omits `colo` still tunnels — it just has
    /// no route to show.
    #[test]
    fn the_trace_carries_the_colo_and_ranks_by_the_body_latency_when_it_has_one() {
        let trace = parse_trace_body("colo=ARN\nloc=RU\nip=172.16.0.2\nwarp=on\nwarp_latency=42\n");
        assert_eq!(trace.colo.as_deref(), Some("ARN"));
        assert_eq!(trace.loc.as_deref(), Some("RU"));
        assert_eq!(trace.ip.as_deref(), Some("172.16.0.2"));
        let report = report_with_trace("wg:arn", 7, trace, Some(999), None);
        assert_eq!(report.latency_ms, Some(42), "the body's number wins");
        assert_eq!(report.colo.as_deref(), Some("ARN"));

        let trace = parse_trace_body("colo=DME\nwarp=on\n");
        let report = report_with_trace("wg:dme", 7, trace, Some(38), None);
        assert_eq!(
            report.latency_ms,
            Some(38),
            "no `warp_latency`: the measured round trip is the only number there is"
        );
        assert_eq!(report.colo.as_deref(), Some("DME"));

        let trace = parse_trace_body("warp=on\ncolo=\n");
        assert_eq!(trace.colo, None, "an empty value is no value");
        assert_eq!(trace.verdict, WarpVerdict::On, "and it is still a tunnel");
    }

    /// The incident text is the user's only clue, so the two cases must not read the same.
    #[test]
    fn nothing_answered_and_nothing_tunnelled_say_different_things() {
        let silent = unreachable(vec![
            report("h3", 1, WarpVerdict::Unreachable, None, None),
            report("h2", 2, WarpVerdict::Unreachable, None, None),
        ]);
        assert_eq!(silent.code, ErrorCode::WarpUnreachable);
        let silent_detail = silent.detail.as_deref().unwrap_or_default().to_owned();
        assert!(silent_detail.contains("network"), "{silent_detail:?}");
        assert!(
            !silent_detail.contains("warp=on"),
            "the network case must not tell the user to pick a variant"
        );

        let answered = unreachable(vec![
            report("h3", 1, WarpVerdict::Off, None, None),
            report("h2", 2, WarpVerdict::Unreachable, None, None),
        ]);
        let answered_detail = answered.detail.as_deref().unwrap_or_default().to_owned();
        assert!(
            answered_detail.contains("warp=on") && answered_detail.contains("transport"),
            "a reachable edge that is not ours is a different problem: {answered_detail:?}"
        );
    }

    #[test]
    fn an_empty_attempt_list_says_nothing_was_tried_rather_than_everything_failed() {
        let error = unreachable(Vec::new());
        let detail = error.detail.as_deref().unwrap_or_default().to_owned();
        assert!(
            detail.contains("no attempt"),
            "the detail says no attempt happened, rather than blaming the variants that never \
             ran: {detail:?}"
        );
        assert!(
            !detail.contains("h3") && !detail.contains("h2"),
            "and must not list variants that were never started"
        );
    }

    #[test]
    fn the_summary_names_every_variant_that_was_tried() {
        let error = unreachable(vec![
            report("h3", 1, WarpVerdict::Unreachable, None, None),
            report("h2", 2, WarpVerdict::Off, Some(9), None),
        ]);
        let detail = error.detail.as_deref().unwrap_or_default().to_owned();
        assert!(detail.contains("h3"), "{detail:?}");
        assert!(detail.contains("h2"), "{detail:?}");
        assert!(
            detail.contains("9 ms"),
            "and the latency, which is how variants are ranked"
        );
    }

    /// A detail built from an error string is redacted at construction, because the error may quote a
    /// URL and `reqwest` may echo a proxy line.
    #[test]
    fn a_report_detail_is_redacted_before_it_leaves_this_module() {
        let report = report(
            "h3",
            1,
            WarpVerdict::Unreachable,
            None,
            Some(
                "failed: {\"private_key\":\"AAAABBBBCCCCDDDDEEEEFFFFGGGGHHHHIIIIJJJJKKKK\"}"
                    .to_owned(),
            ),
        );
        let detail = report.detail.expect("detail");
        assert!(
            !detail.contains("AAAABBBBCCCCDDDD"),
            "a secret echoed into a detail is a leak with three downstream copies: {detail:?}"
        );
        assert!(detail.contains("<redacted>") || detail.contains("…"));
    }
}
