#![forbid(unsafe_code)]

pub mod auth;
pub mod client;
pub mod server;
pub mod wire;

pub use client::{Client, EventStream, RemoteClient};
pub use server::{ApiServer, ApiServerConfig};
