# Roadmap

The goal is a server that a player cannot tell from the official Minecraft Java Edition 26.4.1 server, written our own way inside. The phases below are in order. The first one comes before everything else: a server must not lose or corrupt worlds.

Sizes are rough guesses, not measurements: **S** under a day, **M** a few days, **L** a week or more.

Items marked **reported** have not been reproduced or confirmed in this code base. Reproduce them before changing anything; some may already be fixed. Everything else was found on 2026-12-27 by reading our code next to the decompiled Java, without running it, so start each item with a test that fails.

## Where we stand

Almost every vanilla class has a counterpart here. What is missing is behaviour inside things that are already registered. The numbers count counterparts, not lines that match.

| Area | Vanilla | Lodatium | Known to be incomplete |
| :-- | --: | --: | :-- |
| Block classes in use | 265 | 265 | 8 |
| Block entity types | 49 | 49 | none known |
| Items with their own use logic | 51 | 50 | not measured |
| Entity types | 163 | 163 | 4, none of them mobs |
| AI goal registrations | 790 | 790 | numbers inside goals not compared |
| Synced entity fields | 231 | 219 | |
| Commands | 88 | 85 | 6 |
| Game rules with an effect | 59 | 49 | |
| Loot functions | 42 | 30 | |
| Loot conditions | 20 | 16 | |
| Advancement triggers | 58 | 56 | about 8 |
| Packets, to the server and to the client | 88 and 176 | 88 and 175 | 9 are never sent |

Not measured yet: lighting, chunk tickets, points of interest, Bedrock, and the exact constants of mobs and items.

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
- **Loot lost in containers.** Chests, barrels, dispensers, droppers, hoppers, crafters and shulker boxes keep their loot table until something uses them (`PendingLoot` in `crates/lodatium-core/src/block/entities/mod.rs`).
- **Orbs and projectiles saved in part.** Experience orbs keep their value, age and count, merge, and have the right size. Projectiles keep their item, motion and firework data.

## Phase 0: keep what players have

Done when every block entity type and every saved entity type survives a save and reload without losing a vanilla NBT key, and generated camps, trial chambers and jungle temples hold no empty loot container.

1. **Player commands race with the tick** (M, effect not reproduced). They run outside it. See `net/java/mod.rs`.
2. **Ender pearls in flight are not saved with the player and do not load chunks** (M).
3. **Advancement files from an older data version are refused** (S). `entity/player/advancement/disk.rs` accepts only the current version. Upgrade old files instead.
4. **Nether generation can deadlock the worker pool** (M, reported). Confirm it still happens, then look in `crates/lodatium-world/src/chunk_system/`.
5. **A chunk replaced in place can still run old scheduled ticks** (M, reported). See `crates/lodatium-world/src/tick/`.
6. **Memory grows with each join and leave** (M, reported, about 3 MB each). Measure first.
7. **A double chest checks only the lock of the clicked half** (S). An unlocked half can open a locked one and roll its loot. See `block/blocks/chests.rs`; vanilla is `ChestBlock.MENU_PROVIDER_COMBINER`.
8. **Fishing bobbers are saved with the chunk** (S, from reading). Vanilla never saves them. See `world/mod.rs`.

Paths without a crate are under `crates/lodatium-core/src/`, here and below.

## Phase 1: what every player sees

Done when each item has a GameTest or packet test that failed before the fix, and two people with real clients can go through the list and find nothing wrong.

