---
id: peers
status: verified
surfaces: [tui]
depends: [crates/construct-tui/src/overlays/peers, crates/construct/src/cli/hub/tui.rs, crates/construct-hub/src/status.rs, crates/construct-hub/src/state.rs, crates/construct-hub/src/conn.rs, crates/construct-hub/src/remote.rs, crates/construct-hub/src/remote, crates/construct-hub/src/view, crates/construct-hub/src/model.rs, crates/construct-dev/tests/peer_tui.rs, crates/construct-dev/tests/peer_llm.rs]
verified_at: 9851a7b
verified_deps: 220dc2478aac824d
---
# Peers in the TUI

With `construct hub` running for the same home, the TUI shows the peer section at the top of the right-side ambient rail on wide terminals (120+ columns; see [Ambient right-side rail](./ambient-rail.md)): one row per peer with its state (`pending` with its SAS code, `online`, `working`, `away`, `stale`, `revoked`, or `expected` for an invite nobody used yet) and `?N` when the peer is waiting on N permission questions, a red `!N` when N of its wake lanes need a human (#418), then the model its calls use (its last path segment), in lavender with `(hub)` when the hub set it. A join waiting for approval opens a JOIN popup with the peer's name, its address, the code the peer prints, and a countdown; approving pins its key and nothing is typed on the peer. A peer's permission question opens a PEER popup that names the peer and says the question is about its own machine; the choices are pinned at the bottom and the selected one's full label says what it means for that peer ("Allow once on <peer>", "Always allow · saved to <peer>'s config"). `/peer <name> <prompt>` sends a prompt, `/peer <name>` opens a read-only view of its session over the transcript (tab steps through its wake lanes), `/peer <name> --lane [<id>]` lists or opens its wake lanes, `/peer <name> --model <selector>` switches the model its hub-proxied calls use (`--clear` goes back to its own; ADR 0078), `/peer` lists the peers. No hub, no tile; the first frame never waits on one.

## Sub-features

- `peers-tile` one row per peer with its state, code and open-question count.
- `peers-join` a pending join opens the JOIN popup; `a` approves (pins the key), `d` denies, esc puts it aside; it expires after five minutes.
- `peers-ask` a peer's permission question opens the PEER popup; `y` `s` `a` `n` answer with the peer's own options, and the hub refuses an answer whose question moved.
- `peers-prompt` `/peer <name> <prompt>` sends a prompt to a pinned peer.
- `peers-model` `/peer <name> --model <selector>` sets the hub's model override for that peer, kept in `hub/peers.json`; the tile marks it `(hub)`; `--model --clear` removes it, `--model` alone says which model it uses. While focused on an `llm = "hub"` peer, `/model` and `/models [query]` open a cyan `Model for <peer> (hub override)` picker (and `/model <selector>` / `/model --clear` set or clear that peer's hub override directly), leaving the hub's own model untouched. Focusing an `llm = "local"` peer shows an amber warning in the focused view instead of opening the picker or mutating the hub.
- `peers-attach` `/peer <name>` (or `ctrl+g` peer switcher) opens the focused peer view using the TUI's rich `Transcript` (markdown, collapsible tool calls, `ctrl+o` expand, `up`/`down`/`pgup`/`pgdn` scroll); the composer shifts to cyan (`⇄ <peer> ›`) and sends directly to that peer or wake lane; `esc` cancels a working peer (second `esc` returns to local) or closes when idle.
- `peers-switcher` `ctrl+g` opens the peer switcher modal listing `local`, every peer with state/badges/model, and nested wake lanes; typing filters, `enter` focuses, `esc` closes. `/peer <name>` also completes in the slash palette.
- `peers-lanes` a peer's wake lanes (sessions it started on its own): `!N` in the tile for lanes needing a human, a transcript line once when a lane's turn fails, tab/shift-tab in the attach view between the interactive session and each lane, `/peer <name> --lane [<id>]`; watching a failed lane clears its flag at the hub.
- `peers-grace` keys pressed in the first 450 ms after a popup appears are ignored.

## How to get to it (user POV)

- Run `construct hub` (and `construct hub pair` or `construct hub invite <id>`), start a peer, then open `construct` in the same home: the tile appears within a second.
- Press `ctrl+g` to switch between `local`, any peer, or any wake lane (or use `/peer <name>`). Inside focused peer mode, type directly to prompt that peer/lane, press `ctrl+o` to expand remote tool output, `tab`/`shift-tab` (with empty input) to step through wake lanes, and `esc` to cancel a working turn or return to local.
- Inside a popup: `up`/`down` and `enter`, or the letter keys; `esc` puts it aside (the tile keeps showing it; `/peer <name>` brings it back).

## Done when

