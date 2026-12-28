use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{self, BufReader};
use std::path::Path;

use lodatium_nbt::NbtCompound;
use lodatium_nbt::nbt_compress::{read_gzip_compound_tag, write_gzip_compound_tag};
use lodatium_nbt::tag::NbtTag;
use lodatium_util::identifier::Identifier;
use lodatium_util::random::RandomImpl;
use lodatium_util::random::xoroshiro128::Xoroshiro;
use lodatium_world::world_info::{
    MAXIMUM_SUPPORTED_WORLD_DATA_VERSION, data_files::minecraft_data_dir,
};

const RANDOM_SEQUENCES_FILE: &str = "random_sequences.dat";

/// A single random sequence wrapper.
pub struct RandomSequence {
    pub(super) rng: Xoroshiro,
}

impl RandomSequence {
    #[must_use]
    pub const fn new(seed: u64) -> Self {
        Self {
            rng: Xoroshiro::from_seed(seed),
        }
    }

    #[must_use]
    pub const fn from_seed_128(lo: u64, hi: u64) -> Self {
        Self {
            rng: Xoroshiro::from_seed_128(lo, hi),
        }
    }

    #[must_use]
    pub const fn from_state(lo: u64, hi: u64) -> Self {
        Self {
            rng: Xoroshiro::from_state(lo, hi),
        }
    }

    #[must_use]
    pub const fn state(&self) -> (u64, u64) {
        self.rng.seed_state()
    }

    pub fn random_between_inclusive(&mut self, min: i32, max: i32) -> i32 {
        if min >= max {
            return min;
        }
        self.rng.next_inbetween_i32(min, max)
    }
}

/// Persistent/runtime manager for server random sequences.
pub struct RandomSequences {
    salt: i32,
    include_world_seed: bool,
    include_sequence_id: bool,
    sequences: HashMap<String, RandomSequence>,
    dirty: bool,
}

impl Default for RandomSequences {
    fn default() -> Self {
        Self::new()
    }
}

impl RandomSequences {
    #[must_use]
    pub fn new() -> Self {
        Self {
            salt: 0,
            include_world_seed: true,
            include_sequence_id: true,
            sequences: HashMap::new(),
            dirty: false,
        }
    }

    /// Computes a deterministic 128-bit unmixed seed from world seed, salt, and MD5 of sequence ID.
    fn calculate_seed_128(
        sequence: &Identifier,
        world_seed: i64,
        salt: i32,
        include_world_seed: bool,
        include_sequence_id: bool,
    ) -> (u64, u64) {
        let base_seed = if include_world_seed { world_seed } else { 0 };
        let (mut lo, mut hi) = Xoroshiro::upgrade_seed_to_128_unmixed(base_seed as u64);
        if salt != 0 {
            let (salt_lo, salt_hi) = Xoroshiro::upgrade_seed_to_128_unmixed(i64::from(salt) as u64);
            lo ^= salt_lo;
            hi ^= salt_hi;
        }
        if include_sequence_id {
            let digest = md5::compute(sequence.to_string().as_bytes());
            let key_lo = u64::from_be_bytes(digest[0..8].try_into().unwrap_or([0; 8]));
            let key_hi = u64::from_be_bytes(digest[8..16].try_into().unwrap_or([0; 8]));
            lo ^= key_lo;
            hi ^= key_hi;
        }
        (lo, hi)
    }

    pub fn get_or_create(&mut self, sequence: &Identifier, world_seed: i64) -> &mut RandomSequence {
        let key = sequence.to_string();
        let salt = self.salt;
        let include_world_seed = self.include_world_seed;
        let include_sequence_id = self.include_sequence_id;
        self.dirty = true;
        self.sequences.entry(key).or_insert_with(|| {
            let (lo, hi) = Self::calculate_seed_128(
                sequence,
                world_seed,
                salt,
                include_world_seed,
                include_sequence_id,
            );
            RandomSequence::from_seed_128(lo, hi)
        })
    }

    pub fn reset(&mut self, sequence: &Identifier, world_seed: i64) {
        let key = sequence.to_string();
        let (lo, hi) = Self::calculate_seed_128(
            sequence,
            world_seed,
            self.salt,
            self.include_world_seed,
            self.include_sequence_id,
        );
        self.sequences
            .insert(key, RandomSequence::from_seed_128(lo, hi));
        self.dirty = true;
    }