| What | Size | Where | Vanilla |
| :-- | :-- | :-- | :-- |
| Wrong collision after joining as a spectator and switching game mode (reported) | S to M | `net/java/play/change_game_mode.rs` | |
| Armor stands cannot be used or dressed, and their pose, size and arms are not sent | M | `entity/decoration/armor_stand.rs` | `ArmorStand` |
| Everyone spawns on the same block | M | `world/mod.rs` | `PlayerSpawnFinder` |
| No locator bar | M | `command/commands/waypoint.rs` is all there is | `ServerWaypointManager` |
| The recipe book is always fully unlocked and never saved | M | `world/mod.rs` | `ServerRecipeBook` |
| Explosions never light fires | S | `world/explosion/mod.rs` | `ServerExplosion.createFire` |
| Experience orbs do not drift in water, bounce on lava or leave blocks; trades and breeding split them | S | `entity/experience_orb.rs` | `ExperienceOrb` |
| Boats do not pick up mobs | S | `entity/vehicle/boat.rs` | `AbstractBoat.tick` |
| Thrown items ignore the thrower's own movement | S | `entity/projectile/mod.rs` | `Projectile.shootFromRotation` |
| Maps lack water depth and averaged colours, and refresh a small area | M | `world/map.rs` | `MapItem.update` |
| Scaffolding does not extend | S | no code yet | `ScaffoldingBlockItem` |
| Bone meal does nothing on nether fungus | S | `block/blocks/plant/fungus.rs` | `NetherFungusBlock` |
| Rails, plates and repeaters use the wrong support check | S | `block/blocks/redstone/` | `Block.canSupportRigidBlock` |
| No damage outside the world border | S | no code yet | `LivingEntity.baseTick` |
| Freezing does not slow, turtle helmets do nothing, the Wither leaves no roses | S each | `entity/` | `LivingEntity`, `Player` |
| Missing sounds: level up, `/give`, respawn anchor | S | `entity/player.rs` | `Player.giveExperienceLevels` |
| Ten game rules have no effect | M | `world/mod.rs` | `MinecraftServer.onGameRuleChanged` |
| The score on the death screen is always 0 | S | `entity/player.rs` | `Player.increaseScore` |
| Chunks arrive slowly while moving (reported) | M to L | `net/chunk_sender.rs` | |

The ten game rules are `immediate_respawn`, `reduced_debug_info`, `limited_crafting`, `locator_bar`, `allow_entering_nether_using_portals`, `log_admin_commands`, `max_command_forks`, `ender_pearls_vanish_on_death`, `elytra_movement_check` and `player_movement_check`.

`entity/player.rs` and `world/mod.rs` are shared by many of these. Give each of them one owner at a time.

## Phase 2: world systems

Done when the same GameTests pass here and on the official server.

- **Sculk catalysts never spread** (M). `block/entities/sculk_catalyst.rs`; the spreader used by generation exists in `lodatium-world`.
- **Raids** (M): Bad Omen skips the checks before Raid Omen, and the second wave can start about two seconds after the first (seen with a view distance of 2).
- **Fluids** (M): kelp, seagrass and bubble columns do not count as water, and a late tick can run on a replaced fluid. See `block/fluid/flowing_trait.rs`. Water and lava placed by generation may never start flowing (reported).
- **Small ones** (S each): farmland and dirt paths do not lift what stands on them, hoppers miss falling items between transfers, primed TNT has no owner, blocks blown up by a player drop no experience, two player attributes are not read.
- **Drops do not follow the world seed** (M). They use a thread random instead of vanilla's random sequences.
- **Block placement is not fully validated against what the client is allowed to do** (M, reported). See `net/java/play/use_item_on.rs`.
- **Worlds from other servers can load with wrong or missing blocks** (M each, reported): chunks with mixed biomes and worlds migrated from Paper. See `crates/lodatium-datafix/` and `crates/lodatium-world/src/chunk/`.
- **Plugin events that wait for gameplay** (S each): `sculk-bloom` and `player-armor-stand-manipulate`. `/summon` also reports success when a plugin refuses the vehicle.

## Phase 3: datapacks and commands

Done when the command tree equals vanilla's apart from a written list of exceptions, all loot functions, conditions and advancement triggers work, and a test pack with one entry per registry changes gameplay.

