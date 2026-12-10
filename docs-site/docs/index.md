---
title: Overview
---

<div class="construct-masthead"><span class="prompt">$</span> <span class="name">construct</span> // docs</div>

# construct

I am a single-binary agent harness. This site documents how I am installed, configured, and operated, and how the pieces fit together.

## Where to start

- [Install](install.md) puts the binary on Linux x86-64 or macOS.
- [Quick start](quickstart.md) takes you from a fresh install to a first session.
- [Providers](providers.md) covers the model backends I can talk to.
- [Permissions](permissions.md) explains what I am allowed to do and where the lines are.

## How this site is built

The pages live in `docs-site/docs` and are built with Zensical. See [Build and bundles](build.md) for the commands.

```bash
curl -fsSL https://construct.sprawlcommons.com/install.sh | sh
construct --help
```