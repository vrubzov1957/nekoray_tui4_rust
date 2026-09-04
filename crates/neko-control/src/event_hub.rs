use neko_domain::{Event, EventEnvelope, InstanceId, LogLevel, PublicLogEntry};
use std::collections::VecDeque;
use tokio::sync::{broadcast, mpsc, oneshot};

const QUEUE: usize = 512;
const REPLAY_COUNT: usize = 4096;
const REPLAY_BYTES: usize = 8 * 1024 * 1024;
const LOG_RING: usize = 10_000;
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
    ReplaySubscribe {
        after: u64,
        reply: oneshot::Sender<(Replay, broadcast::Receiver<EventEnvelope>)>,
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
                    Cmd::Emit(event) => {
                        seq = seq.saturating_add(1);
                        if let Event::LogBatch { entries, .. } = &event {
                            for e in entries {
                                if logs.len() == LOG_RING {
                                    logs.pop_front();
                                }
                                logs.push_back(e.clone());
                            }
                        }
                        let env = EventEnvelope {
                            instance_id,
                            seq,
                            at_ms: now_ms(),
                            event,
                        };
                        let size = serde_json::to_vec(&env).map_or(0, |v| v.len());
                        ring.push_back((size, env.clone()));
                        bytes = bytes.saturating_add(size);
                        while ring.len() > REPLAY_COUNT || bytes > REPLAY_BYTES {
                            if let Some((s, _)) = ring.pop_front() {
                                bytes = bytes.saturating_sub(s);
                            }
                        }
                        let _ = btx.send(env);
                    }
                    Cmd::Log { level, message } => {
                        // Allocate the public log entry sequence in the same owner turn as the
                        // EventEnvelope. This keeps LogBatch from/to/entry sequence aligned even
                        // when runtime/catalog events are emitted concurrently.
                        seq = seq.saturating_add(1);
                        let entry = PublicLogEntry {
                            seq,
                            at_ms: now_ms(),
                            level,
                            message: sanitize(&message),
                        };
                        if logs.len() == LOG_RING {
                            logs.pop_front();
                        }
                        logs.push_back(entry.clone());
                        let event = Event::LogBatch {
                            from_seq: seq,
                            to_seq: seq,
                            entries: vec![entry],
                        };
                        let env = EventEnvelope {
                            instance_id,
                            seq,
                            at_ms: now_ms(),
                            event,
                        };
                        let size = serde_json::to_vec(&env).map_or(0, |v| v.len());
                        ring.push_back((size, env.clone()));
                        bytes = bytes.saturating_add(size);
                        while ring.len() > REPLAY_COUNT || bytes > REPLAY_BYTES {
                            if let Some((s, _)) = ring.pop_front() {
                                bytes = bytes.saturating_sub(s);
                            }
                        }
                        let _ = btx.send(env);
                    }
                    Cmd::Replay { after, reply } => {
                        let first = ring.front().map_or(seq + 1, |(_, e)| e.seq);
                        let value = replay_from(&ring, first, seq, after);
                        let _ = reply.send(value);
                    }
                    Cmd::ReplaySubscribe { after, reply } => {
                        // Replay calculation and receiver creation happen in one owner turn, so an
                        // event cannot land in the gap between snapshot replay and live delivery.
                        let first = ring.front().map_or(seq + 1, |(_, e)| e.seq);
                        let value = replay_from(&ring, first, seq, after);
                        let receiver = btx.subscribe();
                        let _ = reply.send((value, receiver));
                    }
                    Cmd::Logs {
                        after,
                        limit,
                        reply,
                    } => {
                        let v = logs
                            .iter()
                            .filter(|e| e.seq > after)
                            .take(limit.min(5000))
                            .cloned()
                            .collect();
                        let _ = reply.send(v);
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
    pub async fn replay_and_subscribe(&self, after: u64) -> (Replay, EventSubscription) {
        let (tx, rx) = oneshot::channel();
        let _ = self
            .tx
            .send(Cmd::ReplaySubscribe { after, reply: tx })
            .await;
        match rx.await {
            Ok((replay, receiver)) => (replay, EventSubscription { receiver }),
            Err(_) => {
                let (_, receiver) = broadcast::channel(1);
                (Replay::Gap { latest: 0 }, EventSubscription { receiver })
            }
        }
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
fn replay_from(
    ring: &VecDeque<(usize, EventEnvelope)>,
    first: u64,
    latest: u64,
    after: u64,
) -> Replay {
    if after.saturating_add(1) < first {
        Replay::Gap { latest }
    } else {
        Replay::Events(
            ring.iter()
                .filter(|(_, event)| event.seq > after)
                .map(|(_, event)| event.clone())
                .collect(),
        )
    }
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |v| i64::try_from(v.as_millis()).unwrap_or(i64::MAX))
}
fn sanitize(v: &str) -> String {
    v.chars()
        .filter(|c| !matches!(*c, '\u{001b}' | '\u{009b}' | '\u{009d}'))
        .take(2000)
        .collect()
}
