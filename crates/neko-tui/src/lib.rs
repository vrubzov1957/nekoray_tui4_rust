#![forbid(unsafe_code)]

pub mod action;
pub mod app;
pub mod input;
pub mod layout;
pub mod modal;
pub mod reducer;
pub mod render;
pub mod state;
pub mod table;
pub mod theme;

pub use app::run;