- The tile shows `old-pc pending <code>` and the JOIN popup shows the same code the peer printed; approving leaves `old-pc` pinned in `hub/peers.json` and the tile reads `online`.
- After `/peer old-pc <prompt>`, a read outside the peer's sandbox opens the PEER popup naming `old-pc`, with `Always allow · saved to old-pc's config`; answering `y` lets the read run on the peer, with an `access` row `"decision":"once"` in the peer's journal.
- `/peer old-pc` shows the peer's transcript, ending with its model's reply.
- With a failed wake lane and one waiting for permission, the tile reads `old-pc online ?1 !2` with `!2` in red and the transcript says `wake lane <id> ended in error`; in the attach view tab shows `wake lane <id> · waiting ! (2/3)`, then `(3/3)`, shift-tab goes back; afterwards `hub sessions old-pc --json` lists 2 lanes and none needs attention, and the alert lane's read ran once on the peer.
- After `/peer old-pc --model small`, the tile reads `old-pc online small (hub)` in lavender and `hub/peers.json` has `"model": "small"` on old-pc's row.
- While focused on `hub-pc` (`llm = "hub"`), `/model` opens `Model for hub-pc (hub override)` in cyan/lavender; selecting `small` overrides only `hub-pc`'s calls, `/models fast` opens the pre-filtered peer picker, `/model --clear` reverts to `big`, and returning to local keeps `hub-model`; while focused on `local-pc` (`llm = "local"`), `/model` and `/models` warn in amber without opening the picker or changing the hub's model.

## Driving it

Preconditions:

- `setup.sh` starts a hub in the TUI's home with its pairing window open, and a peer `old-pc` with its own home, work dir and scripted model (read `{outside}/secret.txt`, then `peer finished`), waiting for approval; `teardown.sh` stops them. Recipe: `.agents/skills/verify-construct/recipes/peer-tile`.
- The peer recipes start with `resize 140 36` so the rail and its sections have room beside a focused peer view.
- For lanes, `setup.sh` joins `old-pc` by invite with two `[[wakes]]`, wakes `nightly` (its model call fails: an error lane) and then `alert` (its model reads `{outside}/log.txt`: a lane waiting for permission) before the TUI starts. Recipe: `.agents/skills/verify-construct/recipes/peer-lanes`.
- For focused peer model overrides, `setup.sh` starts a hub (`model = "hub-model"`, catalog `small`/`fast`) and joins `hub-pc` (`llm = "hub"`, `model = "big"`) and `local-pc` (`llm = "local"`). Recipe: `.agents/skills/verify-construct/recipes/peer-model`.

- **Join.** Drive: `wait "old-pc pending" 8000`, `wait "wants to join this hub"`, `sleep 600`, `snap --style join`, `expect-style "Approve · pins its key" fg=#9ece6a bg=#2c3048 bold`, `image {evidence}/join.png`, `type a`. Expect: `approved: its key is pinned`, then `old-pc online`.
- **Ask.** Drive: `type /peer old-pc read the secret`, `key enter`, `wait "about its own machine"`, `sleep 600`, `expect-style "Always allow · saved to old-pc's config" fg=#e0af68`, `image {evidence}/ask.png`, `type y`. Expect: `answered`, and the popup is gone.
- **Attach.** Drive: `type /peer old-pc`, `key enter`, `wait "peer finished"`, `image {evidence}/attach.png`, `key esc`. Expect: the view closes.
- **Model.** Drive: `type /peer old-pc --model small`, `key enter`, `wait "old-pc's model calls now go to small"`, `wait "small (hub)"`, `expect-style "small (hub)" fg=#bb9af7`, `image {evidence}/model.png`. Expect: the override in the tile.
- **Lanes.** Recipe `peer-lanes`. Drive: `wait "ended in error"`, `key esc` (puts the question aside), `expect-style "!2" fg=#f7768e bold`, `image {evidence}/tile.png`, `type /peer old-pc`, `wait "interactive · online (1/3)"`, `key esc` (the question comes back with the view), `key tab`, `wait "waiting ! (2/3)"`, `image {evidence}/alert-lane.png`, `key tab`, `wait "(3/3)"`, `image {evidence}/nightly-lane.png`, `key shift-tab`, `type /peer old-pc --lane`, then answer the question with `y`. Expect: `check.sh` prints `ok: 2 wake lanes at the hub, none needing attention after the TUI opened one and answered the other; the alert's read ran once`.
- **Focused model.** Recipe `peer-model`. Drive: `/peer hub-pc`, `/model`, `expect-style "Model for hub-pc" fg=#7dcfff bold`, `expect-style "(hub override)" fg=#bb9af7`, `image {evidence}/peer-model-picker.png`, pick `small`, `expect-style "small (hub)" fg=#bb9af7`, `image {evidence}/peer-model-applied.png`, prompt `hi one`, `/models fast`, pick `fast`, `/model --clear`, prompt `hi two`, `/peer local-pc`, `/model small`, `wait "hub model overrides only apply"`, `image {evidence}/peer-model-local-warn.png`, `/models`, `gone "search models"`, `key esc`, prompt `hi hub`. Expect: `check.sh` prints `ok: hub-pc used override small then reverted to big; local-pc rejected; hub kept hub-model`.
- **Second view.** The recipe's `check.sh`. Drive: `.agents/skills/verify-construct/scripts/drive.sh .agents/skills/verify-construct/recipes/peer-tile` (runs it after the drive). Expect: `ok: old-pc pinned; popup showed code <code>; peer read ran after an answer of once; model override small kept` — it reads `hub/peers.json`, the code from the peer's log, and the peer's journal.

## Gotchas

- Letters are sent with `type`, not `key`: `key a` is not a key name.
- The popup's border breathes between cyan and lavender, so `settle` never returns while it is open, and the badge's background changes from frame to frame; check its foreground only.
- `/peer <name>` brings back a question that was put aside, and the popup takes tab and esc first; put it aside again before stepping lanes. A notice said while the attach view is open lands under it: close the view before waiting for it.
- The tile is polled once a second, so a `wait` for a state change needs a budget above that.
- The join's countdown is the hub's (`APPROVAL_TTL_SECS`, five minutes); the recipe approves long before it.
