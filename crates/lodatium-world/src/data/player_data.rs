use lodatium_nbt::{compound::NbtCompound, nbt_compress::write_gzip_compound_tag_to_bytes};
use std::collections::HashMap;
use std::fs::{self, File, create_dir_all};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{
    Mutex, PoisonError,
    atomic::{AtomicU64, Ordering},
};
use tracing::{debug, error, warn};
use uuid::Uuid;

/// Manages the storage and retrieval of player data from disk and memory cache.
///
/// This struct provides functions to load and save player data to/from NBT files,
/// with a memory cache to handle player disconnections temporarily.
pub struct PlayerDataStorage {
    /// Path to the directory where player data is stored
    data_path: PathBuf,
    /// Whether player data saving is enabled
    save_enabled: bool,
    next_snapshot: AtomicU64,
    /// The newest snapshot written per player. Also serialises writes.
    written: Mutex<HashMap<Uuid, u64>>,
}

#[derive(Debug, thiserror::Error)]
pub enum PlayerDataError {
    #[error("IO error: {0}")]
    Io(#[from] io::Error),
    #[error("NBT error: {0}")]
    Nbt(String),
}

impl PlayerDataStorage {
    /// Creates a new `PlayerDataStorage` with the specified data path and cache expiration time.
    pub fn new(data_path: impl Into<PathBuf>, enabled: bool) -> Self {
        let path = data_path.into();
        if !path.exists()
            && let Err(e) = create_dir_all(&path)
        {
            error!(
                "Failed to create player data directory at {}: {e}",
                path.display()
            );
        }

        Self {
            data_path: path,
            save_enabled: enabled,
            next_snapshot: AtomicU64::new(0),
            written: Mutex::new(HashMap::new()),
        }
    }

    #[must_use]
    pub const fn get_data_path(&self) -> &PathBuf {
        &self.data_path
    }

    #[must_use]
    pub const fn is_save_enabled(&self) -> bool {
        self.save_enabled
    }

    pub const fn set_save_enabled(&mut self, enabled: bool) {
        self.save_enabled = enabled;
    }

    /// Returns the path for a player's data file based on their UUID.
    #[must_use]
    pub fn get_player_data_path(&self, uuid: &Uuid) -> PathBuf {
        self.get_data_path().join(format!("{uuid}.dat"))
    }

    /// Loads player data from NBT file or cache.
    ///
    /// This function first checks if player data exists in the cache.
    /// If not, it attempts to load the data from a .dat file on disk.
    ///
    /// # Arguments
    ///
    /// * `uuid` - The UUID of the player to load data for.
    ///
    /// # Returns
    ///
    /// A Result containing either the player's NBT data or an error.
    pub fn load_player_data(&self, uuid: &Uuid) -> Result<(bool, NbtCompound), PlayerDataError> {
        // If player data saving is disabled, return empty data
        if !self.is_save_enabled() {
            return Ok((false, NbtCompound::new()));
        }

        // A save briefly has no `.dat` file between its two renames.
        let _saving = self.written.lock().unwrap_or_else(PoisonError::into_inner);
        // Vanilla `PlayerDataStorage.load`: the backup covers a missing or unreadable file.
        let path = self.get_player_data_path(uuid);
        let old_path = path.with_extension("dat_old");
        let error = match read_player_file(&path) {
            Ok(Some(nbt)) => {
                debug!("Loaded player data for {uuid} from disk");
                return Ok((true, nbt));
            }
            Ok(None) => None,
            Err(err) => {
                error!("Failed to read player data for {uuid}: {err}");
                self.keep_corrupted(uuid, &path);
                Some(err)
            }
        };
        match read_player_file(&old_path) {
            Ok(Some(nbt)) => {
                warn!("Loaded the previous player data for {uuid}");
                Ok((true, nbt))
            }
            Ok(None) => error.map_or_else(|| Ok((false, NbtCompound::new())), Err),
            Err(err) => Err(error.unwrap_or(err)),
        }
    }

    /// Copies an unreadable file aside, so the next save doesn't destroy it.
    fn keep_corrupted(&self, uuid: &Uuid, path: &Path) {
        let seconds = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |elapsed| elapsed.as_secs());
        let copy = self
            .data_path
            .join(format!("{uuid}_corrupted_{seconds}.dat"));
        if let Err(err) = fs::copy(path, copy) {
            warn!("Failed to copy the player data file for {uuid}: {err}");
        }
    }

    /// Orders a snapshot against other saves. Take it when the data is read from the player.
    pub fn begin_snapshot(&self) -> u64 {
        self.next_snapshot.fetch_add(1, Ordering::Relaxed)
    }

