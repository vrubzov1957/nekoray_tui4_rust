use serde::Serialize;

pub const API_MAJOR: u16 = 1;
pub const API_MINOR: u16 = 0;
pub const DB_SCHEMA_VERSION: u32 = 1;

#[derive(Debug, Clone, Serialize)]
pub struct BuildMetadata {
    pub app_version: &'static str,
    pub git_commit: &'static str,
    pub build_date_utc: &'static str,
    pub distribution: &'static str,
    pub api_major: u16,
    pub api_minor: u16,
    pub db_schema_version: u32,
}

#[must_use]
pub const fn current() -> BuildMetadata {
    let git_commit = match option_env!("NEKOTUI_GIT_COMMIT") {
        Some(value) => value,
        None => "unknown",
    };
    let build_date_utc = match option_env!("NEKOTUI_BUILD_DATE_UTC") {
        Some(value) => value,
        None => "unknown",
    };
    let distribution = match option_env!("NEKOTUI_DISTRIBUTION") {
        Some(value) => value,
        None => "dev",
    };
    BuildMetadata {
        app_version: env!("CARGO_PKG_VERSION"),
        git_commit,
        build_date_utc,
        distribution,
        api_major: API_MAJOR,
        api_minor: API_MINOR,
        db_schema_version: DB_SCHEMA_VERSION,
    }
}
