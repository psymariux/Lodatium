<div align="center">

<img src="assets/branding/lodatium-logo.svg" alt="Lodatium" width="440">

A Minecraft server written from scratch in Rust.

[![CI](https://github.com/psymariux/Lodatium/actions/workflows/rust.yml/badge.svg)](https://github.com/psymariux/Lodatium/actions/workflows/rust.yml)
[![License: GPL v3](https://img.shields.io/badge/License-GPLv3-yellow.svg)](LICENSE)

[Quick install](#quick-install) | [Build](#build-from-source) | [Configure](#configuration) | [Plugins](#plugins) | [Plugin book](https://psymariux.github.io/lodatium-book/) | [Roadmap](docs/ROADMAP.md) | [Contributing](CONTRIBUTING.md)

</div>

Lodatium aims to behave like the official (vanilla) Java Edition server while spreading work over more CPU cores. It is not a fork of Mojang's code and it cannot load Bukkit, Paper or Fabric plugins. It has its own Wasm and native plugin APIs.

## Status

Lodatium is in **early development**. Pre-release binaries are published on [GitHub Releases](https://github.com/psymariux/Lodatium/releases). Expect missing features and behaviour that differs from vanilla, and keep backups of any world you care about.

| Area | State |
| --- | --- |
| Java Edition | 26.4.1 only. Older clients need a plugin. |
| Bedrock Edition | 1.26.70, work in progress. Enabled by default. |
| World | Vanilla-style generation, lighting, saving. Anvil, Linear and Loda chunk formats. |
| Gameplay | Blocks, items, mobs, combat, redstone, commands and advancements exist, but parity with vanilla is incomplete and mostly unverified. |
| Server | Query, LAN broadcast, the management server protocol, BungeeCord, BungeeGuard and Velocity forwarding. |

Player movement is client authoritative. This is deliberate and differs from vanilla.

## Quick install

These commands download the latest Early Dev pre-release binary for your OS and CPU architecture, verify its SHA-256 checksum against `checksums.sha256`, and initialize `lodatium.toml` inside `./lodatium-server`:

**Linux and macOS (curl)**

```sh
curl -fsSL https://raw.githubusercontent.com/psymariux/Lodatium/master/scripts/install.sh | sh
```

**Windows (PowerShell)**

```powershell
irm https://raw.githubusercontent.com/psymariux/Lodatium/master/scripts/install.ps1 | iex
```

**Windows (curl.exe)**

```cmd
curl.exe -fsSL https://raw.githubusercontent.com/psymariux/Lodatium/master/scripts/install.ps1 -o install.ps1 && powershell -ExecutionPolicy Bypass -File install.ps1
```

You can override the target folder or release tag with `LODATIUM_DIR` and `LODATIUM_VERSION` (for example `LODATIUM_DIR=./my-server curl -fsSL ... | sh`). Prebuilt macOS binaries target Apple Silicon (`ARM64`); on Intel Macs, build from source below.

## Build from source

You need:

- [Rust](https://www.rust-lang.org/tools/install) 1.97 or newer (stable)
- Git and a C compiler
- Internet access for the first build, which downloads the Minecraft server jar from Mojang and extracts the vanilla data pack into `assets/datapack/`. To use a jar you already have, set `LODATIUM_MINECRAFT_SERVER_JAR` to its path.

```sh
git clone https://github.com/psymariux/Lodatium.git
cd Lodatium
cargo build --release -p lodatium
```

The release profile uses fat LTO, which is slow and needs a lot of memory. For a faster build, set `CARGO_PROFILE_RELEASE_LTO=thin`.

## Run

The server reads and writes its config, world and plugins in the current working directory, so give it its own folder:

```sh
mkdir server
cd server
../target/release/lodatium
```

It listens on TCP 25565 for Java Edition and on 19132 (TCP and UDP) for Bedrock Edition. Type `stop` in the console to shut it down. Running a Minecraft server means you accept the [Minecraft EULA](https://www.minecraft.net/en-us/eula).

| Argument | Effect |
| --- | --- |
| `--init-settings` | Write `lodatium.toml` and exit. |
| `--force-upgrade` | Upgrade the world before starting. |
| `--convert-world <loda\|anvil\|linear>` | Convert the world to another chunk format and exit. |
| `--tests [selector]` | Run GameTests instead of a normal server. |

## Configuration

All settings live in `lodatium.toml`, created with default values on first start. Missing keys are filled in when the server loads the file.

```toml
[networking.java]
address = "0.0.0.0:25565"
online_mode = true
max_players = 1000
view_distance = 16
motd = "A Lodatium server"

[networking.bedrock]
enabled = true

[plugins]
enabled = true

[update_checker]
enabled = true

[telemetry]
enabled = false
```

- The update checker is on by default and asks the GitHub API for the latest Lodatium release at startup.
- Telemetry is off by default, and nothing is sent while `telemetry.endpoint` is empty.

The doc comments in [`crates/lodatium-config`](crates/lodatium-config/src/lib.rs) describe every setting.

## Docker

There is no published image. The included `Dockerfile` builds from source:

```sh
mkdir -p data
sudo chown -R 2613:2613 data   # the container runs as UID/GID 2613
docker compose up -d --build
```

The server's files are kept in `./data`. Building needs network access and several GB of memory and disk.

## Plugins

Put plugin files in the `plugins/` folder next to `lodatium.toml`.

- **Wasm components** use the WIT package `lodatium:plugin@0.2.1` in [`crates/lodatium-plugin-wit`](crates/lodatium-plugin-wit). The Rust SDK is [`lodatium-plugin-api`](crates/lodatium-plugin-api). It is not on crates.io, so depend on it through Git:

  ```toml
  [lib]
  crate-type = ["cdylib"]

  [dependencies]
  lodatium-plugin-api = { git = "https://github.com/psymariux/Lodatium" }
  ```

  ```sh
  rustup target add wasm32-wasip3
  cargo build --release --target wasm32-wasip3
  ```

  See the [example plugin](crates/lodatium-plugin-api/examples/sdk_helpers.rs).

- **Native libraries** (`.so`, `.dll`, `.dylib`) are also loaded. They run with the server's full permissions, so only use ones you trust, and rebuild them for each server build.

The plugin APIs are still changing.

The [plugin book](https://psymariux.github.io/lodatium-book/) ([source](https://github.com/psymariux/lodatium-book)) shows how to write a plugin in Rust, Python, JavaScript, Go, Lua, C or C++, and lists every event and call.

## Tests

```sh
cargo fmt --check
cargo clippy --all-targets
rustup target add wasm32-wasip3   # needed by the plugin SDK tests
cargo test
cargo run -p lodatium -- --tests  # GameTests
```

[INTEGRATION_TESTING.md](INTEGRATION_TESTING.md) explains how to write GameTests.

## Roadmap

[docs/ROADMAP.md](docs/ROADMAP.md) lists what is planned, in priority order.

## Contributing

Bug reports and pull requests are welcome on [GitHub](https://github.com/psymariux/Lodatium/issues). Read [CONTRIBUTING.md](CONTRIBUTING.md) first. Report security problems privately, as described in [SECURITY.md](SECURITY.md).

## License

- The server and tools are licensed under the [GNU General Public License v3.0](LICENSE).
- The plugin crates `lodatium-plugin-api` and `lodatium-plugin-wit` are licensed under [MIT](crates/lodatium-plugin-api/LICENSE-MIT) OR [Apache-2.0](crates/lodatium-plugin-api/LICENSE-APACHE).
- [NOTICE.md](NOTICE.md) records where the code comes from. [assets/NOTICE.md](assets/NOTICE.md) covers third-party data.

Lodatium is not an official Minecraft product and is not approved by or associated with Mojang or Microsoft.
