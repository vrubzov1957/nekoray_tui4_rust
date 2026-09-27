use neko_domain::{Event, EventEnvelope, InstanceId, LogLevel, PublicLogEntry};
use std::collections::VecDeque;
use tokio::sync::{broadcast, mpsc, oneshot};

const QUEUE: usize = 512;
const REPLAY_COUNT: usize = 4096;
const REPLAY_BYTES: usize = 8 * 1024 * 1024;
const LOG_RING: usize = 5000;
const PUBLIC_LOG_LINE_CHARS: usize = 2000;

#[derive(Debug, Clone)]
pub struct EventHub {
    tx: mpsc::Sender<Cmd>,
}

#[derive(Debug)]
enum Cmd {
    Emit(Event),
    Log {
        level: LogLevel,
        message: String,
    },
    Replay {
        after: u64,
        reply: oneshot::Sender<Replay>,
    },
    Logs {
        after: u64,
        limit: usize,
        reply: oneshot::Sender<Vec<PublicLogEntry>>,
    },
    Subscribe {
        reply: oneshot::Sender<broadcast::Receiver<EventEnvelope>>,
    },
    Stats {
        reply: oneshot::Sender<(u64, usize)>,
    },
}

#[derive(Debug, Clone)]
pub enum Replay {
    Events(Vec<EventEnvelope>),
    Gap { latest: u64 },
}

#[derive(Debug)]
pub struct EventSubscription {
    pub receiver: broadcast::Receiver<EventEnvelope>,
}

impl EventHub {
    #[must_use]
    pub fn spawn(instance_id: InstanceId) -> Self {
        let (tx, mut rx) = mpsc::channel(QUEUE);
        let (btx, _) = broadcast::channel(QUEUE);
        tokio::spawn(async move {
            let mut seq = 0u64;
            let mut ring: VecDeque<(usize, EventEnvelope)> = VecDeque::new();
            let mut bytes = 0usize;
            let mut logs: VecDeque<PublicLogEntry> = VecDeque::new();
            while let Some(cmd) = rx.recv().await {
                match cmd {
                    Cmd::Emit(event) => push_event(
                        instance_id,
                        &mut seq,
                        &mut ring,
                        &mut bytes,
                        &mut logs,
                        &btx,
                        now_ms(),
                        event,
                    ),
                    Cmd::Log { level, message } => {
                        let message = sanitize(&message);
                        if message.is_empty() {
                            continue;
                        }
                        let event_seq = seq.saturating_add(1);
                        let at_ms = now_ms();
                        let event = Event::LogBatch {
                            from_seq: event_seq,
                            to_seq: event_seq,
                            entries: vec![PublicLogEntry {
                                seq: event_seq,
                                at_ms,
                                level,
                                message,
                            }],
                        };
                        push_event(
                            instance_id,
                            &mut seq,
                            &mut ring,
                            &mut bytes,
                            &mut logs,
                            &btx,
                            at_ms,
                            event,
                        );
                    }
                    Cmd::Replay { after, reply } => {
                        let first = ring.front().map_or(seq + 1, |(_, e)| e.seq);
                        let value = if after + 1 < first {
                            Replay::Gap { latest: seq }
                        } else {
                            Replay::Events(
                                ring.iter()
                                    .filter(|(_, e)| e.seq > after)
                                    .map(|(_, e)| e.clone())
                                    .collect(),
                            )
                        };
                        let _ = reply.send(value);
                    }
                    Cmd::Logs {
                        after,
                        limit,
                        reply,
                    } => {
                        let value = logs
                            .iter()
                            .filter(|entry| entry.seq > after)
                            .take(limit.min(5000))
                            .cloned()
                            .collect();
                        let _ = reply.send(value);
                    }
                    Cmd::Subscribe { reply } => {
                        let _ = reply.send(btx.subscribe());
                    }
                    Cmd::Stats { reply } => {
                        let _ = reply.send((seq, ring.len()));
                    }
                }
            }
        });
        Self { tx }
    }

    pub async fn emit(&self, event: Event) {
        let _ = self.tx.send(Cmd::Emit(event)).await;
    }

    pub async fn replay(&self, after: u64) -> Replay {
        let (tx, rx) = oneshot::channel();
        let _ = self.tx.send(Cmd::Replay { after, reply: tx }).await;
        rx.await.unwrap_or(Replay::Gap { latest: 0 })
    }

    pub async fn subscribe(&self) -> EventSubscription {
        let (tx, rx) = oneshot::channel();
        let _ = self.tx.send(Cmd::Subscribe { reply: tx }).await;
        EventSubscription {
            receiver: rx.await.expect("event hub alive"),
        }
    }

    pub async fn logs(&self, after: u64, limit: usize) -> Vec<PublicLogEntry> {
        let (tx, rx) = oneshot::channel();
        let _ = self
            .tx
            .send(Cmd::Logs {
                after,
                limit,
                reply: tx,
            })
            .await;
        rx.await.unwrap_or_default()
    }