    /// Saves player data to NBT file and updates cache.
    ///
    /// This function saves the player's data to a .dat file on disk and also
    /// updates the in-memory cache with the latest data.
    ///
    /// # Arguments
    ///
    /// * `uuid` - The UUID of the player to save data for.
    /// * `data` - The NBT compound data to save.
    ///
    /// # Returns
    ///
    /// A Result indicating success or the error that occurred.
    pub fn save_player_data(&self, uuid: &Uuid, data: NbtCompound) -> Result<(), PlayerDataError> {
        self.save_player_snapshot(uuid, data, self.begin_snapshot())
    }

    /// Saves data taken at `snapshot`, unless newer data was already written.
    pub fn save_player_snapshot(
        &self,
        uuid: &Uuid,
        data: NbtCompound,
        snapshot: u64,
    ) -> Result<(), PlayerDataError> {
        // Skip saving if disabled in config
        if !self.is_save_enabled() {
            return Ok(());
        }

        let path = self.get_player_data_path(uuid);

        // Ensure parent directory exists
        if let Some(parent) = path.parent()
            && let Err(e) = create_dir_all(parent)
        {
            error!("Failed to create player data directory for {uuid}: {e}");
            return Err(PlayerDataError::Io(e));
        }

        let bytes = write_gzip_compound_tag_to_bytes(data).map_err(|e| {
            error!("Failed to serialize player data for {uuid}: {e}");
            PlayerDataError::Nbt(e.to_string())
        })?;

        let mut written = self.written.lock().unwrap_or_else(PoisonError::into_inner);
        if written.get(uuid).is_some_and(|&newest| newest > snapshot) {
            return Ok(());
        }
        replace_player_file(&path, &bytes).inspect_err(|e| {
            error!("Failed to write player data for {uuid}: {e}");
        })?;
        written.insert(*uuid, snapshot);
        drop(written);
        debug!("Saved player data for {uuid} to disk");
        Ok(())
    }
}

fn read_player_file(path: &Path) -> Result<Option<NbtCompound>, PlayerDataError> {
    let file = match File::open(path) {
        Ok(file) => file,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(err) => return Err(err.into()),
    };
    lodatium_nbt::nbt_compress::read_gzip_compound_tag(file)
        .map(Some)
        .map_err(|err| PlayerDataError::Nbt(err.to_string()))
}

/// Vanilla `Util.safeReplaceFile`: the previous file stays as `.dat_old`.
fn replace_player_file(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let temporary = path.with_extension("dat_tmp");
    fs::write(&temporary, bytes)?;
    match fs::rename(path, path.with_extension("dat_old")) {
        Err(err) if err.kind() != io::ErrorKind::NotFound => return Err(err),
        _ => {}
    }
    fs::rename(temporary, path)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn data(value: i32) -> NbtCompound {
        let mut nbt = NbtCompound::new();
        nbt.put_int("value", value);
        nbt
    }

    #[test]
    fn unreadable_data_falls_back_to_the_previous_save() {
        let folder = tempfile::tempdir().unwrap();
        let storage = PlayerDataStorage::new(folder.path(), true);
        let uuid = Uuid::from_u128(1);
        storage.save_player_data(&uuid, data(1)).unwrap();
        storage.save_player_data(&uuid, data(2)).unwrap();
        fs::write(storage.get_player_data_path(&uuid), b"truncated").unwrap();

        let (found, loaded) = storage.load_player_data(&uuid).unwrap();
        assert!(found);
        assert_eq!(loaded.get_int("value"), Some(1));
        let kept = fs::read_dir(folder.path())
            .unwrap()
            .filter_map(Result::ok)
            .find(|entry| entry.file_name().to_string_lossy().contains("_corrupted_"))
            .expect("the unreadable file is kept");
        assert_eq!(fs::read(kept.path()).unwrap(), b"truncated");
    }

    #[test]
    fn older_snapshot_does_not_replace_newer_data() {
        let folder = tempfile::tempdir().unwrap();
        let storage = PlayerDataStorage::new(folder.path(), true);
        let uuid = Uuid::from_u128(1);
        let autosave = storage.begin_snapshot();
        storage.save_player_data(&uuid, data(2)).unwrap();
        storage
            .save_player_snapshot(&uuid, data(1), autosave)
            .unwrap();
        let (_, loaded) = storage.load_player_data(&uuid).unwrap();
        assert_eq!(loaded.get_int("value"), Some(2));
    }
}
