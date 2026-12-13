---
id: developer-operations
status: built
surfaces: [cli]
depends: [crates/construct-deck/src/developer, crates/construct-deck/src/source.rs, crates/construct-dev/tests/deck_github.rs]
---
# Deck developer operations

In a Deck VM task with a repository (`DECK_GITHUB_URL`), the `developer` tool
provides controlled commit, push, and pull request operations through Deck's
GitHub gateway without exposing credentials inside the guest. Outside Deck,
`developer` is not registered and agents use ordinary `gh` through construct's
GitHub broker instead (ADR 0086).

## Sub-features

- `developer-operation-deck-gateway` in a Deck VM task with a repository (`DECK_GITHUB_URL`), `commit`, `push`, `pr_create`, `pr_update`, and `pr_review` go through Deck's GitHub gateway instead of host authentication, and in Deck mode (`DECK_MANAGED`) construct shows no panel of its own: Deck's gateway decides each write. `issue_create` is refused there.
- `developer-operation-deck-only` ordinary local sessions do not register `developer` and never show `developer` in `enable_tools`.

## How to get to it (user POV)

- Run inside a Deck VM task where `DECK_GITHUB_URL` is set.
- Ask construct to commit, push, open a draft pull request, check CI status, or mark a pull request ready for review.

## Done when

- Local sessions without `DECK_GITHUB_URL` do not expose `developer` in `enable_tools`.
- Deck sessions with `DECK_GITHUB_URL` send incremental bundles and valid contract 1.2.0 requests to Deck's gateway, and refuse `issue_create`.

## Driving it

Preconditions:

- Baseline build with `construct-dev`.

- **Deck gateway.** Drive: `cargo test -p construct-dev --test it deck_github::` (a stub of Deck's gateway; no TUI panel exists in Deck mode). Expect: an incremental bundle for the task branch, a draft pull request, checks read back, a rewrite reported as rebase-onto, and every request head valid against the contract 1.2.0 schemas.

## Gotchas

- `developer` is only registered when `DECK_GITHUB_URL` is set; local sessions use the `[github]` broker with ordinary `gh` instead.
- Outside `DECK_MANAGED`, a gateway write still asks construct's permission channel (and headless runs deny it).
