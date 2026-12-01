#![allow(clippy::doc_markdown)]

//! The Proton acquire surface: one account, one catalogue, one ordinary `Wg` node.
//!
//! # What this layer owns
//!
//! The API client is in `neko_runtime::proton`; this module owns the **decisions**: when an account is
//! created or refreshed, when the two-hour catalogue cache may answer without a request, which server
//! row becomes a node, and what that node is named. It writes no network code and renders no config —
//! the node uses the existing `xray_wg` renderer and the existing `wgconf` grammar.
//!
//! # Why a guest account is one per installation
//!
//! Proton Free is one account at a time (the API reports `MaxConnect = 2`), and every node made from
//! it shares one WireGuard key. That is also what makes a country switch cheap: another node, same
//! certificate, no second registration (research doc §7.4).

use crate::warp::insert_proton_node;
use neko_domain::{
    ErrorCode, ImportFormat, ProtonAccountSummary, ProtonCatalog, ProtonServerSummary, PublicError,
    SourceKind, WarpDecoy, WgAccount, format_proton_node_name,
};
use neko_platform::AppPaths;
use neko_runtime::proton::{
    ProtonAccountStore, create_account, fetch_catalog, now_ms, now_secs, refresh_account,
};
use neko_runtime::warp::WireGuardMaterial;
use neko_store::DbHandle;
use serde::{Deserialize, Serialize};
use std::path::Path;

/// How long a catalogue snapshot may answer without a request (research doc §7.4: two hours).
pub const CATALOG_TTL_MS: i64 = 2 * 60 * 60 * 1_000;

/// What the panel opens with: the account summary and the last catalogue, both from disk.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProtonStatus {
    /// `None` before the first account is made.
    pub account: Option<ProtonAccountSummary>,
    /// The last snapshot, or `None` if none has ever been fetched.
    pub catalog: Option<ProtonCatalog>,
    /// Whether [`Self::catalog`] is older than [`CATALOG_TTL_MS`]. A stale snapshot is still shown —
    /// the research doc's rule is "cache and mark stale, never invent a list".
    pub catalog_stale: bool,
}

/// The result of creating/refreshing the account and fetching the catalogue.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProtonAcquired {
    pub account: ProtonAccountSummary,
    pub catalog: ProtonCatalog,
    /// Whether a new guest account was created rather than the existing one refreshed.
    pub created: bool,
    /// Whether the catalogue came from the cache rather than this request.
    pub cached: bool,
}

/// The node that was written into the unified group.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProtonNodeAdded {
    pub node_id: String,
    pub name: String,
    pub server: String,
    pub endpoint: String,
    pub port: u16,
}

/// The acquire surface. Built per call from handles, like [`crate::WarpAcquire`].
pub struct ProtonAcquire {
    paths: AppPaths,
    db: DbHandle,
}

impl std::fmt::Debug for ProtonAcquire {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ProtonAcquire")
            .field("proton_dir", &self.paths.proton_dir())
            .finish_non_exhaustive()
    }
}

impl ProtonAcquire {
    #[must_use]
    pub fn new(paths: AppPaths, db: DbHandle) -> Self {
        Self { paths, db }
    }

    /// The on-disk state, with no request.
    ///
    /// # Errors
    ///
    /// [`ErrorCode::ParseFailed`] for an account or catalogue file that does not parse. A missing file
    /// is an empty state, not a failure.
    pub fn status(&self) -> Result<ProtonStatus, PublicError> {
        let account = match ProtonAccountStore::new(self.paths.proton_account_file()).load() {
            Ok(account) => Some(account.summary()),
            Err(error) if error.code == ErrorCode::NotFound => None,
            Err(error) => return Err(error),
        };
        let catalog = self.read_catalog()?;
        let catalog_stale = catalog
            .as_ref()
            .is_none_or(|catalog| now_ms().saturating_sub(catalog.fetched_at_ms) > CATALOG_TTL_MS);
        Ok(ProtonStatus {
            account,
            catalog,
            catalog_stale,
        })
    }

