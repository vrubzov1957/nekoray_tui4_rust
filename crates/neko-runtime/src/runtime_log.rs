use neko_domain::RuntimeSlot;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RuntimeLogStream {
    Stdout,
    Stderr,
}

impl RuntimeLogStream {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Stdout => "stdout",
            Self::Stderr => "stderr",
        }
    }
}

#[derive(Debug, Clone)]
pub struct RuntimeLogLine {
    pub slot: RuntimeSlot,
    pub stream: RuntimeLogStream,
    pub message: String,
}
