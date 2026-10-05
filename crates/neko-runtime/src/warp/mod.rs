//! The WARP subsystem's runtime half (handbook §4, W1).
//!
//! # What is here in W-1, and what is not
//!
//! This slice is the part of WARP that does not run anything: the account file and the registration
//! client. The sidecar — the resolver that finds `usque`, the compile-time variant table, the rendered
//! `config.json`, the process and the probe that decides whether traffic is really going through the
//! tunnel — is W-2, and the `w`/Primary algorithm is W-3 (`ADR-0079`). The split is not arbitrary: the
//! two halves here are the halves that can be **tested without a network and without a third party's
//! account**, and the halves that cannot are the ones that will be measured against a real tunnel in
//! W-2.
//!
//! # The two rules this module exists to hold
//!
//! **Secrets live in one file.** [`account::WarpAccount`] is written to exactly one path, at mode
//! `0600`, and is not in `SQLite`, a backup, an export, an event or an API response (rule §22.11). Its
//! `Debug` and `Display` are written by hand and print `<redacted>` for both secrets (rule §22.12).
//!
//! **Everything that could carry a secret passes through [`redact::redact`].** One function, four
//! fixtures, one boundary — handbook §15.2 asks for a rule that is *testable*, and a rule that lives in
//! review comments is not.

pub mod account;
pub mod redact;
pub mod register;

pub use account::{AccountStore, WarpAccount};
pub use redact::redact;
pub use register::{RegisterOptions, register};