    /// Create the account if there is none, refresh it if there is, and fetch the catalogue.
    ///
    /// `refresh` forces a catalogue request even when the cache is fresh. An account is **never**
    /// created just because the catalogue is stale: the catalogue needs the account's token, so the
    /// order is account first, then catalogue.
    ///
    /// # Errors
    ///
    /// Whatever the API or the store reports. [`ErrorCode::ProtonHumanVerification`] is terminal and
    /// must be shown, not retried.
    pub async fn acquire(
        &self,
        via: Option<u16>,
        refresh_catalog: bool,
    ) -> Result<ProtonAcquired, PublicError> {
        let via = via_url(via);
        let store = ProtonAccountStore::new(self.paths.proton_account_file());
        let mut created = false;
        let mut account = match store.load() {
            Ok(account) => account,
            Err(error) if error.code == ErrorCode::NotFound => {
                created = true;
                let (account, _plan) = create_account(via.as_deref(), now_secs()).await?;
                store.store(&account)?;
                account
            }
            Err(error) => return Err(error),
        };
        if !created {
            match refresh_account(&mut account, via.as_deref(), now_secs()).await {
                Ok(_plan) => store.store(&account)?,
                // The one failure that means the stored token is gone: replace the guest rather than
                // retry the same bearer token. A network failure is *not* this arm and must not mint
                // a second account.
                Err(error) if error.code == ErrorCode::AuthRequired => {
                    let (fresh, _plan) = create_account(via.as_deref(), now_secs()).await?;
                    store.store(&fresh)?;
                    account = fresh;
                    created = true;
                }
                Err(error) => return Err(error),
            }
        }

        let cached = self.read_catalog()?;
        let fresh = cached.as_ref().is_some_and(|catalog| {
            now_ms().saturating_sub(catalog.fetched_at_ms) <= CATALOG_TTL_MS
        });
        let (catalog, cached) = if let Some(catalog) = cached.filter(|_| fresh && !refresh_catalog)
        {
            (catalog, true)
        } else {
            let catalog = fetch_catalog(&account, via.as_deref(), now_ms()).await?;
            self.store_catalog(&catalog)?;
            (catalog, false)
        };
        // The account file is written before the catalogue: a failed catalogue must not discard a
        // fresh certificate, and the next `acquire` reuses it.
        Ok(ProtonAcquired {
            account: account.summary(),
            catalog,
            created,
            cached,
        })
    }

    /// Write the selected catalogue row as an ordinary `Wg` node in the labelled group.
    ///
    /// # Errors
    ///
    /// [`ErrorCode::NotFound`] when the account or catalogue has never been made, so the caller can
    /// say "run Acquire first" instead of guessing; [`ErrorCode::InvalidArgument`] for a port outside
    /// the measured list, and [`ErrorCode::WarpEndpointDuplicate`] for the same server/port pair.
    pub async fn create_node(
        &self,
        server_id: &str,
        port: u16,
        via: Option<u16>,
    ) -> Result<ProtonNodeAdded, PublicError> {
        if !neko_domain::PROTON_PORTS.contains(&port) {
            return Err(PublicError::new(
                ErrorCode::InvalidArgument,
                "that UDP port is not one Proton's WireGuard servers answer on",
            )
            .detail(format!(
                "{port} is outside the measured list {:?}",
                neko_domain::PROTON_PORTS
            )));
        }
        let store = ProtonAccountStore::new(self.paths.proton_account_file());
        let mut account = store.load().map_err(|error| {
            if error.code == ErrorCode::NotFound {
                PublicError::new(
                    ErrorCode::NotFound,
                    "no Proton account has been created yet",
                )
                .detail("open Source=Proton, press Enter on Account, then Create")
            } else {
                error
            }
        })?;
        // A certificate that has reached its refresh time is renewed before it is written into a
        // node name and a spec, so `est.` is the date the node will actually carry.
        if account.needs_certificate(now_secs()) {
            refresh_account(&mut account, via_url(via).as_deref(), now_secs()).await?;
            store.store(&account)?;
        }
        let catalog = self.read_catalog()?.ok_or_else(|| {
            PublicError::new(
                ErrorCode::NotFound,
                "the Proton catalogue has not been fetched",
            )
            .detail("press Enter on Account (or Acquire) before Create")
        })?;
        let server = catalog
            .servers
            .iter()
            .find(|server| server.id == server_id)
            .ok_or_else(|| {
                PublicError::new(
                    ErrorCode::NotFound,
                    "that server is not in the last Proton catalogue",
                )
                .detail(format!(
                    "{server_id:?}; the catalogue may have changed — refresh it and pick again"
                ))
            })?;
        let keys = account.keys()?;
        let decoy = proton_decoy()?;
        let name = format_proton_node_name(&server.country, &server.name, account.expires_at);
        let material = WireGuardMaterial {
            account: WgAccount {
                private_key: neko_domain::SecretString::new(keys.wg_private),
                address_v4: neko_domain::PROTON_TUNNEL_ADDRESS_V4.to_owned(),
                address_v6: String::new(),
                peer_public_key: server.public_key.clone(),
                mtu: neko_domain::PROTON_TUNNEL_MTU,
                reserved: None,
                pre_shared_key: None,
                keepalive: Some(25),
                device_id: String::new(),
                access_token: neko_domain::SecretString::new(""),
                // Exactly one measured port: the generic non-WARP probe is the right one, and a
                // Cloudflare `warp=on` probe would be answering for a provider this node is not.
                endpoint_ports: vec![port],
                created_at_ms: now_ms(),
            },
            decoy,
            endpoint: server.entry_ip.clone(),
        };
        let key = format!("{}:{server_id}:{port}", server.entry_ip);
        let node_id = insert_proton_node(&self.db, &key, &name, &material).await?;
        Ok(ProtonNodeAdded {
            node_id: node_id.to_string(),
            name,
            server: server.name.clone(),
            endpoint: server.entry_ip.clone(),
            port,
        })
    }