    pub fn reset_with_options(
        &mut self,
        sequence: &Identifier,
        world_seed: i64,
        salt: i32,
        include_world_seed: bool,
        include_sequence_id: bool,
    ) {
        let key = sequence.to_string();
        let (lo, hi) = Self::calculate_seed_128(
            sequence,
            world_seed,
            salt,
            include_world_seed,
            include_sequence_id,
        );
        self.sequences
            .insert(key, RandomSequence::from_seed_128(lo, hi));
        self.dirty = true;
    }

    pub fn clear(&mut self) -> usize {
        let count = self.sequences.len();
        self.sequences.clear();
        if count > 0 {
            self.dirty = true;
        }
        count
    }

    pub const fn set_seed_defaults(
        &mut self,
        salt: i32,
        include_world_seed: bool,
        include_sequence_id: bool,
    ) {
        self.salt = salt;
        self.include_world_seed = include_world_seed;
        self.include_sequence_id = include_sequence_id;
        self.dirty = true;
    }

    #[must_use]
    pub fn get_sequence_keys(&self) -> Vec<String> {
        self.sequences.keys().cloned().collect()
    }

    #[must_use]
    pub fn write_nbt(&self) -> NbtCompound {
        let mut data = NbtCompound::new();
        data.put_int("salt", self.salt);
        data.put_bool("include_world_seed", self.include_world_seed);
        data.put_bool("include_sequence_id", self.include_sequence_id);

        let mut sequences_nbt = NbtCompound::new();
        let mut keys: Vec<&String> = self.sequences.keys().collect();
        keys.sort_unstable();
        for key in keys {
            if let Some(seq) = self.sequences.get(key) {
                let (lo, hi) = seq.state();
                let mut seed = NbtCompound::new();
                seed.put_long("seed_lo", lo as i64);
                seed.put_long("seed_hi", hi as i64);
                let mut source = NbtCompound::new();
                source.put_compound("seed", seed);
                let mut entry = NbtCompound::new();
                entry.put_compound("source", source);
                sequences_nbt.put_compound(key.as_str(), entry);
            }
        }
        data.put_compound("sequences", sequences_nbt);
        data
    }

    #[must_use]
    pub fn from_nbt(data: &NbtCompound) -> Self {
        let salt = data.get_int("salt").unwrap_or(0);
        let include_world_seed = data.get_bool("include_world_seed").unwrap_or(true);
        let include_sequence_id = data.get_bool("include_sequence_id").unwrap_or(true);
        let mut sequences = HashMap::new();
        if let Some(sequences_nbt) = data.get_compound("sequences") {
            for (key, tag) in &sequences_nbt.child_tags {
                if let NbtTag::Compound(entry) = tag
                    && let Some(source) = entry.get_compound("source")
                    && let Some(seed) = source.get_compound("seed")
                    && let (Some(lo), Some(hi)) =
                        (seed.get_long("seed_lo"), seed.get_long("seed_hi"))
                {
                    sequences.insert(
                        key.to_string(),
                        RandomSequence::from_state(lo as u64, hi as u64),
                    );
                }
            }
        }
        Self {
            salt,
            include_world_seed,
            include_sequence_id,
            sequences,
            dirty: false,
        }
    }

    pub fn load_from_disk(folder: &Path) -> io::Result<Self> {
        let path = minecraft_data_dir(folder).join(RANDOM_SEQUENCES_FILE);
        let file = match File::open(&path) {
            Ok(file) => file,
            Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(Self::new()),
            Err(err) => return Err(err),
        };
        let reader = BufReader::new(file);
        let root = read_gzip_compound_tag(reader).map_err(io::Error::other)?;
        let data = root.get_compound("data").unwrap_or(&root);
        Ok(Self::from_nbt(data))
    }

