# Roadmap

What to do next, in priority order. The goal that comes first is a server that does not lose or corrupt worlds.

Sizes are rough guesses: **S** under a day, **M** a few days, **L** a week or more.

Items marked **reported** have not been reproduced or confirmed in this code base. Reproduce them before changing anything; some may already be fixed.

## Done

- **Ender Dragon diving under the island.** The dragon now holds its flight until the chunk with the exit podium is loaded. See `crates/lodatium-core/src/entity/boss/ender_dragon.rs`.
- **Walking through blocks the client cannot see ("ghost chunks").** Four causes are fixed:
  - generation could write into chunks that were already finished (`crates/lodatium-world/src/chunk_system/generation_cache.rs`),
  - moves into chunks the client had not been sent were accepted (`crates/lodatium-core/src/entity/player/client_move.rs`),
  - chunks were not sent again after a respawn in the same dimension (`crates/lodatium-core/src/world/mod.rs`),
  - stale cached chunk packets were sent while the game was frozen (`crates/lodatium-core/src/server/mod.rs`).

## P0: world loss and collision

1. **A chunk that fails to load is regenerated and can then overwrite the saved one** (S). A read error takes the same path as a missing chunk, except for unsupported versions. Keep the file untouched and report the error. See the `LoadedData::Error` arm in `crates/lodatium-world/src/chunk_system/worker_logic.rs`.
2. **Wrong block collision after joining as a spectator and switching game mode** (S to M, reported). Start at `crates/lodatium-core/src/net/java/play/change_game_mode.rs` and `crates/lodatium-core/src/net/chunk_sender.rs`.

## P1: crashes, saves and abuse

3. **Player data is not written atomically** (S). `save_player_data` in `crates/lodatium-world/src/data/player_data.rs` writes over the old file, so a crash mid-write can truncate it. Write to a temporary file and rename it. Also check that an older snapshot cannot overwrite a newer one (reported).
4. **Advancement files from an older data version are refused** (S). `crates/lodatium-core/src/entity/player/advancement/disk.rs` accepts only the current version. Upgrade old files instead.
5. **A command block running a plugin command can crash the server** (S, reported). See `crates/lodatium-core/src/block/entities/command_block.rs`.
6. **Daylight detectors can panic on upgraded worlds** (S, reported). See `crates/lodatium-core/src/block/entities/daylight_detector.rs`.
7. **Nether generation can deadlock the worker pool** (M, reported). Confirm it still happens, then look in `crates/lodatium-world/src/chunk_system/`.
8. **A chunk replaced in place can still run old scheduled ticks** (M, reported). See `crates/lodatium-world/src/tick/`.
9. **Block placement is not fully validated against what the client is allowed to do** (M, reported). See `crates/lodatium-core/src/net/java/play/use_item_on.rs`.
10. **Movement and flight checks are minimal** (M to L). Client authoritative movement is deliberate, so decide how strict to be before writing checks. See `crates/lodatium-core/src/entity/player/client_move.rs`.
11. **Memory grows with each join and leave** (M, reported, about 3 MB each). Measure first.

## P2: visible correctness

12. **Water and lava placed by world generation may never start flowing** (S to M, reported). Check which fluid ticks generation schedules in `crates/lodatium-world/src/generation/`.
13. **Worlds from other servers or older versions can load with wrong or missing blocks** (M each, reported): chunks with mixed biomes, worlds migrated from Paper, and old converted worlds. See `crates/lodatium-datafix/` and `crates/lodatium-world/src/chunk/`.
14. **Chunks arrive slowly while the player is moving** (M to L, reported). Likely the largest performance gain a player would notice. See `crates/lodatium-core/src/net/chunk_sender.rs`.
15. **Some plugin events are declared but never fired** (S each). About 40 event types under `crates/lodatium-core/src/plugin/api/events/` have no use elsewhere in the server. Fire them or remove them.

## P3: the project itself

16. **Verify gameplay against vanilla** (L, ongoing). Start with containers, redstone, fluids and plants, and turn each verified behaviour into a GameTest ([INTEGRATION_TESTING.md](../INTEGRATION_TESTING.md)).
17. **A stable plugin contract** (M). Version the WIT package, document how to migrate between versions, and settle the native plugin ABI.
18. **A way to extract game data** (M). The data in `assets/` comes from an external extractor mod (see [NOTICE.md](../NOTICE.md)). A new Minecraft version needs one that Lodatium controls.
19. **First release** (M). Play test with real clients, then publish binaries and a container image. The release workflows stay off until the repository variable `LODATIUM_PUBLISH` is `true`.

Large or optional work such as splitting the world tick by region, more SIMD paths and anti-xray can wait until P0 and P1 are clear.
