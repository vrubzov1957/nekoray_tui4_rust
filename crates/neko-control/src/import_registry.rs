use neko_domain::{ErrorCode, ImportPreview, PublicError};
use std::{
    collections::HashMap,
    time::{Duration, Instant},
};
use tokio::sync::{mpsc, oneshot};
use uuid::Uuid;
const QUEUE: usize = 64;
const TTL: Duration = Duration::from_secs(600);
#[derive(Debug, Clone)]
pub struct ImportRegistry {
    tx: mpsc::Sender<Cmd>,
}
#[derive(Debug)]
enum Cmd {
    Put {
        preview: ImportPreview,
        reply: oneshot::Sender<String>,
    },
    Take {
        token: String,
        reply: oneshot::Sender<Result<ImportPreview, PublicError>>,
    },
    CarriesWgx {
        token: String,
        reply: oneshot::Sender<Result<bool, PublicError>>,
    },
}
impl ImportRegistry {
    #[must_use]
    pub fn spawn() -> Self {
        let (tx, mut rx) = mpsc::channel(QUEUE);
        tokio::spawn(async move {
            let mut map: HashMap<String, (Instant, ImportPreview)> = HashMap::new();
            while let Some(cmd) = rx.recv().await {
                map.retain(|_, (at, _)| at.elapsed() < TTL);
                match cmd {
                    Cmd::Put { mut preview, reply } => {
                        let token = Uuid::now_v7().to_string();
                        preview.token = token.clone();
                        map.insert(token.clone(), (Instant::now(), preview));
                        let _ = reply.send(token);
                    }
                    Cmd::Take { token, reply } => {
                        let value = map.remove(&token).map(|(_, v)| v).ok_or_else(|| {
                            PublicError::new(
                                ErrorCode::ImportExpired,
                                "import preview is missing or expired",
                            )
                        });
                        let _ = reply.send(value);
                    }
                    Cmd::CarriesWgx { token, reply } => {
                        let value = map
                            .get(&token)
                            .map(|(_, v)| {
                                v.servers.iter().any(|draft| {
                                    matches!(draft.spec, neko_domain::ServerSpec::Wgx(_))
                                })
                            })
                            .ok_or_else(|| {
                                PublicError::new(
                                    ErrorCode::ImportExpired,
                                    "import preview is missing or expired",
                                )
                            });
                        let _ = reply.send(value);
                    }
                }
            }
        });
        Self { tx }
    }
    pub async fn put(&self, p: ImportPreview) -> String {
        let (tx, rx) = oneshot::channel();
        let _ = self
            .tx
            .send(Cmd::Put {
                preview: p,
                reply: tx,
            })
            .await;
        rx.await.unwrap_or_default()
    }
    pub async fn take(&self, token: String) -> Result<ImportPreview, PublicError> {
        let (tx, rx) = oneshot::channel();
        self.tx
            .send(Cmd::Take { token, reply: tx })
            .await
            .map_err(|_| PublicError::new(ErrorCode::Internal, "import registry stopped"))?;
        rx.await
            .map_err(|_| PublicError::new(ErrorCode::Internal, "import registry stopped"))?
    }

    /// Whether the preview behind `token` carries a `Wgx` draft, **without** consuming it.
    ///
    /// The commit asks the destination question before it takes the token: a refusal must leave the
    /// preview usable so the user can switch groups and press Enter again, instead of being sent back
    /// to the paste box because a check ate the token. Only the one bit is returned — cloning a
    /// preview with tens of thousands of servers to answer a yes/no question would be the wrong
    /// trade.
    pub async fn carries_wgx(&self, token: String) -> Result<bool, PublicError> {
        let (tx, rx) = oneshot::channel();
        self.tx
            .send(Cmd::CarriesWgx { token, reply: tx })
            .await
            .map_err(|_| PublicError::new(ErrorCode::Internal, "import registry stopped"))?;
        rx.await
            .map_err(|_| PublicError::new(ErrorCode::Internal, "import registry stopped"))?
    }
}
