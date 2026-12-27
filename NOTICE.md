# Notice

Lodatium is derived from **Pumpkin** (<https://github.com/Pumpkin-MC/Pumpkin>), a Minecraft server written in Rust by the Pumpkin contributors. Lodatium has been modified from that work since 2026-12-24. It is a separate project: it is not maintained, endorsed or supported by the Pumpkin project, so please do not report Lodatium problems to them.

## Server

The server and tools are licensed under the GNU General Public License v3.0 (see [LICENSE](LICENSE)). Copyright in the original code stays with the Pumpkin contributors, including Copyright © 2026 Aleksander Medvedev. Lodatium starts from Pumpkin commit `c61deff10fb213c108d61c22c55c8946ec143215`, and the history of that repository records who wrote what up to there. Copyright in later changes belongs to the people who made them.

### Changes brought over later

These fixes were ported from Pumpkin after that commit and adapted to Lodatium:

| Pumpkin commit | What | Author |
| :-- | :-- | :-- |
| `7d077c25` | chunk status names | calicokatsu |
| `8d6eb2b0` | hardcore, version history and game time in `level.dat` | Megalith |
| `dfd6efc2` | half-read packets during keep-alives | Zinedin Polic |
| `62194d0e` | stalled joins | Denys Shatin, MegalithOfficial |
| `c15888cd` | decorated pots | Megalith |
| `7885fe15, b34b04f1` | sulfur pools and lakes | Megalith |
| `0ff390e7` | code generator formatting | Zinedin Polic |
| `7e06dabc` | NetherNet reassembly size limit | Batuhan |
| `7a8734e1` | vault activation, keys and rewards | Megalith |
| `42d29bf3` | code generator full run, duplicate status effects | Zinedin Polic |

## Plugin API

The `lodatium-plugin-api` and `lodatium-plugin-wit` crates are derived from `pumpkin-plugin-api` and `pumpkin-plugin-wit`. They remain licensed under MIT OR Apache-2.0, with their original copyright lines ("Copyright (c) 2024-2026 Pumpkin Contributors"). The license files are kept unchanged in each crate, including `LICENSE-MIT-MICROSOFT` in `lodatium-plugin-wit`.

## Game data

The game data in `assets/` was produced with the Pumpkin Extractor (<https://github.com/Pumpkin-MC/Extractor>), a mod that dumps data from the running game. Lodatium does not maintain its own extractor yet.

Third-party data and its terms are listed in [assets/NOTICE.md](assets/NOTICE.md).
