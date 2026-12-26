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
- **Saved data overwritten after a failed read.** Unreadable chunks stay on disk, and player data is written atomically with a backup.
- **Failing generation retried without a pause**, which kept a core busy and stopped chunks from unloading.
- **Crashes** from plugin commands in command blocks and from daylight detectors on upgraded worlds.
- **Memory growth while exploring**, caused by allocator fragmentation on Linux.

## P0: collision

1. **Wrong block collision after joining as a spectator and switching game mode** (S to M, reported). Start at `crates/lodatium-core/src/net/java/play/change_game_mode.rs` and `crates/lodatium-core/src/net/chunk_sender.rs`.

## P1: crashes, saves and abuse

2. **Advancement files from an older data version are refused** (S). `crates/lodatium-core/src/entity/player/advancement/disk.rs` accepts only the current version. Upgrade old files instead.
3. **Nether generation can deadlock the worker pool** (M, reported). Confirm it still happens, then look in `crates/lodatium-world/src/chunk_system/`.
4. **A chunk replaced in place can still run old scheduled ticks** (M, reported). See `crates/lodatium-world/src/tick/`.
5. **Block placement is not fully validated against what the client is allowed to do** (M, reported). See `crates/lodatium-core/src/net/java/play/use_item_on.rs`.
6. **Movement and flight checks are minimal** (M to L). Client authoritative movement is deliberate, so decide how strict to be before writing checks. See `crates/lodatium-core/src/entity/player/client_move.rs`.
7. **Memory grows with each join and leave** (M, reported, about 3 MB each). Measure first.

## P2: visible correctness

8. **Water and lava placed by world generation may never start flowing** (S to M, reported). Check which fluid ticks generation schedules in `crates/lodatium-world/src/generation/`.
9. **Worlds from other servers or older versions can load with wrong or missing blocks** (M each, reported): chunks with mixed biomes, worlds migrated from Paper, and old converted worlds. See `crates/lodatium-datafix/` and `crates/lodatium-world/src/chunk/`.
10. **Chunks arrive slowly while the player is moving** (M to L, reported). Likely the largest performance gain a player would notice. See `crates/lodatium-core/src/net/chunk_sender.rs`.
11. **Four plugin events wait for missing gameplay** (S to M each): sculk catalysts blooming (`sculk-bloom`), the item a vault shows (`vault-display-item`), experience orbs merging (`experience-orb-merge`) and players putting items on armor stands (`player-armor-stand-manipulate`).
    Next to them: the second wave of a raid can start about two seconds after the first (seen with a view distance of 2), and `/summon` reports success when a plugin refuses the vehicle.

## P3: the project itself

12. **Verify gameplay against vanilla** (L, ongoing). Start with containers, redstone, fluids and plants, and turn each verified behaviour into a GameTest ([INTEGRATION_TESTING.md](../INTEGRATION_TESTING.md)).
13. **A stable plugin contract** (M). Version the WIT package, document how to migrate between versions, and settle the native plugin ABI.
14. **A way to extract game data** (M). The data in `assets/` comes from an external extractor mod (see [NOTICE.md](../NOTICE.md)). A new Minecraft version needs one that Lodatium controls.
15. **First release** (M). Play test with real clients, then publish binaries and a container image. The release workflows stay off until the repository variable `LODATIUM_PUBLISH` is `true`.

Large or optional work such as splitting the world tick by region, more SIMD paths and anti-xray can wait until P0 and P1 are clear.
