use neko_domain::DesiredRuntime;

#[derive(Debug, Clone)]
pub struct RuntimePersistedState {
    pub generation: u64,
    pub desired: Option<DesiredRuntime>,
    pub last_apply_error: Option<String>,
}