    pub async fn stats(&self) -> (u64, usize) {
        let (tx, rx) = oneshot::channel();
        let _ = self.tx.send(Cmd::Stats { reply: tx }).await;
        rx.await.unwrap_or_default()
    }

    pub async fn log(&self, level: &str, message: impl Into<String>) {
        let level = match level {
            "debug" => LogLevel::Debug,
            "warn" => LogLevel::Warn,
            "event" => LogLevel::Event,
            "error" => LogLevel::Error,
            "critical" => LogLevel::Critical,
            "subscription" => LogLevel::Subscription,
            "success" => LogLevel::Success,
            _ => LogLevel::Info,
        };
        let _ = self
            .tx
            .send(Cmd::Log {
                level,
                message: message.into(),
            })
            .await;
    }
}

#[allow(clippy::too_many_arguments)]
fn push_event(
    instance_id: InstanceId,
    seq: &mut u64,
    ring: &mut VecDeque<(usize, EventEnvelope)>,
    bytes: &mut usize,
    logs: &mut VecDeque<PublicLogEntry>,
    btx: &broadcast::Sender<EventEnvelope>,
    at_ms: i64,
    event: Event,
) {
    *seq = seq.saturating_add(1);
    if let Event::LogBatch { entries, .. } = &event {
        for entry in entries {
            if logs.len() == LOG_RING {
                logs.pop_front();
            }
            logs.push_back(entry.clone());
        }
    }
    let env = EventEnvelope {
        instance_id,
        seq: *seq,
        at_ms,
        event,
    };
    let size = serde_json::to_vec(&env).map_or(0, |value| value.len());
    ring.push_back((size, env.clone()));
    *bytes = bytes.saturating_add(size);
    while ring.len() > REPLAY_COUNT || *bytes > REPLAY_BYTES {
        if let Some((size, _)) = ring.pop_front() {
            *bytes = bytes.saturating_sub(size);
        }
    }
    let _ = btx.send(env);
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |value| {
            i64::try_from(value.as_millis()).unwrap_or(i64::MAX)
        })
}

fn sanitize(value: &str) -> String {
    let without_ansi = strip_terminal_sequences(value);
    let flattened = without_ansi
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    strip_runtime_prefixes(&flattened)
        .chars()
        .take(PUBLIC_LOG_LINE_CHARS)
        .collect::<String>()
        .trim()
        .to_owned()
}

fn strip_terminal_sequences(value: &str) -> String {
    let mut output = String::with_capacity(value.len());
    let mut chars = value.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '\u{001b}' => match chars.peek().copied() {
                Some('[') => {
                    chars.next();
                    consume_csi(&mut chars);
                }
                Some(']') => {
                    chars.next();
                    consume_osc(&mut chars);
                }
                Some(_) => {
                    chars.next();
                }
                None => {}
            },
            '\u{009b}' => consume_csi(&mut chars),
            '\u{009d}' => consume_osc(&mut chars),
            '\u{009c}' | '\u{007f}' => {}
            control if control.is_control() && !matches!(control, '\n' | '\r' | '\t') => {}
            other => output.push(other),
        }
    }
    strip_literal_escaped_ansi(&output)
}

fn consume_csi<I>(chars: &mut std::iter::Peekable<I>)
where
    I: Iterator<Item = char>,
{
    for ch in chars.by_ref() {
        if ('@'..='~').contains(&ch) {
            break;
        }
    }
}

fn consume_osc<I>(chars: &mut std::iter::Peekable<I>)
where
    I: Iterator<Item = char>,
{
    while let Some(ch) = chars.next() {
        if matches!(ch, '\u{0007}' | '\u{009c}') {
            break;
        }
        if ch == '\u{001b}' && chars.peek().is_some_and(|next| *next == '\\') {
            chars.next();
            break;
        }
    }
}

fn strip_literal_escaped_ansi(value: &str) -> String {
    let mut output = String::with_capacity(value.len());
    let mut rest = value;
    loop {
        let x_pos = rest.find("\\x1b[");
        let u_pos = rest.find("\\u001b[");
        let pos = match (x_pos, u_pos) {
            (Some(x), Some(u)) => x.min(u),
            (Some(x), None) => x,
            (None, Some(u)) => u,
            (None, None) => {
                output.push_str(rest);
                break;
            }
        };
        output.push_str(&rest[..pos]);
        let prefix_len = if rest[pos..].starts_with("\\x1b[") {
            5
        } else {
            7
        };
        let sequence = &rest[pos + prefix_len..];
        let mut consumed = 0usize;
        for (idx, ch) in sequence.char_indices() {
            consumed = idx + ch.len_utf8();
            if ('@'..='~').contains(&ch) {
                break;
            }
        }
        rest = &sequence[consumed.min(sequence.len())..];
    }
    output
}

