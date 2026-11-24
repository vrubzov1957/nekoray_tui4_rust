/// The JSON shape of [`neko_domain::Profile::ports`] in the `profiles.ports` column.
///
/// A JSON array rather than a comma-separated string because the value is a list of numbers that
/// already exists as a serde type on the domain side, and because an empty column from a database
/// written before migration `0033` has exactly one meaning: `[]`, the off state.
pub(crate) fn ports_to_db(ports: &[u16]) -> String {
    let mut ports = ports.to_vec();
    ports.sort_unstable();
    ports.dedup();
    serde_json::to_string(&ports).unwrap_or_else(|_| "[]".to_owned())
}

/// Read `profiles.ports`, treating anything unreadable as the off state.
///
/// The column is written by this code only and a broken value is a database error, but the fallback
/// is deliberate: the off state is safe (it routes nothing), whereas failing the whole profile list
/// would make the window unreadable on a database that still works.
pub(crate) fn ports_from_db(text: &str) -> Vec<u16> {
    let mut ports: Vec<u16> = serde_json::from_str(text).unwrap_or_default();
    ports.sort_unstable();
    ports.dedup();
    ports
}
