use neko_domain::PublicError;
use neko_platform::AppPaths;
pub fn cleanup_stale_runtime_files(paths: &AppPaths) -> Result<usize, PublicError> {
    let mut removed = 0;
    if !paths.runtime_dir.exists() {
        return Ok(0);
    }
    for entry in std::fs::read_dir(&paths.runtime_dir).map_err(|e| {
        neko_domain::PublicError::new(
            neko_domain::ErrorCode::IoError,
            "runtime recovery read failed",
        )
        .detail(e.to_string())
    })? {
        let p = entry
            .map_err(|e| {
                neko_domain::PublicError::new(
                    neko_domain::ErrorCode::IoError,
                    "runtime recovery entry failed",
                )
                .detail(e.to_string())
            })?
            .path();
        if p.extension().is_some_and(|e| e == "tmp") {
            let _ = std::fs::remove_file(&p);
            removed += 1;
        }
    }
    Ok(removed)
}