fn strip_runtime_prefixes(value: &str) -> String {
    let mut current = value.trim();
    if let Some(rest) = strip_bracket_clock(current) {
        current = rest;
    }
    let mut plane_badge = None;
    let lower = current.to_ascii_lowercase();
    if lower.starts_with("[tun]") {
        plane_badge = Some("[TUN]");
        current = current[5..].trim_start();
    } else if lower.starts_with("[aux]") {
        plane_badge = Some("[AUX]");
        current = current[5..].trim_start();
    }
    loop {
        let lower = current.to_ascii_lowercase();
        let prefix = ["[sing-box]", "[stdout]", "[stderr]"]
            .into_iter()
            .find(|prefix| lower.starts_with(*prefix));
        let Some(prefix) = prefix else { break };
        current = current[prefix.len()..].trim_start();
    }
    if let Some(rest) = strip_sing_box_timestamp(current) {
        current = rest;
    }
    let current = current.trim();
    match (plane_badge, current.is_empty()) {
        (Some(badge), false) => format!("{badge} {current}"),
        (Some(badge), true) => badge.to_owned(),
        (None, _) => current.to_owned(),
    }
}

fn strip_bracket_clock(value: &str) -> Option<&str> {
    let bytes = value.as_bytes();
    if bytes.len() < 10
        || bytes[0] != b'['
        || bytes[3] != b':'
        || bytes[6] != b':'
        || bytes[9] != b']'
    {
        return None;
    }
    if [1usize, 2, 4, 5, 7, 8]
        .into_iter()
        .all(|index| bytes[index].is_ascii_digit())
    {
        Some(value[10..].trim_start())
    } else {
        None
    }
}

fn strip_sing_box_timestamp(value: &str) -> Option<&str> {
    let (first, first_rest) = take_token(value)?;
    let (date, date_rest) = if looks_like_timezone(first) {
        take_token(first_rest)?
    } else {
        (first, first_rest)
    };
    let (time, rest) = take_token(date_rest)?;
    if looks_like_date(date) && looks_like_time(time) {
        Some(rest.trim_start())
    } else {
        None
    }
}

fn take_token(value: &str) -> Option<(&str, &str)> {
    let value = value.trim_start();
    if value.is_empty() {
        return None;
    }
    let split = value.find(char::is_whitespace).unwrap_or(value.len());
    Some((&value[..split], &value[split..]))
}

fn looks_like_timezone(value: &str) -> bool {
    let bytes = value.as_bytes();
    matches!(bytes.first().copied(), Some(b'+' | b'-'))
        && ((bytes.len() == 5 && bytes[1..].iter().all(u8::is_ascii_digit))
            || (bytes.len() == 6
                && bytes[3] == b':'
                && bytes[1..3].iter().all(u8::is_ascii_digit)
                && bytes[4..6].iter().all(u8::is_ascii_digit)))
}

fn looks_like_date(value: &str) -> bool {
    let bytes = value.as_bytes();
    bytes.len() == 10
        && bytes[4] == b'-'
        && bytes[7] == b'-'
        && bytes
            .iter()
            .enumerate()
            .all(|(index, byte)| matches!(index, 4 | 7) || byte.is_ascii_digit())
}

fn looks_like_time(value: &str) -> bool {
    let base = value.split_once('.').map_or(value, |(base, _)| base);
    let bytes = base.as_bytes();
    bytes.len() == 8
        && bytes[2] == b':'
        && bytes[5] == b':'
        && bytes
            .iter()
            .enumerate()
            .all(|(index, byte)| matches!(index, 2 | 5) || byte.is_ascii_digit())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitizer_strips_terminal_and_runtime_prefixes() {
        let value = "+0300 2026-09-05 06:37:44 \\x1b[36mINFO\\x1b[0m  inbound/socks: started\nnext";
        assert_eq!(sanitize(value), "INFO inbound/socks: started next");

        let raw_ansi = "\u{1b}[33mWARN\u{1b}[0m\tproxy failed";
        assert_eq!(sanitize(raw_ansi), "WARN proxy failed");
        assert_eq!(
            sanitize("[TUN] +0300 2026-09-05 06:37:44 INFO tun ready"),
            "[TUN] INFO tun ready"
        );
    }

    #[test]
    fn sanitizer_accepts_legacy_manager_prefixes() {
        assert_eq!(sanitize("[03:37:44] [sing-box] [stderr] hello"), "hello");
    }

    #[tokio::test]
    async fn log_sequence_is_allocated_by_event_owner() {
        let hub = EventHub::spawn(InstanceId::new());
        let mut subscription = hub.subscribe().await.receiver;
        hub.log("info", "first").await;
        hub.emit(Event::BackendReady {
            instance_id: InstanceId::new(),
        })
        .await;
        hub.log("warn", "third").await;

        let first = subscription.recv().await.expect("first event");
        let second = subscription.recv().await.expect("second event");
        let third = subscription.recv().await.expect("third event");
        assert_eq!((first.seq, second.seq, third.seq), (1, 2, 3));
        match third.event {
            Event::LogBatch { entries, .. } => assert_eq!(entries[0].seq, third.seq),
            other => panic!("expected log batch, got {other:?}"),
        }
    }
}
