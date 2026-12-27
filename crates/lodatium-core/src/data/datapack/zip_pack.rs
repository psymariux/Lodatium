//! Zip data packs and embedded feature packs: the loaders work on folders, so each is extracted
//! into a hidden cache.

use std::fs;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};
use std::time::UNIX_EPOCH;

use tracing::warn;
use zip::ZipArchive;

/// Inside `datapacks/`; dot folders are never packs.
pub const CACHE_DIR: &str = ".extracted";
const STAGING_DIR: &str = ".staging";
/// Inside the cache, for the packs embedded in the server.
const BUNDLED_DIR: &str = ".bundled";
/// Size and modification time of the zip a cached folder comes from.
const SOURCE_MARKER: &str = ".zip-source";
const MAX_ZIP_PACK_ENTRIES: usize = 65_536;
const MAX_ZIP_PACK_BYTES: u64 = 256 * 1024 * 1024;

#[expect(
    clippy::case_sensitive_file_extension_comparisons,
    reason = "vanilla `PackDetector` matches `.zip` case-sensitively"
)]
pub fn is_zip_name(name: &str) -> bool {
    name.ends_with(".zip")
}

// Commands list packs while a reload runs, and both write the cache.
static CACHE_LOCK: Mutex<()> = Mutex::new(());

/// The folder each `(name, path)` zip is read from, leaving out the refused ones. Also drops the
/// cached folders of removed zips.
pub fn extract_zip_packs(
    datapacks_dir: &Path,
    zips: Vec<(String, PathBuf)>,
) -> Vec<(String, PathBuf)> {
    let _guard = CACHE_LOCK.lock().unwrap_or_else(PoisonError::into_inner);

    let cache = datapacks_dir.join(CACHE_DIR);
    if is_not_a_folder(&cache) {
        if !zips.is_empty() {
            warn!(
                "Can't load zip data packs, '{}' is not a folder",
                cache.display()
            );
        }
        return Vec::new();
    }
    if let Ok(entries) = fs::read_dir(&cache) {
        for entry in entries.flatten() {
            let path = entry.path();
            let file_name = entry.file_name();
            let cached_name = file_name.to_string_lossy();
            // Only ever delete folders we extracted.
            if path.join(SOURCE_MARKER).is_file()
                && !zips.iter().any(|(name, _)| cached_name == name.as_str())
                && let Err(error) = remove_dir(&path)
            {
                warn!("Failed to remove '{}': {error}", path.display());
            }
        }
    }

    zips.into_iter()
        .filter_map(|(name, zip_path)| {
            let folder = cache.join(&name);
            if let Err(error) = refresh(&zip_path, &cache, &folder) {
                warn!("Skipping data pack file/{name}: {error}");
                return None;
            }
            folder
                .join("pack.mcmeta")
                .is_file()
                .then_some((name, folder))
        })
        .collect()
}

/// The folder an embedded feature pack is read from.
pub fn extract_feature_pack(datapacks_dir: &Path, id: &str) -> io::Result<PathBuf> {
    let _guard = CACHE_LOCK.lock().unwrap_or_else(PoisonError::into_inner);

    let cache = datapacks_dir.join(CACHE_DIR);
    let bundled = cache.join(BUNDLED_DIR);
    if is_not_a_folder(&cache) || is_not_a_folder(&bundled) {
        return Err(refused("the cache is not a folder"));
    }
    fs::create_dir_all(&bundled)?;
    let folder = bundled.join(id);
    let source = format!("v1 {}", lodatium_data::packet::CURRENT_MC_VERSION);
    replace_folder(&source, &cache, &folder, |staging| {
        for (path, content) in super::bundled::feature_pack_files(id) {
            let target = staging.join(path);
            if let Some(parent) = target.parent() {
                fs::create_dir_all(parent)?;
            }
            fs::write(target, content)?;
        }
        Ok(())
    })?;
    Ok(folder)
}

/// A link in a downloaded world must not make us write or delete somewhere else.
fn is_not_a_folder(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|metadata| !metadata.is_dir())
}

