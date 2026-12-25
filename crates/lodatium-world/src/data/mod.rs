use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};
use tracing::warn;

pub mod player_data;

/// Copies an unreadable file aside, so the next save doesn't destroy it.
pub fn keep_corrupted_file(path: &Path) {
    let seconds = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs());
    let part = |part: Option<&std::ffi::OsStr>| {
        part.map(|part| part.to_string_lossy().into_owned())
            .unwrap_or_default()
    };
    let copy = path.with_file_name(format!(
        "{}_corrupted_{seconds}.{}",
        part(path.file_stem()),
        part(path.extension())
    ));
    if let Err(err) = std::fs::copy(path, copy) {
        warn!(
            "Failed to copy the unreadable file {}: {err}",
            path.display()
        );
    }
}