    /// The countries a panel offers, from the cached catalogue only.
    ///
    /// # Errors
    ///
    /// A catalogue file that does not parse.
    pub fn countries(&self) -> Result<Vec<String>, PublicError> {
        Ok(self
            .read_catalog()?
            .map_or_else(Vec::new, |catalog| catalog.countries()))
    }

    fn read_catalog(&self) -> Result<Option<ProtonCatalog>, PublicError> {
        read_catalog(&self.paths.proton_catalog_file())
    }

    fn store_catalog(&self, catalog: &ProtonCatalog) -> Result<(), PublicError> {
        store_catalog(&self.paths.proton_catalog_file(), catalog)
    }
}

/// The catalogue is public data; it is still written through a temporary file so a killed process
/// cannot leave half a JSON document that reads as "the API returned nothing".
fn store_catalog(path: &Path, catalog: &ProtonCatalog) -> Result<(), PublicError> {
    let parent = path.parent().ok_or_else(|| {
        PublicError::new(
            ErrorCode::InvalidArgument,
            "the Proton catalogue path has no directory",
        )
        .detail(path.display().to_string())
    })?;
    std::fs::create_dir_all(parent).map_err(|error| {
        PublicError::new(
            ErrorCode::IoError,
            "cannot create the Proton catalogue directory",
        )
        .detail(format!("{}: {error}", parent.display()))
    })?;
    let body = serde_json::to_vec_pretty(catalog).map_err(|error| {
        PublicError::new(ErrorCode::Internal, "cannot serialise the Proton catalogue")
            .detail(error.to_string())
    })?;
    let temporary = path.with_extension(format!("tmp.{}", std::process::id()));
    std::fs::write(&temporary, body)
        .and_then(|()| std::fs::rename(&temporary, path))
        .map_err(|error| {
            let _ = std::fs::remove_file(&temporary);
            PublicError::new(ErrorCode::IoError, "cannot write the Proton catalogue")
                .detail(format!("{}: {error}", path.display()))
        })
}

fn read_catalog(path: &Path) -> Result<Option<ProtonCatalog>, PublicError> {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => {
            return Err(
                PublicError::new(ErrorCode::IoError, "cannot read the Proton catalogue")
                    .detail(format!("{}: {error}", path.display())),
            );
        }
    };
    serde_json::from_str(&text).map(Some).map_err(|error| {
        PublicError::new(
            ErrorCode::ParseFailed,
            "the Proton catalogue file is not readable",
        )
        .detail(format!(
            "{}: {error}; refresh the catalogue to replace it",
            path.display()
        ))
    })
}

/// The loopback proxy the API request is sent through. Only a port crosses this boundary: the
/// interface and the API both name the applied node by its SOCKS port, never by a URL.
#[must_use]
pub fn via_url(port: Option<u16>) -> Option<String> {
    port.map(|port| format!("socks5h://127.0.0.1:{port}"))
}

