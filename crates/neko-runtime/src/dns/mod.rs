//! The DNS subsystem's runtime half: the resolver container, its config, and the upstream sweep.
//!
//! # Where this sits, and the one thing it is not
//!
//! The subsystem is **bonus**: an encrypted, IP-literal resolver that closes the *transport* hole §1
//! of the decision document describes. It is not a way to defeat DPI — Zapret and TUN already unblock
//! what they unblock, independently of this — and nothing here may make another subsystem depend on
//! it. Concretely, that is why:
//!
//! * The resolver runs in its **own container** with its own lifecycle, not inside a zapret exit
//!   (§D4): an exit's lifecycle is bound to a strategy and to the AUX pool (ADR-0059), and a resolver
//!   is infrastructure.
//! * It owns **no** [`crate::ports`] slot and no SOCKS channel: the port it publishes is a fixed
//!   protocol port, not one from the pool, so it can never evict or be evicted by an exit.
//! * Nothing in `zapret` is reached for except [`crate::zapret::carrier`]'s generic container
//!   primitives, and those were **added** for this rather than changed. `ExitRun::run` is untouched.
//!
//! # The pieces, and why they are separate
//!
//! | Module | What it decides |
//! |---|---|
//! | [`spec`] | *how* the container is described, and the bytes of the seed config — a pure function with a golden test |
//! | [`endpoint`] | *where* this machine reaches the resolver — a question for the container runtime, not a constant (ADR-0071) |
//! | [`presets`] | *which* upstreams are candidates — data, plus the lint that keeps the table valid |
//! | [`secret`] | the UI password and the bcrypt hash the config requires |
//! | [`control`] | the resolver's own HTTP interface, as far as it is needed |
//! | [`engine`] | the lifecycle, the readiness wait, and the sweep — the only part that touches a runtime |
//!
//! The split is what makes most of this testable without a container: only [`engine`] needs one, and
//! the sweep's DoH half needs only a network.

pub mod control;
pub mod endpoint;
pub mod engine;
pub mod presets;
pub mod secret;
pub mod spec;

pub use control::{AghApi, AghStats, AghStatus};
pub use endpoint::{forget as forget_publish_address, parse_colima_status, publish_address};
pub use engine::{ContainerDnsEngine, DnsEngine, DnsHealth, SWEEP_TIMEOUT, sweep};
pub use presets::{CANDIDATES, candidate_upstreams, candidates};
pub use secret::{generate_password, hash_password, verify_password};
pub use spec::{
    CONF_FILE, CONF_MOUNT, CONTAINER_NAME, ConfigSchema, DnsFiltering, DnsRun, FILTER_CATALOG_PATH,
    FILTERING_ENV, FilterList, IMAGE_DIGEST, IMAGE_NAME, IMAGE_TAG, LABEL_MARK, LABEL_UI_PORT,
    MANIFEST_PATH, MARK_VALUE, UI_PORT, WORK_MOUNT, config_schema, ensure_not_an_open_resolver,
    filter_catalog, filtering_from_env, image_label, image_reference, list_filter, schema_version,
    seed_config,
};