/// Extracts `zip_path` into `folder`, unless that already holds this version of the zip.
fn refresh(zip_path: &Path, cache: &Path, folder: &Path) -> io::Result<()> {
    let metadata = fs::metadata(zip_path)?;
    let modified = metadata
        .modified()?
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    let source = format!("v2 {} {}", metadata.len(), modified.as_nanos());
    replace_folder(&source, cache, folder, |staging| {
        extract(fs::File::open(zip_path)?, staging)
    })
}

/// Fills `folder` with `extract`, unless it was already filled from this `source`.
fn replace_folder(
    source: &str,
    cache: &Path,
    folder: &Path,
    extract: impl FnOnce(&Path) -> io::Result<()>,
) -> io::Result<()> {
    if fs::read_to_string(folder.join(SOURCE_MARKER)).is_ok_and(|saved| saved == source) {
        return Ok(());
    }

    let staging = cache.join(STAGING_DIR);
    remove_dir(&staging)?;
    fs::create_dir_all(&staging)?;
    let extracted = extract(&staging);
    if let Err(error) = &extracted {
        remove_dir(&staging)?;
        if matches!(
            error.kind(),
            io::ErrorKind::StorageFull | io::ErrorKind::PermissionDenied
        ) {
            return extracted;
        }
        // Keeping only the marker reports a refused zip once, until it changes.
        fs::create_dir(&staging)?;
    }
    fs::write(staging.join(SOURCE_MARKER), source)?;
    remove_dir(folder)?;
    fs::rename(&staging, folder)?;
    extracted
}

/// Writes `pack.mcmeta`, `data/`, and any declared overlay `data/` directories of an untrusted zip into `folder`.
fn extract(zip: fs::File, folder: &Path) -> io::Result<()> {
    let mut archive = ZipArchive::new(zip)?;
    if archive.len() > MAX_ZIP_PACK_ENTRIES {
        return Err(refused("too many files"));
    }

    // Read `pack.mcmeta` first (bounded) so we know which overlay directories to extract.
    let mut overlay_dirs: Vec<String> = Vec::new();
    if let Ok(mcmeta_entry) = archive.by_name("pack.mcmeta")
        && !mcmeta_entry.is_dir()
        && !mcmeta_entry.is_symlink()
    {
        let mut raw = String::new();
        let max_meta = super::pack_meta::MAX_PACK_MCMETA_BYTES;
        if mcmeta_entry
            .take(max_meta + 1)
            .read_to_string(&mut raw)
            .is_ok()
            && (raw.len() as u64) <= max_meta
        {
            overlay_dirs = super::pack_meta::extract_overlay_dirs_from_mcmeta(&raw);
        }
    }

    let mut remaining = MAX_ZIP_PACK_BYTES;
    for index in 0..archive.len() {
        let mut entry = archive.by_index(index)?;
        let climbs = {
            let name = entry.name()?;
            name.starts_with(['/', '\\']) || name.split(['/', '\\']).any(|part| part == "..")
        };
        let Some(path) = entry
            .enclosed_name()
            .filter(|_| !climbs && !entry.is_symlink())
        else {
            return Err(refused("unsafe path or symbolic link"));
        };
        let is_overlay_data = overlay_dirs.iter().any(|overlay| {
            path.strip_prefix(overlay)
                .is_ok_and(|rest| rest.starts_with("data"))
        });
        if entry.is_dir()
            || !(path.starts_with("data") || path.as_os_str() == "pack.mcmeta" || is_overlay_data)
        {
            continue;
        }
        let target = folder.join(path);
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent)?;
        }
        let mut output = fs::File::create(target)?;
        // One byte past the limit, so the size in the header is never trusted.
        let written = io::copy(&mut entry.by_ref().take(remaining + 1), &mut output)?;
        remaining = remaining
            .checked_sub(written)
            .ok_or_else(|| refused("too large"))?;
    }
    if !folder.join("pack.mcmeta").is_file() {
        return Err(refused("no pack.mcmeta at its root"));
    }
    Ok(())
}

fn refused(reason: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, reason)
}

fn remove_dir(path: &Path) -> io::Result<()> {
    match fs::remove_dir_all(path) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}
