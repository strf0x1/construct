# Releasing construct

A release is a tag. Pushing `vX.Y.Z` runs `.github/workflows/release.yml`,
which ends in a **draft** GitHub Release. Nothing is public until you publish
the draft, and the installer only ever sees published releases.

## What gets built

| | |
| --- | --- |
| Platforms | Linux x86-64 glibc (`x86_64-unknown-linux-gnu`), built on Ubuntu 22.04, so it needs glibc 2.35 or newer; **static musl** for Linux x86-64 and arm64 (`x86_64/aarch64-unknown-linux-musl`, cross-built with zig), which run on any Linux kernel with no libc at all — rescue media, busybox initramfs, distros below the glibc floor; macOS Apple silicon (`aarch64-apple-darwin`) and Intel (`x86_64-apple-darwin`), both built on a `macos-15` runner |
| Compiler | Pinned by `RUSTUP_TOOLCHAIN` in the workflow, with the committed `Cargo.lock` (`--locked`) |
| Archive | `construct-<target>.tar.gz`: the binary, `LICENSE`, `README.md`, `VERSION`, `THIRD-PARTY-LICENSES.txt` |
| Bare peer | `construct-<target>-bare` for the two static musl targets: a raw binary (no archive) built `--no-default-features --features peer`, the source `construct build --target <triple>` fetches and stamps (#363, ADR 0073) |
| Checksums | `<archive>.sha256` per archive and `construct-<target>-bare.sha256` per bare binary, and `SHA256SUMS` for all of them |

Archive names carry no version, so
`https://github.com/strf0x1/construct/releases/latest/download/construct-x86_64-unknown-linux-gnu.tar.gz`
always points at the newest published build, and
`.../releases/download/vX.Y.Z/...` at a specific one.

`construct build` fetches the bare binary of its own version
(`.../releases/download/v<version>/construct-<target>-bare`, overridable with
`CONSTRUCT_RELEASE_URL`), checks it against the published `.sha256`, and caches
it under `$CONSTRUCT_HOME/cache/release/<version>/`. A version with no
published bare binary cannot be stamped for another target; `--from <path>`
stamps any local binary instead. On macOS the appended stamp breaks
`codesign --strict` (the binary still runs); no notarized stamped build is
offered (ADR 0073).

Windows is not offered: the tool sandbox is Landlock on Linux and Seatbelt on
macOS (ADR 0028), and there is nothing for Windows. Linux ARM64 ships as a
static musl build, smoke-tested on an arm64 runner (`ubuntu-24.04-arm`); the
static builds are also run in alpine and busybox containers, where there is
no glibc at all.

Static musl builds are self-sufficient for TLS on scratch and busybox images:
they bake Mozilla's roots in as *extra* roots (`webpki-root-certs`, #293), so
an HTTPS model call works with no certificate store on the host. A managed
host's enterprise or TLS-intercepting CA still works, because the platform
store (`rustls-native-certs`) is loaded too and merged with the baked roots —
never replaced. That extra bundle is why the static binaries are larger; the
glibc and macOS builds carry no baked roots.

`SSL_CERT_FILE` and `SSL_CERT_DIR` still override/extend the platform store,
and `CONSTRUCT_CA_FILE` (a PEM bundle or one DER certificate) adds roots on
any build without touching the system. A host with no store and neither knob
set fails with an actionable "no CA certificates found" message rather than
an opaque client-builder error. The release smoke runs the busybox image with
no bundle mounted, which proves the baked roots.

The Mac binaries are not code-signed or notarized. Downloaded with `curl`, as
the installer does, they carry no quarantine flag and run. Downloaded in a
browser, Gatekeeper blocks them; clear it with `xattr -d com.apple.quarantine
construct`. Signing is a later decision.

## Cutting a release

1. Set `version` under `[workspace.package]` in `Cargo.toml`, run
   `cargo check` so `Cargo.lock` follows, and merge that to `main`. The
   workflow refuses a tag that doesn't match this version.
2. Tag the merge commit and push the tag:

   ```sh
   git tag -a v0.1.0 -m "construct v0.1.0"
   git push origin v0.1.0
   ```

   A tag with a suffix (`v0.2.0-rc.1`) becomes a pre-release, which the
   installer's "latest" skips. The crate version must carry the same suffix.
3. Watch the run: `check` (the full `cargo xtask check`), `build` (five
   archives, plus a bare peer for each static musl target), `smoke` (the
   Linux glibc archive unpacked and run on clean Ubuntu, Debian, Fedora and
   Arch images, then installed by `site/install.sh` from a local release
   tree), `smoke-static` (the musl archives run on alpine and busybox, with
   the installer also run in alpine on x86-64 and arm64), `smoke-macos` (each
   Mac archive unpacked on a Mac runner, run, and checked to refuse a read
   outside its workspace), then `release`, which uploads everything to a
   draft.
4. Try the draft before anyone else can. Download the archive from the draft
   page, check it, and run it on a machine that isn't your dev box:

   ```sh
   sha256sum -c construct-x86_64-unknown-linux-gnu.tar.gz.sha256   # macOS: shasum -a 256 -c
   tar -xzf construct-x86_64-unknown-linux-gnu.tar.gz
   ./construct-x86_64-unknown-linux-gnu/construct --version
   ```

5. Edit the generated notes if they need it, then **Publish release**. From
   that moment `install.sh` installs it.

**Testers.** A pre-release (`v0.2.0-rc.1`) is skipped by the installer's
"latest", so people opt in with
`curl -fsSL https://construct.sprawlcommons.com/install.sh | sh -s -- --version v0.2.0-rc.1`.
Publish it as a pre-release first; promote it by publishing a tag without the
suffix.

A broken release: unpublish it (back to draft) or delete it, and the
installer falls back to the previous one. Fix forward with a new patch
version; don't move a tag that people may already have installed.

## The installer

`site/install.sh` is served at `https://construct.sprawlcommons.com/install.sh`
and is the only copy. It resolves one version, downloads that version's
archive and `.sha256`, verifies both and checks that the binary runs before it
replaces anything, and installs to `~/.local/bin`. No sudo, no profile edits,
no telemetry. Options:

```sh
curl -fsSL https://construct.sprawlcommons.com/install.sh | sh -s -- --version v0.1.0   # pin or roll back
curl -fsSL https://construct.sprawlcommons.com/install.sh | sh -s -- --dir ~/bin
```

Supported platforms: Linux x86-64 on glibc (`x86_64-unknown-linux-gnu`) or,
when `ldd` reports musl, the static musl build
(`x86_64-unknown-linux-musl`); Linux arm64 (`aarch64-unknown-linux-musl`,
static musl only); macOS arm64 and x86-64. The installer picks the target
itself, so plain `curl | sh` works on Alpine and other musl systems, and on
Linux arm64.

When you change it, run `shellcheck site/install.sh` and try it under `dash`
as well as `bash`: `curl | sh` is `dash` on Debian and Ubuntu. Then run
`scripts/test-install.sh DIR`, where `DIR` holds
`vTEST/construct-<target>.tar.gz` and its `.sha256`, copied or downloaded
from a real release. The script serves that tree on `127.0.0.1` and drives
the installer through the `CONSTRUCT_RELEASES_URL` test hook (which requires
an explicit `--version`); it checks that the binary installs and runs, that
no staging file is left behind, and that a corrupted archive is refused
with any existing install untouched. `release.yml` runs it in `smoke` and in
the alpine legs of `smoke-static`, so the musl and arm64 target selection is
exercised on the architectures that use it.

## The site

`site/` deploys as a Cloudflare Workers static-assets project named
`construct` (`wrangler.jsonc`), attached to `construct.sprawlcommons.com`.
`site/_headers` serves `install.sh` as plain text so "read the installer"
shows it in the browser instead of downloading it.

`site/` also carries the docs at `/docs/`, built from `docs-site/` with
Zensical. Run `scripts/build-docs.sh` before deploying whenever `docs-site/`
changes; it writes `site/docs/`, which is gitignored, so generated HTML is
never committed. The build's `site_url` includes the `/docs/` prefix, and the
Worker's default trailing-slash handling resolves the directory URLs.

It deploys by hand, not on push: after changing anything under `site/`, run
`npx wrangler deploy` from the repo root (logged in with `wrangler login`).
`wrangler.jsonc` declares the custom domain as a route, so Cloudflare manages
its DNS record and certificate, and turns off workers.dev, preview URLs and
Wrangler's usage metrics.
