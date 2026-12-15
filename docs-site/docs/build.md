---
title: Build and bundles
---

# Build and bundles

Use the [installer](install.md) for a normal workstation. Build from source when you want to choose which tools ship in the binary. For a standalone machine that needs neither hub nor peer support, try the lean build. Keep the full build on the laptop if it needs to run the hub.

```sh
cargo build --release -p construct --no-default-features --features lean
target/release/construct --help
```

Check the commands in that output against the features you need before copying the binary to another machine. To prepare a peer for a different CPU, see [stamped peers](#stamped-peers).

## A release build

```sh
cargo build --release -p construct
./target/release/construct --version
```

The workspace requires Rust 1.91 or newer. The release profile is defined once in the root `Cargo.toml`: `opt-level = "z"`, fat LTO, one codegen unit, stripped symbols, and `panic = "abort"`. The output is `target/release/construct`.

For a development build, `cargo build -p construct` writes `target/debug/construct`. The debug profile keeps line tables but drops full debug info, because every integration test links the whole library.

## Bundles

The binary's cargo features come in three named bundles. Features are additive, and `--no-default-features` is the floor: core tools only.

| Bundle | Command | What it links |
| --- | --- | --- |
| `full` | default; `cargo build --release -p construct` | Every release feature: keyring, web, memory, skills, history, jobs, deck, hub, peer, script, wakes, wake-tool |
| `lean` | `--no-default-features --features lean` | web, memory, and skills; no keyring, no hub, no peer, no deck |
| bare | `--no-default-features` | The six core tools: bash, read, write, edit, grep, glob |

`full` is what every release build uses. `lean` is the small drop build. It leaves out the keyring, so its secrets are environment-only and `construct secrets set` refuses. It also leaves out the hub and peer, Deck's tools, wake scripts, file and log wake sources, and the agent's `wake` tool.

A single feature can be added to a bundle to measure it:

```sh
cargo build --release -p construct --no-default-features --features lean,keyring
```

A peer build is the bare build plus the dialer:

```sh
cargo build --release -p construct --no-default-features --features peer
```

That build has the core tools and `construct peer`, no hub listener, and an environment-only key store. It is the shape published for stamped peers.

## Feature crates

Each optional tool is its own crate and implements a `ToolSource`; the binary turns it on with one feature in `crates/construct/src/cli/sources.rs`. This is ADR 0064: a build without a crate compiles none of its dependencies, and the only `cfg` is in that file.

| Feature | Crate | Adds |
| --- | --- | --- |
| `web` | `construct-tools-web` | `web_search`, `web_fetch` |
| `memory` | `construct-tools-memory` | the `memory` tool |
| `skills` | `construct-tools-skills` | `skill`, `skill_manage` |
| `history` | `construct-tools-history` | `recall_result`, `journal_query` |
| `jobs` | `construct-tools-jobs` | the `job` tool |
| `deck` | `construct-deck` | `developer`, the boundary tools, the `deck` coordinator tool |
| `wake-tool` | `construct-tools-wake` | the agent's `wake` tool |
| `script` | `construct-script` | wake and tool scripts on a confined QuickJS runtime |
| `wakes` | `construct-wakes` | `file` and `log` wake sources for `construct watch` and `construct peer` |
| `hub` | `construct-hub` | `construct hub` and the `peer` tool |
| `peer` | `construct-peer` | `construct peer`, the dialing side |
| `keyring` | `construct-core` feature | OS keyring storage for secrets |

The tool crates in `full` are the model's optional groups. Their contents are described under [Tools](features/tools.md). `construct manifest` prints the features and tool names this binary actually has, as JSON.

## Size

Sizes depend on target, version, and profile. As a guide:

- The full [v0.9.1 release](https://github.com/strf0x1/construct/releases/tag/v0.9.1) executable measures 10,466,288 bytes (9.98 MiB) on macOS arm64 after extraction. The exact size varies by target and version.
- ADR 0064 recorded 8,393,936 bytes for `full` and 6,322,912 bytes for `lean` on arm64 macOS at an earlier revision. Those are historical measurements, not the current binary.

The static musl builds are larger than the glibc and macOS builds because they bake in Mozilla's TLS roots as extra roots, so an HTTPS model call works with no certificate store on the host.

## Stamped peers

`construct build` turns a construct binary into a drop-and-run peer for this home's hub by appending a stamp. The stamp carries the hub URL, the hub's public key, the peer id, the sandbox preset, and config keys. It never carries a secret: model calls default to `llm = "hub"`, so the peer needs no API key.

```sh
construct build --name nas --tailscale --invite
construct build --name pi --url ws://192.168.1.20:9443 --target aarch64-unknown-linux-musl
```

For the machine you are on, `construct build` stamps the running binary. For another target, it downloads the published bare binary for this version (`construct-<target>-bare`), verifies its SHA-256, and caches it under `$CONSTRUCT_HOME/cache/release/<version>/`. `--target` takes a Rust target triple. `--from <path>` stamps a local binary instead, and `--release` forces a release download even for the current target.

`--profile` selects the published profile; `bare` is the only one, and it is the default. `--sandbox` accepts `workspace`, `readonly-host`, or `off`. `-o` or `--out` sets the output path, default `./construct-<name>`. On macOS the appended stamp breaks `codesign --strict`; the binary still runs, but it cannot be notarized as is.

The full deployment sequence, including the invite token and a systemd or launchd unit, is in [A real deployment](peers/walkthrough.md). The design is ADR 0073.

## Installing from a release archive

A release publishes `construct-<target>.tar.gz` and its `.sha256` for each supported target, plus a raw `construct-<target>-bare` and its `.sha256` for the two static musl targets. The archive contains the binary, `LICENSE`, `README.md`, `VERSION`, and `THIRD-PARTY-LICENSES.txt` under `construct-<target>/`.

```sh
shasum -a 256 -c construct-aarch64-apple-darwin.tar.gz.sha256
tar -xzf construct-aarch64-apple-darwin.tar.gz
install -m 0755 construct-aarch64-apple-darwin/construct ~/.local/bin/construct
construct --version
```

Archive names carry no version, so `releases/latest/download/<archive>` always names the newest published build and `releases/download/vX.Y.Z/<archive>` names one version. The installer in [Install](install.md) performs these steps for you.