    pub fn save_to_disk(&mut self, folder: &Path) -> io::Result<()> {
        let directory = minecraft_data_dir(folder);
        let path = directory.join(RANDOM_SEQUENCES_FILE);
        if !self.dirty && self.sequences.is_empty() && !path.exists() {
            return Ok(());
        }
        let mut root = NbtCompound::new();
        root.put_int("DataVersion", MAXIMUM_SUPPORTED_WORLD_DATA_VERSION);
        root.put_compound("data", self.write_nbt());

        fs::create_dir_all(&directory)?;
        let temporary = path.with_extension("dat.tmp");
        let mut file = File::create(&temporary)?;
        write_gzip_compound_tag(root, &mut file).map_err(io::Error::other)?;
        file.sync_all()?;
        drop(file);
        fs::rename(temporary, path)?;
        self.dirty = false;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::entity::ai::test_support;

    #[test]
    fn md5_seeding_is_deterministic_and_sensitive_to_options() {
        let id_a = Identifier::parse("minecraft:blocks/stone").unwrap();
        let id_b = Identifier::parse("minecraft:blocks/dirt").unwrap();
        let world_seed = 123_456_789i64;

        let mut seq_a1 = RandomSequences::new();
        let mut seq_a2 = RandomSequences::new();
        let v1 = seq_a1
            .get_or_create(&id_a, world_seed)
            .random_between_inclusive(0, 1000);
        let v2 = seq_a2
            .get_or_create(&id_a, world_seed)
            .random_between_inclusive(0, 1000);
        assert_eq!(v1, v2);

        let seed_a = RandomSequences::calculate_seed_128(&id_a, world_seed, 0, true, true);
        let seed_b = RandomSequences::calculate_seed_128(&id_b, world_seed, 0, true, true);
        let seed_salt = RandomSequences::calculate_seed_128(&id_a, world_seed, 7, true, true);
        let seed_no_world = RandomSequences::calculate_seed_128(&id_a, world_seed, 0, false, true);
        let seed_no_id = RandomSequences::calculate_seed_128(&id_a, world_seed, 0, true, false);
        assert_ne!(seed_a, seed_b);
        assert_ne!(seed_a, seed_salt);
        assert_ne!(seed_a, seed_no_world);
        assert_ne!(seed_a, seed_no_id);

        // With sequence ID disabled, both keys start from the same seed.
        let seed_b_no_id = RandomSequences::calculate_seed_128(&id_b, world_seed, 0, true, false);
        assert_eq!(seed_no_id, seed_b_no_id);
    }

    #[test]
    fn disk_and_nbt_round_trip_preserves_sequence_state() -> io::Result<()> {
        let folder = tempfile::tempdir()?;
        let id = Identifier::parse("minecraft:chests/simple_dungeon").unwrap();
        let world_seed = 42i64;

        let mut original = RandomSequences::new();
        original.set_seed_defaults(9, true, false);
        let _ = original
            .get_or_create(&id, world_seed)
            .random_between_inclusive(0, 100);
        let expected_next = original
            .get_or_create(&id, world_seed)
            .random_between_inclusive(0, 100);

        // Roll back to pre-expected state by cloning via NBT.
        let mut before_expected = RandomSequences::new();
        before_expected.set_seed_defaults(9, true, false);
        let _ = before_expected
            .get_or_create(&id, world_seed)
            .random_between_inclusive(0, 100);
        before_expected.save_to_disk(folder.path())?;

        let mut loaded = RandomSequences::load_from_disk(folder.path())?;
        assert_eq!(loaded.salt, 9);
        assert!(loaded.include_world_seed);
        assert!(!loaded.include_sequence_id);
        let actual_next = loaded
            .get_or_create(&id, world_seed)
            .random_between_inclusive(0, 100);
        assert_eq!(actual_next, expected_next);
        Ok(())
    }

    #[tokio::test]
    async fn block_loot_uses_random_sequences_and_resets_deterministically()
    -> Result<(), Box<dyn std::error::Error>> {
        let folder = tempfile::tempdir()?;
        let server = test_support::server(&folder).await?;
        let world =
            server.get_world_from_dimension(&lodatium_data::dimension::Dimension::OVERWORLD);
        let block = &lodatium_data::Block::GRAVEL;
        let loot_key = block.loot_table.expect("gravel has loot table");
        let seq_id = Identifier::parse(loot_key)?;
        let world_seed = server.level_info.load().world_gen_settings.seed;

        let params = crate::world::loot::LootContextParameters::default();
        let first_run: Vec<Vec<(u16, u8)>> = (0..8)
            .map(|_| {
                crate::block::roll_loot(&world, block, &params)
                    .into_iter()
                    .map(|s| (s.item.id, s.item_count))
                    .collect()
            })
            .collect();

        server
            .random_sequences
            .lock()
            .unwrap()
            .reset(&seq_id, world_seed);

        let second_run: Vec<Vec<(u16, u8)>> = (0..8)
            .map(|_| {
                crate::block::roll_loot(&world, block, &params)
                    .into_iter()
                    .map(|s| (s.item.id, s.item_count))
                    .collect()
            })
            .collect();

        assert_eq!(first_run, second_run);
        Ok(())
    }
}
