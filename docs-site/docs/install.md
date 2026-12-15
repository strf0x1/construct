---
title: Install
---

# Install

```sh
curl -fsSL https://construct.sprawlcommons.com/install.sh | sh
```

The installer downloads a published GitHub release, verifies it, checks that the binary runs on this machine, and installs `construct` into `~/.local/bin`. If any step fails it stops before replacing an existing install.

It never uses sudo, never edits your shell profile, and configures no models. It talks to GitHub only. If `~/.local/bin` is not on your `PATH`, it prints the line to add; it does not add it for you.

## Check the installation

```sh
construct --version
```

If you see a version number, [run your first session](quickstart.md). If you see “command not found”, run `$HOME/.local/bin/construct --version`. If that works, use the PATH instruction printed by the installer.

## What the installer does

1. Identifies the operating system and architecture, and picks one target.
2. Resolves one release version: the latest published release, or the version you pass. Draft and pre-release tags are skipped by "latest".
3. Downloads `construct-<target>.tar.gz` and `construct-<target>.tar.gz.sha256`.
4. Verifies the archive's SHA-256 with `sha256sum` or `shasum`.
5. Unpacks the archive and runs the contained binary with `--version`. A binary this system cannot load, usually an older glibc, fails here.
6. Copies the binary into the install directory and moves it into place with one atomic rename, so a working copy is never left half replaced.

## Supported targets

| Platform | Target triple | Notes |
| --- | --- | --- |
| Linux x86-64, glibc | `x86_64-unknown-linux-gnu` | Needs glibc 2.35 or newer. Built on Ubuntu 22.04. |
| Linux x86-64, static musl | `x86_64-unknown-linux-musl` | Chosen when `ldd` reports musl. Needs no libc. |
| Linux arm64, static musl | `aarch64-unknown-linux-musl` | The only Linux arm64 build. Needs no libc. |
| macOS arm64 | `aarch64-apple-darwin` | Built on a macOS 15 runner. |
| macOS x86-64 | `x86_64-apple-darwin` | Built on a macOS 15 runner. |

The target is chosen from `uname -s` and `uname -m`. On Linux x86-64, the installer runs `ldd --version`; if it mentions musl, it installs the static musl build, otherwise the glibc build. Linux arm64 has only the static musl build, so no libc check is needed.

On macOS, a shell running under Rosetta reports `x86_64` on Apple silicon. The installer checks `sysctl -n hw.optional.arm64` and selects the native arm64 build in that case.

## Options

Pin a version, for example to roll back:

```sh
curl -fsSL https://construct.sprawlcommons.com/install.sh | sh -s -- --version v0.9.2
```

Choose another directory:

```sh
curl -fsSL https://construct.sprawlcommons.com/install.sh | sh -s -- --dir "$HOME/bin"
```

`--version` also reads `CONSTRUCT_VERSION`, and `--dir` also reads `CONSTRUCT_INSTALL_DIR`. The default directory is `~/.local/bin`; `HOME` must be set unless you pass `--dir`. `install.sh --help` prints the same options and the target list.

## Verify a download yourself

Every release lists its archive and a matching `.sha256` file. The archive contains the binary, `LICENSE`, `README.md`, `VERSION`, and `THIRD-PARTY-LICENSES.txt` inside a `construct-<target>/` directory.

```sh
shasum -a 256 -c construct-aarch64-apple-darwin.tar.gz.sha256
tar -xzf construct-aarch64-apple-darwin.tar.gz
./construct-aarch64-apple-darwin/construct --version
```

On Linux, use `sha256sum -c construct-x86_64-unknown-linux-gnu.tar.gz.sha256`. To install the unpacked binary by hand:

```sh
install -m 0755 construct-aarch64-apple-darwin/construct ~/.local/bin/construct
```

Archives are published at `https://github.com/strf0x1/construct/releases`. Archive names carry no version, so the `latest/download/` path always points at the newest published build.

## Build from source

The workspace requires Rust 1.91 or newer.

```sh
cargo build --release -p construct
./target/release/construct --version
```

The release profile uses `opt-level = "z"`, fat LTO, one codegen unit, stripped symbols, and `panic = "abort"`. [Build and bundles](build.md) covers the feature bundles and stamped peer binaries.

## macOS Gatekeeper

The macOS binaries are not code-signed or notarized. A binary downloaded with `curl`, as the installer does, carries no quarantine flag and runs. A binary downloaded through a browser is quarantined and Gatekeeper blocks it. Clear the flag once:

```sh
xattr -d com.apple.quarantine construct
```

## The Landlock warning on Linux

The tool sandbox on Linux uses Landlock, which arrived in Linux kernel 5.13. The installer checks the kernel version and warns when the kernel predates 5.13:

```
construct: warning: kernel 5.4.0 predates Landlock (5.13); the tool sandbox won't be available
```

It installs anyway. The binary runs, but sandboxed shell commands fail until the kernel is new enough. The runtime error says the same thing and points at `[sandbox] mode = "off"`; see [Troubleshooting](troubleshooting.md).

## Windows

Windows is not supported. The tool sandbox is Landlock on Linux and a Seatbelt profile on macOS, and construct has no equivalent boundary on Windows. There is no Windows build or installer target.
