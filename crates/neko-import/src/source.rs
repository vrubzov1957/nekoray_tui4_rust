use neko_domain::{ErrorCode, PublicError};

pub const MAX_NESTED_DEPTH: usize = 4;
pub const MAX_IMPORT_BYTES: usize = 64 * 1024 * 1024;
pub const MAX_ENTRIES: usize = 200_000;
pub const MAX_LINE_BYTES: usize = 64 * 1024;

#[derive(Debug, Clone, Copy)]
pub struct SourceLimits {
    pub max_bytes: usize,
    pub max_entries: usize,
    pub max_line_bytes: usize,
    pub max_depth: usize,
}

impl Default for SourceLimits {
    fn default() -> Self {
        Self {
            max_bytes: MAX_IMPORT_BYTES,
            max_entries: MAX_ENTRIES,
            max_line_bytes: MAX_LINE_BYTES,
            max_depth: MAX_NESTED_DEPTH,
        }
    }
}

pub fn validate_source(input: &str, limits: SourceLimits) -> Result<(), PublicError> {
    if input.len() > limits.max_bytes {
        return Err(PublicError::new(
            ErrorCode::InvalidArgument,
            "import source exceeds 64 MiB limit",
        ));
    }
    if input.lines().any(|line| line.len() > limits.max_line_bytes) {
        return Err(PublicError::new(
            ErrorCode::InvalidArgument,
            "import source contains an overlong line",
        ));
    }
    Ok(())
}