- **Pack enchantments, songs, instruments, trims and similar reach the client but not the gameplay** (L). It uses tables compiled into the server. Design this first: it touches the code generator, item codecs and enchantment logic together.
- **`/execute store` supports only `score`**, and `if function`, `if items` and `if slots` are missing (M).
- **`score` and `nbt` text do not exist, and selectors are resolved only on signs** (M). See `crates/lodatium-util/src/text/mod.rs`.
- **Twelve loot functions and four conditions are missing**, along with most number providers (M). See `crates/lodatium-util/src/loot_table/parser.rs`.
- **Two advancement triggers are missing and several conditions are ignored** (M).
- **Missing commands** (M): `environmentattribute`, `version`, `jfr`, and subcommands of `item`, `data`, `debug` and `place`.
- **Environment attributes and timelines from packs are mostly ignored** (L).

## Phase 4: running a server

Done when an RCON client works and every accepted setting has code that reads it and a test.

- **No RCON** (S).
- **Settings that are accepted and do nothing** (M): `pause_when_empty_seconds`, `entity_broadcast_range`, `hide_online_players`, `enforce_allowlist`.
- **Missing** (M): tick watchdog, code of conduct, low disk warning, ping from old clients, `enable-status`, `max-world-size`, `generate-structures`.
- **Packets never sent** (S): message and icon of the server after joining, entering combat. The client's chat visibility setting is stored and ignored.
- **Worlds older than 1.21.11 are refused** (L). Nothing is overwritten. Decide between writing the upgrades and asking admins to open the world once in vanilla.

## Phase 5: depth

Having a counterpart does not make it right. Go family by family (containers, redstone, mobs, items, sounds), compare every constant, durability cost and AI parameter with the Java, and keep a tracker like the one in `.agents/skills/lodatium-mob-parity/`. A family is done when each line of its tracker was checked and its behaviour is a GameTest ([INTEGRATION_TESTING.md](../INTEGRATION_TESTING.md)).

Phases 2, 3 and 4 can go on side by side once phase 0 is done. Until phase 5 ends, say "matches vanilla" only about what was compared.

## Differences to keep

- The player's own movement is client authoritative, and moves into chunks not yet sent are refused.
- Unreadable chunks stay on disk instead of being generated again.
- Reading a height in an unloaded chunk returns the world minimum.
- Plugins, telemetry (off, with no address), the `loda` world format and ticking entities in parallel islands are our own.

To be decided by the maintainer: random ticks run in parallel here, so their order differs from vanilla, and movement and flight checks are minimal.

## The project itself

- **Faster builds: shrink `lodatium-data`, then split it if that is still worth it** (M to L, next after the current work). It is 86 MB of generated Rust in one crate. Compiling it takes more than 5 GB of memory and mostly one core, and it is compiled again for each feature set. In order: record a fingerprint of all its data and a time and memory baseline; turn the biome trees and noise routers from `const` into `static`; move block states, structure templates and biome trees into binary tables behind the same API; build one feature set per profile; then measure, and split into crates only if the peak is still above 2.5 GB. Done when the crate needs less than 2.5 GB, a clean debug build is at least a third faster on the same machine, and the fingerprint has not changed. After that `lodatium-core` becomes the next limit, at 3 to 4 GB.
- **A stable plugin contract** (M). Version the WIT package, document how to migrate between versions, and settle the native plugin ABI.
- **A skin plugin for everyone** (M, after phase 0). An official Lodatium plugin that does what SkinsRestorer does on Java servers: players on a server with `online_mode = false` get the skin of the account with their name, and `/skin` picks another one. The server itself stays like vanilla, which shows no skins there. The plugin API can already read and set a skin (`get-skin` and `set-skin` in `player.wit`) but not show the change to players who are online, so that call comes first. The plugin keeps a cache of skins, asks Mojang only when it must, and does nothing when Mojang does not answer. It lives in its own repository and doubles as an example for plugin authors. Done when a player without an account joins with a skin and `/skin` changes it for everyone in sight without a relog.
- **A way to extract game data** (M). The data in `assets/` comes from an external extractor mod (see [NOTICE.md](../NOTICE.md)). A new Minecraft version needs one that Lodatium controls.
- **First release** (M). Play test with real clients, then publish binaries and a container image. The release workflows stay off until the repository variable `LODATIUM_PUBLISH` is `true`.

Large or optional work such as splitting the world tick by region, more SIMD paths and anti-xray can wait until phases 0 and 1 are clear.