/// Proton's measured decoy: the 1250-byte QUIC Initial as `I1`, `Jc/Jmin/Jmax = 3/1/3`.
///
/// # Errors
///
/// [`ErrorCode::Internal`] only if the compiled-in constant stopped parsing, which the domain test
/// pins. A node without the decoy would be a plain WireGuard handshake Proton's DPI sees.
fn proton_decoy() -> Result<WarpDecoy, PublicError> {
    let chain = format!("<b 0x{}>", neko_domain::PROTON_DEFAULT_I1_HEX);
    WarpDecoy::parse_chain(&chain)
        .map(|parts| {
            WarpDecoy::from_parts(
                parts,
                neko_domain::PROTON_DEFAULT_JC,
                neko_domain::PROTON_DEFAULT_JMIN,
                neko_domain::PROTON_DEFAULT_JMAX,
            )
        })
        .map_err(|error| {
            PublicError::new(
                ErrorCode::Internal,
                "the built-in Proton decoy no longer parses",
            )
            .detail(error.message)
        })
}

/// The provenance pair a Proton node carries. Exposed so a test can assert both halves without
/// reaching into the store.
#[must_use]
pub fn proton_source() -> (SourceKind, ImportFormat) {
    (SourceKind::Proton, ImportFormat::ProtonWg)
}

/// A server row formatted for a diagnostic, never for a secret.
#[must_use]
pub fn describe_server(server: &ProtonServerSummary) -> String {
    format!(
        "{} · {} · load {} · score {:.2}",
        server.name, server.country, server.load, server.score
    )
}

impl crate::AppService {
    fn proton_acquire(&self) -> ProtonAcquire {
        ProtonAcquire::new(self.inner.cfg.paths.clone(), self.inner.db.clone())
    }

    /// The Proton account and cached catalogue (`GET /v1/proton`).
    ///
    /// # Errors
    ///
    /// A file that does not parse; a missing file is the empty state.
    // The service's other methods are async, and the API and the embedded client both `.await` this
    // one; keeping the shape is cheaper than a second calling convention for a local file read.
    pub fn proton_status(&self) -> Result<ProtonStatus, PublicError> {
        self.proton_acquire().status()
    }

    /// Create or refresh the guest account and fetch the catalogue (`POST /v1/proton/acquire`).
    ///
    /// # Errors
    ///
    /// Whatever the API or the store reports.
    pub async fn proton_acquire_account(
        &self,
        via: Option<u16>,
        refresh_catalog: bool,
    ) -> Result<ProtonAcquired, PublicError> {
        self.proton_acquire().acquire(via, refresh_catalog).await
    }

    /// Write the selected catalogue row as an ordinary `Wg` node (`POST /v1/proton/node`).
    ///
    /// # Errors
    ///
    /// [`ErrorCode::NotFound`] before an account/catalogue exists, and whatever the insert reports.
    pub async fn proton_create_node(
        &self,
        server_id: &str,
        port: u16,
        via: Option<u16>,
    ) -> Result<ProtonNodeAdded, PublicError> {
        let added = self
            .proton_acquire()
            .create_node(server_id, port, via)
            .await?;
        self.reload_warp_group().await;
        Ok(added)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn the_catalogue_cache_round_trips_and_a_missing_file_is_an_empty_state() {
        let dir =
            std::env::temp_dir().join(format!("nekotui-proton-catalog-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("dir");
        let path = dir.join("catalog.json");
        assert!(read_catalog(&path).expect("missing").is_none());
        let catalog = ProtonCatalog {
            fetched_at_ms: 1_700_000_000_000,
            servers: vec![ProtonServerSummary {
                id: "logical:198.51.100.1".into(),
                name: "NL-FREE#285".into(),
                country: "NL".into(),
                city: Some("Amsterdam".into()),
                tier: 0,
                load: 27,
                score: 1.52,
                entry_ip: "198.51.100.1".into(),
                exit_ip: "198.51.100.2".into(),
                public_key: "AAAA".into(),
                status: 1,
            }],
        };
        store_catalog(&path, &catalog).expect("store");
        assert_eq!(read_catalog(&path).expect("read"), Some(catalog));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_proxy_is_a_port_and_never_a_stored_url() {
        assert_eq!(via_url(None), None);
        assert_eq!(
            via_url(Some(2081)).as_deref(),
            Some("socks5h://127.0.0.1:2081")
        );
    }

    #[test]
    fn the_built_in_decoy_is_protons_recipe() {
        let decoy = proton_decoy().expect("decoy");
        assert_eq!(decoy.jc, 3);
        assert_eq!(decoy.jmin, 1);
        assert_eq!(decoy.jmax, 3);
        assert!(decoy.chain_len() > 1_000);
    }

    #[test]
    fn a_proton_node_carries_both_halves_of_its_provenance() {
        assert_eq!(
            proton_source(),
            (SourceKind::Proton, ImportFormat::ProtonWg)
        );
    }
}
