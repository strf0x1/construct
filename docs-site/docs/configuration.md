# Configuration reference

Generated from this binary's `Config` schema. `class` says what an agent edit to `config.toml` does: `applies` is written without asking, `asks` prompts with the diff, `refused` is never written. `default` is `Config::default()`; `current` is this process's value and the layer that set it.

## `api_key_secret`

- type: `String`
- default: `"OPENAI_API_KEY"`
- class: add applies; remove applies
- doc: Name of the secret holding the endpoint key (resolved through secretspec).
- current: `"OPENAI_API_KEY"` (default)

## `base_url`

- type: `String`
- default: `"https://openrouter.ai/api/v1"`
- class: add applies; remove applies
- doc: Any OpenAI-compatible endpoint, up to and including `/v1`.
- current: `"https://openrouter.ai/api/v1"` (default)

## `budget`

- type: `Budget`
- default: `{ ... }`
- class: table (set its keys individually)
- doc: A ceiling on this process's own model calls (`[budget]`, #418). Skipped when unset so an ordinary session's config hash stays unchanged.
- current: `{ ... }` (default)

## `budget.requests`

- type: `Option<u64>`
- default: —
- class: add applies; remove applies
- doc: Model calls started in the window.
- current: — (default)

## `budget.tokens`

- type: `Option<u64>`
- default: —
- class: add applies; remove applies
- doc: Prompt plus completion tokens, as the provider reported them.
- current: — (default)

## `budget.usd`

- type: `Option<f64>`
- default: —
- class: add applies; remove applies
- doc: US dollars, from the cost the provider reported; calls whose provider reports none count as nothing toward it.
- current: — (default)

## `budget.window`

- type: `String`
- default: `"1h"`
- class: add applies; remove applies
- doc: The sliding window (`"10m"`, `"1h"`, `"1d"`).
- current: `"1h"` (default)

## `compaction`

- type: `CompactionConfig`
- default: `{ ... }`
- class: table (set its keys individually)
- doc: History compaction policy (`[compaction]`).
- current: `{ ... }` (default)

## `compaction.age_rounds`

- type: `usize`
- default: `0`
- class: add applies; remove applies
- doc: Elide a result once it is this many rounds old, whatever the size. 0 turns it off: every age cut changes the cached prefix.
- current: `0` (default)

## `compaction.fork`

- type: `bool`
- default: `true`
- class: add applies; remove applies
- doc: Fork same-model warm summaries onto the live conversation's full prefix (tools + system + messages) so prefix-caching providers serve the history from cache (ADR 0089). Default `true`; set `false` to opt out and always use the cold plain summarizer.
- current: `true` (default)

## `compaction.keep_results`

- type: `usize`
- default: `2`
- class: add applies; remove applies
- doc: Most recent rounds (an assistant message and its tool results) whose results are never elided.
- current: `2` (default)

## `compaction.keep_rounds`

- type: `usize`
- default: `4`
- class: add applies; remove applies
- doc: Most recent rounds kept verbatim when older history is summarized.
- current: `4` (default)

## `compaction.model`

- type: `String`
- default: `""`
- class: add applies; remove applies
- doc: Model that writes summaries; empty means the run's model.
- current: `""` (default)

## `compaction.reasoning_effort`

- type: `Effort`
- default: `"none"`
- class: add applies; remove applies
- doc: How hard the summarizer thinks: `"none"` by default, since a thinking model can spend the whole summary limit reasoning (#452, ADR 0082).
- current: `"none"` (default)

## `compaction.target`

- type: `f32`
- default: `0.5`
- class: add applies; remove applies
- doc: What a cut must bring the estimate under.
- current: `0.5` (default)

## `compaction.threshold`

- type: `f32`
- default: `0.699999988079071`
- class: add applies; remove applies
- doc: Estimated prompt size, as a fraction of the budget, that triggers a cut.
- current: `0.699999988079071` (default)

## `context`

- type: `ContextConfig`
- default: `{ ... }`
- class: table (set its keys individually)
- doc: Which context strategy owns the message list (`[context]`).
- current: `{ ... }` (default)

## `context.optchat`

- type: `OptchatConfig`
- default: `{ ... }`
- class: table (set its keys individually)
- doc: The `optchat` strategy's own settings (ADR 0043).
- current: `{ ... }` (default)

## `context.optchat.concurrency`

- type: `usize`
- default: `8`
- class: add applies; remove applies
- doc: How many summarization calls run at once.
- current: `8` (default)

## `context.optchat.high`

- type: `u64`
- default: `128000`
- class: add applies; remove applies
- doc: The view's size ceiling, in bytes.
- current: `128000` (default)

## `context.optchat.model`

- type: `String`
- default: `""`
- class: add applies; remove applies
- doc: The summary model.
- current: `""` (default)

## `context.strategy`

- type: `String`
- default: `"compact"`
- class: add applies; remove applies
- doc: The strategy's name; unknown names fail when the agent is built.
- current: `"compact"` (default)

## `context_window`

- type: `u32`
- default: `131072`
- class: add applies; remove applies
- doc: Tokens the model can take; compaction plans against this less the output reserve.
- current: `131072` (default)

## `deck`

- type: `Option<DeckConfig>`
- default: —
- class: table (set its keys individually)
- doc: Deck's boundary status endpoint, set by the VM runtime (`DECK_BOUNDARY_URL`). Absent outside a Deck task, which keeps the boundary tools out of the catalog; skipped when absent so an ordinary session's config hash does not change.
- current: — (default)

## `deck.boundary_url`

- type: `String`
- default: —
- class: add refused; remove refused
- doc: Deck boundary status endpoint base URL.
- current: — (—)

## `github`

- type: `GithubConfig`
- default: `{}`
- class: table (set its keys individually)
- doc: Host-side GitHub CLI broker and token scoping (#496, ADR 0086). Skipped when default so an ordinary session's config hash stays unchanged.
- current: `{}` (default)

## `github.allow`

- type: `Vec<String>`
- default: `[]`
- class: add asks; remove applies
- doc: Persistent write grants (e.g. `"gh:write:owner/repo"`, `"pr_create"`), appended automatically when the user picks `Always`.
- current: `[]` (default)

## `github.mode`

- type: `GithubMode`
- default: `"broker"`
- class: add asks; remove asks
- doc: How sandboxed shell commands reach GitHub credentials (`broker`, `read-only`, `direct`, `off`).
- current: `"broker"` (default)

## `github.repos`

- type: `Vec<String>`
- default: `[]`
- class: add asks; remove applies
- doc: Allowed `owner/repo` entries (case-insensitive). Empty snapshots this checkout's GitHub remotes at session start; `"*"` allows any repository.
- current: `[]` (default)

## `github.token`

- type: `GithubToken`
- default: `"gh"`
- class: add asks; remove asks
- doc: Where the host broker (or `direct` mode) obtains a GitHub token.
- current: `"gh"` (default)

## `github_gateway`

- type: `Option<String>`
- default: —
- class: add refused; remove refused
- doc: Deck's GitHub gateway (`DECK_GITHUB_URL`); see `config/deck.rs`.
- current: — (default)

## `headers`

- type: `BTreeMap<String, String>`
- default: `{}`
- class: table (set its keys individually)
- doc: Extra headers sent with every model request.
- current: `{}` (default)

## `hub`

- type: `HubConfig`
- default: `{ ... }`
- class: table (set its keys individually)
- doc: What a running `construct hub` applies to its peers (`[hub]`, #418).
- current: `{ ... }` (default)

## `hub.budget`

- type: `Budget`
- default: `{ ... }`
- class: table (set its keys individually)
- doc: Every peer's ceiling, unless it has its own.
- current: `{ ... }` (default)

## `hub.budget.requests`

- type: `Option<u64>`
- default: —
- class: add refused; remove refused
- doc: Model calls started in the window.
- current: — (default)

## `hub.budget.tokens`

- type: `Option<u64>`
- default: —
- class: add refused; remove refused
- doc: Prompt plus completion tokens, as the provider reported them.
- current: — (default)

## `hub.budget.usd`

- type: `Option<f64>`
- default: —
- class: add refused; remove refused
- doc: US dollars, from the cost the provider reported; calls whose provider reports none count as nothing toward it.
- current: — (default)

## `hub.budget.window`

- type: `String`
- default: `"1h"`
- class: add refused; remove refused
- doc: The sliding window (`"10m"`, `"1h"`, `"1d"`).
- current: `"1h"` (default)

## `hub.budgets`

- type: `BTreeMap<String, Budget>`
- default: `{}`
- class: table (set its keys individually)
- doc: One peer's ceiling by id, in place of `budget`.
- current: `{}` (default)

## `hub.budgets.*.requests`

- type: `Option<u64>`
- default: —
- class: add refused; remove refused
- doc: Model calls started in the window.
- current: — (per entry)

## `hub.budgets.*.tokens`

- type: `Option<u64>`
- default: —
- class: add refused; remove refused
- doc: Prompt plus completion tokens, as the provider reported them.
- current: — (per entry)

## `hub.budgets.*.usd`

- type: `Option<f64>`
- default: —
- class: add refused; remove refused
- doc: US dollars, from the cost the provider reported; calls whose provider reports none count as nothing toward it.
- current: — (per entry)

## `hub.budgets.*.window`

- type: `String`
- default: `"1h"`
- class: add refused; remove refused
- doc: The sliding window (`"10m"`, `"1h"`, `"1d"`).
- current: — (per entry)

## `hub.webhooks`

- type: `BTreeMap<String, Webhook>`
- default: `{}`
- class: table (set its keys individually)
- doc: Routes by name: `POST /hooks/<name>`.
- current: `{}` (default)

## `hub.webhooks.*.auth`

- type: `String`
- default: `"hmac-sha256"`
- class: add refused; remove refused
- doc: `"hmac-sha256"` (a signature of the body, as GitHub sends) or `"bearer"` (`Authorization: Bearer <secret>`).
- current: — (per entry)

## `hub.webhooks.*.max_body`

- type: `usize`
- default: `65536`
- class: add refused; remove refused
- doc: The largest body accepted, in bytes.
- current: — (per entry)

## `hub.webhooks.*.offline`

- type: `String`
- default: `"reject"`
- class: add refused; remove refused
- doc: With the peer offline: `"reject"` answers `503`, `"queue"` holds the webhook (at most 32 per peer) until the peer is back or `queue_ttl` ends.
- current: — (per entry)

## `hub.webhooks.*.peer`

- type: `String`
- default: `""`
- class: add refused; remove refused
- doc: The peer it is relayed to.
- current: — (per entry)

## `hub.webhooks.*.queue_ttl`

- type: `String`
- default: `"15m"`
- class: add refused; remove refused
- doc: How long a queued webhook is kept while its peer is offline.
- current: — (per entry)

## `hub.webhooks.*.rate`

- type: `u64`
- default: `60`
- class: add refused; remove refused
- doc: Requests accepted per minute; more are answered `429`.
- current: — (per entry)

## `hub.webhooks.*.secret`

- type: `String`
- default: `""`
- class: add refused; remove refused
- doc: The name of the secret (an env var or keyring entry), not its value.
- current: — (per entry)

## `hub.webhooks.*.signature_header`

- type: `String`
- default: `"x-hub-signature-256"`
- class: add refused; remove refused
- doc: The header an HMAC signature comes in (`sha256=<hex>`, or bare hex).
- current: — (per entry)

## `hub.webhooks.*.wake`

- type: `String`
- default: `""`
- class: add refused; remove refused
- doc: That peer's `[[wakes]]` trigger (`kind = "webhook"`).
- current: — (per entry)

## `hub.webhooks_listen`

- type: `Option<String>`
- default: —
- class: add refused; remove refused
- doc: Where to accept webhooks (`host:port`). Unset, the hub opens no HTTP port at all.
- current: — (default)

## `jev`

- type: `JevConfig`
- default: `{ ... }`
- class: table (set its keys individually)
- doc: TypeSafe Jev classifier and learning settings (`[jev]`).
- current: `{ ... }` (default)

## `jev.mode`

- type: `String`
- default: `"auto"`
- class: add applies; remove applies
- doc: "auto" asks Jev when TYPESAFE_API_KEY resolves; "off" never does, and the learning pass uses its local heuristics.
- current: `"auto"` (default)

## `jev.model`

- type: `String`
- default: `"jev-latest"`
- class: add applies; remove applies
- doc: Jev model id; empty leaves the service default.
- current: `"jev-latest"` (default)

## `jev.url`

- type: `String`
- default: `"https://api.typesafe.ai/v1/systemone"`
- class: add asks; remove asks
- doc: TypeSafe Jev endpoint base URL.
- current: `"https://api.typesafe.ai/v1/systemone"` (default)

## `jobs`

- type: `JobsConfig`
- default: `{ ... }`
- class: table (set its keys individually)
- doc: Background job limits (`[jobs]`).
- current: `{ ... }` (default)

## `jobs.limit`

- type: `usize`
- default: `4`
- class: add applies; remove applies
- doc: Background commands running at once.
- current: `4` (default)

## `learn`

- type: `LearnConfig`
- default: `{ ... }`
- class: table (set its keys individually)
- doc: Background learning pass settings (`[learn]`).
- current: `{ ... }` (default)

## `learn.curator_every_days`

- type: `u32`
- default: `7`
- class: add applies; remove applies
- doc: Days between curator passes over agent-written skills.
- current: `7` (default)

## `learn.enabled`

- type: `bool`
- default: `true`
- class: add applies; remove applies
- doc: Whether the background learning pass runs at all.
- current: `true` (default)

## `learn.memory_every_turns`

- type: `u32`
- default: `6`
- class: add applies; remove applies
- doc: Review memory after this many user turns.
- current: `6` (default)

## `learn.model`

- type: `String`
- default: `""`
- class: add applies; remove applies
- doc: Model for the learning pass; empty means the main model.
- current: `""` (default)

## `learn.script_tools`

- type: `bool`
- default: `false`
- class: add applies; remove applies
- doc: Let the learner propose project JS tool scripts for repeated multi-call sequences (#186). Off until a bench proves it pays; skipped when false so an ordinary config hash stays unchanged.
- current: `false` (default)

## `learn.skill_every_tool_calls`

- type: `u32`
- default: `10`
- class: add applies; remove applies
- doc: Review skills after this many tool calls.
- current: `10` (default)

## `learn.strategy`

- type: `String`
- default: `"hybrid"`
- class: add applies; remove applies
- doc: How a session becomes something the next one can use. "hybrid" (the default, ADR 0022): facts and conventions as playbook bullets, procedures as project skills with a pointer bullet. "scripts" runs only learned-script proposals (with `script_tools`). The others stay as bench arms: "skills" (the gate, ledger and recurrence-gated skills), "corrections", "playbook", "workflow": the constants above.
- current: `"hybrid"` (default)

## `llm`

- type: `Llm`
- default: `"local"`
- class: add refused; remove refused
- doc: Where a peer's model calls go: `local` or `hub` (`config/llm.rs`).
- current: `"local"` (default)

## `max_repeats`

- type: `u32`
- default: `5`
- class: add applies; remove applies
- doc: Identical tool-call rounds in a row before the model is told it is looping; one more ends the turn. 0 turns the guard off.
- current: `5` (default)

## `max_steps`

- type: `u32`
- default: `400`
- class: add applies; remove applies
- doc: Tool-call rounds per user turn before the agent must stop.
- current: `400` (default)

## `max_tokens`

- type: `Option<u32>`
- default: —
- class: add applies; remove applies
- doc: Output cap per request; unset lets the model entry or provider default decide.
- current: — (default)

## `mcp`

- type: `BTreeMap<String, McpServer>`
- default: `{}`
- class: table (set its keys individually)
- doc: MCP servers (stdio via `command` or remote HTTP via `url`), keyed by server name (`[mcp.<name>]`).
- current: `{}` (default)

## `mcp.*.allow_read`

- type: `Vec<String>`
- default: `[]`
- class: add asks; remove applies
- doc: Extra paths this server may read (`~/` expands), on top of [sandbox].
- current: — (per entry)

## `mcp.*.allow_write`

- type: `Vec<String>`
- default: `[]`
- class: add asks; remove applies
- doc: Extra paths this server may read and write.
- current: — (per entry)

## `mcp.*.args`

- type: `Vec<String>`
- default: `[]`
- class: add asks; remove applies
- doc: Arguments passed to `command`.
- current: — (per entry)

## `mcp.*.bearer_secret`

- type: `Option<String>`
- default: —
- class: add asks; remove applies
- doc: Secret name resolved like construct's own (environment, then keyring) and sent as `Authorization: Bearer <value>` to a remote `url` server.
- current: — (per entry)

## `mcp.*.command`

- type: `String`
- default: `""`
- class: add asks; remove applies
- doc: Program to start for a stdio server (found on `PATH` inside the sandbox). Mutually exclusive with `url`.
- current: — (per entry)

## `mcp.*.description`

- type: `String`
- default: `""`
- class: add asks; remove applies
- doc: One line on what the server is for; the model reads it in `enable_tools`.
- current: — (per entry)

## `mcp.*.env`

- type: `BTreeMap<String, String>`
- default: `{}`
- class: add asks; remove applies
- doc: Literal variables set for a stdio server.
- current: — (per entry)

## `mcp.*.headers`

- type: `BTreeMap<String, String>`
- default: `{}`
- class: add asks; remove applies
- doc: Extra HTTP headers sent to a remote `url` server. Values are hidden from the model; prefer `bearer_secret` for tokens.
- current: — (per entry)

## `mcp.*.network`

- type: `bool`
- default: `true`
- class: add asks; remove applies
- doc: TCP connect and bind. On by default: most servers are API clients.
- current: — (per entry)

## `mcp.*.oauth`

- type: `Option<McpOAuth>`
- default: —
- class: add asks; remove applies
- doc: OAuth 2.1 / PKCE authentication for a remote `url` server (mutually exclusive with `bearer_secret`).
- current: — (per entry)

## `mcp.*.oauth.client_id`

- type: `Option<String>`
- default: —
- class: add asks; remove applies
- doc: Pre-registered OAuth client ID; when omitted, Dynamic Client Registration (RFC 7591) is attempted.
- current: — (per entry)

## `mcp.*.oauth.issuer`

- type: `Option<String>`
- default: —
- class: add asks; remove applies
- doc: Optional authorization server issuer URL override (otherwise discovered via RFC 9728 / RFC 8414).
- current: — (per entry)

## `mcp.*.oauth.redirect_port`

- type: `Option<u16>`
- default: —
- class: add asks; remove applies
- doc: Optional fixed loopback callback port on `127.0.0.1` (default: ephemeral OS-assigned port).
- current: — (per entry)

## `mcp.*.oauth.scopes`

- type: `Vec<String>`
- default: `[]`
- class: add asks; remove applies
- doc: OAuth scopes requested during authorization.
- current: — (per entry)

## `mcp.*.oauth.secret`

- type: `Option<String>`
- default: —
- class: add asks; remove applies
- doc: Secret name storing the OAuth token bundle in the keyring or environment (defaults to `MCP_OAUTH_<SERVER>`).
- current: — (per entry)

## `mcp.*.secrets`

- type: `Vec<String>`
- default: `[]`
- class: add asks; remove applies
- doc: Secret names resolved like construct's own (environment, then the keyring) and passed to this server only. No other credential reaches it.
- current: — (per entry)

## `mcp.*.timeout`

- type: `u64`
- default: `300`
- class: add asks; remove applies
- doc: Seconds a tool call may go without a response or a progress notification before it is cancelled.
- current: — (per entry)

## `mcp.*.url`

- type: `String`
- default: `""`
- class: add asks; remove applies
- doc: Remote MCP endpoint URL (`http://` or `https://`) for Streamable HTTP (with legacy HTTP+SSE fallback). Mutually exclusive with `command`.
- current: — (per entry)

## `memory`

- type: `MemoryConfig`
- default: `{ ... }`
- class: table (set its keys individually)
- doc: Durable memory limits (`[memory]`).
- current: `{ ... }` (default)

## `memory.memory_chars`

- type: `usize`
- default: `2200`
- class: add applies; remove applies
- doc: Characters of machine memory kept in the prompt.
- current: `2200` (default)

## `memory.project_chars`

- type: `usize`
- default: `1500`
- class: add applies; remove applies
- doc: Cap on the current repo's notes (`$CONSTRUCT_HOME/projects/<id>/NOTES.md`).
- current: `1500` (default)

## `memory.user_chars`

- type: `usize`
- default: `1375`
- class: add applies; remove applies
- doc: Characters of user memory kept in the prompt.
- current: `1375` (default)

## `model`

- type: `String`
- default: `"openrouter/free"`
- class: add applies; remove applies
- doc: Model id selected in `config.toml`: a bare id or a `provider/id` selector.
- current: `"openrouter/free"` (default)

## `models`

- type: `BTreeMap<String, crate::models::ModelEntry>`
- default: `{}`
- class: table (set its keys individually)
- doc: The model catalog (`models.rs`): what an id means here. The top-level `context_window`, `max_tokens`, endpoint and provider are the defaults for an id with no entry.
- current: `{}` (default)

## `models.*.aliases`

- type: `Vec<String>`
- default: `[]`
- class: add applies; remove applies
- doc: Other ids the model answers to, as the server's `/models` `aliases` field states them. They are searched and shown beside the model, never listed as rows of their own.
- current: — (per entry)

## `models.*.api_key_secret`

- type: `String`
- default: `""`
- class: add applies; remove applies
- doc: The secret holding this model's endpoint key.
- current: — (per entry)

## `models.*.base_url`

- type: `String`
- default: `""`
- class: add applies; remove applies
- doc: A different endpoint for this model. It takes its own key and none of the defaults' credentials: the extra `headers` stay behind, and without `api_key_secret` the endpoint gets no key (a local server).
- current: — (per entry)

## `models.*.cache`

- type: `Option<CacheMode>`
- default: —
- class: add applies; remove applies
- doc: Prompt-cache breakpoint mode override for this model's endpoint.
- current: — (per entry)

## `models.*.context_window`

- type: `Option<u32>`
- default: —
- class: add applies; remove applies
- doc: Tokens the model can take; compaction and the `ctx` meter plan against it. Absent means the top-level `context_window`.
- current: — (per entry)

## `models.*.description`

- type: `String`
- default: `""`
- class: add applies; remove applies
- doc: A longer note, shown beside the list.
- current: — (per entry)

## `models.*.dialect`

- type: `Option<Dialect>`
- default: —
- class: add applies; remove applies
- doc: Request dialect override for this model's endpoint.
- current: — (per entry)

## `models.*.extra_body`

- type: `BTreeMap<String, serde_json::Value>`
- default: `{}`
- class: add applies; remove applies
- doc: Extra request body fields for this model, merged into the provider's: a table adds to the table of the same name, any other value replaces it.
- current: — (per entry)

## `models.*.label`

- type: `String`
- default: `""`
- class: add applies; remove applies
- doc: One line for the picker: `"Haiku 5.5 — fast recon"`.
- current: — (per entry)

## `models.*.max_tokens`

- type: `Option<u32>`
- default: —
- class: add applies; remove applies
- doc: Output cap per request. Absent means the top-level `max_tokens`.
- current: — (per entry)

## `models.*.min_p`

- type: `Option<f32>`
- default: —
- class: add applies; remove applies
- doc: Minimum-p sampling override for this model.
- current: — (per entry)

## `models.*.prefilled_think`

- type: `Option<bool>`
- default: —
- class: add applies; remove applies
- doc: Whether this model's template pre-fills an inline thinking marker.
- current: — (per entry)

## `models.*.presence_penalty`

- type: `Option<f32>`
- default: —
- class: add applies; remove applies
- doc: Presence-penalty override for this model.
- current: — (per entry)

## `models.*.pricing`

- type: `Option<Pricing>`
- default: —
- class: add applies; remove applies
- doc: Used for the cost figure when the provider reports none.
- current: — (per entry)

## `models.*.pricing.completion`

- type: `f64`
- default: —
- class: add applies; remove applies
- doc: US dollars per million completion tokens.
- current: — (per entry)

## `models.*.pricing.prompt`

- type: `f64`
- default: —
- class: add applies; remove applies
- doc: US dollars per million prompt tokens.
- current: — (per entry)

## `models.*.reasoning`

- type: `Option<Reasoning>`
- default: —
- class: add applies; remove applies
- doc: Overrides how this model's reasoning is sent back.
- current: — (per entry)

## `models.*.reasoning_effort`

- type: `Option<Effort>`
- default: —
- class: add applies; remove applies
- doc: Overrides how hard this model thinks on the main loop (ADR 0082).
- current: — (per entry)

## `models.*.salvage_tool_calls`

- type: `Option<bool>`
- default: —
- class: add applies; remove applies
- doc: Whether to salvage tool calls the server fails to parse for this model.
- current: — (per entry)

## `models.*.tags`

- type: `Vec<String>`
- default: `[]`
- class: add applies; remove applies
- doc: Short facts (`"reasoning"`, `"vision"`), shown as chips and searched.
- current: — (per entry)

## `models.*.temperature`

- type: `Option<f32>`
- default: —
- class: add applies; remove applies
- doc: Sampling temperature. Absent means the top-level `temperature`.
- current: — (per entry)

## `models.*.template_thinking`

- type: `Option<bool>`
- default: —
- class: add applies; remove applies
- doc: Whether an effort also sets this model's chat-template thinking switch.
- current: — (per entry)

## `models.*.top_p`

- type: `Option<f32>`
- default: —
- class: add applies; remove applies
- doc: Top-p sampling override for this model.
- current: — (per entry)

## `permissions`

- type: `PermissionsConfig`
- default: `{}`
- class: table (set its keys individually)
- doc: Permission mode and deterministic allow/ask/deny rules (#451). Skipped when default so an ordinary session's config hash stays unchanged.
- current: `{}` (default)

## `permissions.allow`

- type: `Vec<String>`
- default: `[]`
- class: add asks; remove applies
- doc: Explicit auto-allow rules (`read:<glob>`, `write:<glob>`, `path:<glob>`, `shell:<glob>`, `op:<name>`). Never overrides protected roots or secret files.
- current: `[]` (default)

## `permissions.ask`

- type: `Vec<String>`
- default: `[]`
- class: add applies; remove asks
- doc: Explicit always-ask rules (override `auto` mode and `allow` rules).
- current: `[]` (default)

## `permissions.classifier`

- type: `ClassifierMode`
- default: `"off"`
- class: add asks; remove asks
- doc: Tier 2 Jev classifier mode (`off` | `shadow` | `enforce`), default `off`.
- current: `"off"` (default)

## `permissions.classifier_max_denials`

- type: `usize`
- default: `0`
- class: add asks; remove asks
- doc: Max classifier denials in one turn before escalating to the user (0 = default 3).
- current: `0` (default)

## `permissions.deny`

- type: `Vec<String>`
- default: `[]`
- class: add applies; remove asks
- doc: Explicit hard-deny rules (beat `ask`, `allow`, and `auto` mode).
- current: `[]` (default)

## `permissions.mode`

- type: `PermissionMode`
- default: `"default"`
- class: add asks; remove asks
- doc: Default permission mode for sessions (`default`, `auto`, `strict`).
- current: `"default"` (default)

## `provider`

- type: `ProviderConfig`
- default: `{ ... }`
- class: table (set its keys individually)
- doc: Wire-shaping knobs for the top-level endpoint (`[provider]`).
- current: `{ ... }` (default)

## `provider.cache`

- type: `CacheMode`
- default: `"auto"`
- class: add applies; remove applies
- doc: Prompt-cache breakpoint mode: `auto` or `off`.
- current: `"auto"` (default)

## `provider.dialect`

- type: `Dialect`
- default: `"auto"`
- class: add applies; remove applies
- doc: Request dialect: `auto`, `openai` or `openrouter`.
- current: `"auto"` (default)

## `provider.extra_body`

- type: `BTreeMap<String, serde_json::Value>`
- default: `{}`
- class: table (set its keys individually)
- doc: Extra top-level request body fields (e.g. `chat_template_kwargs`, `repeat_penalty`). Cannot overwrite `model`, `messages`, or `stream`.
- current: `{}` (default)

## `provider.first_byte_timeout`

- type: `Option<u64>`
- default: —
- class: add applies; remove applies
- doc: Seconds to wait for the response and its first bytes. A local server can read a long prompt this long in silence. Default 600.
- current: — (default)

## `provider.idle_timeout`

- type: `Option<u64>`
- default: —
- class: add applies; remove applies
- doc: Seconds the stream may go silent once the model has started sending; then the call fails rather than hang the turn. Default 120.
- current: — (default)

## `provider.min_p`

- type: `Option<f32>`
- default: —
- class: add applies; remove applies
- doc: Minimum probability sampling floor forwarded when set.
- current: — (default)

## `provider.prefilled_think`

- type: `bool`
- default: `false`
- class: add applies; remove applies
- doc: The server pre-fills an inline `<think>` and sends the closing marker in content. Route the leading content to reasoning unless thinking is off.
- current: `false` (default)

## `provider.presence_penalty`

- type: `Option<f32>`
- default: —
- class: add applies; remove applies
- doc: Presence penalty forwarded when set.
- current: — (default)

## `provider.prompt_cache_key`

- type: `Option<bool>`
- default: —
- class: add applies; remove applies
- doc: Send a session-stable `prompt_cache_key` for KV-cache routing (e.g. OpenAI / vLLM / SGLang). Default false so unknown servers stay clean.
- current: — (default)

## `provider.reasoning`

- type: `Reasoning`
- default: `"echo"`
- class: add applies; remove applies
- doc: How reasoning is sent back to the provider: `echo`, `current_turn` or `drop`.
- current: `"echo"` (default)

## `provider.reasoning_effort`

- type: `Effort`
- default: `"default"`
- class: add applies; remove applies
- doc: How hard a reasoning model thinks on the main loop (ADR 0082).
- current: `"default"` (default)

## `provider.reasoning_max_bytes`

- type: `Option<usize>`
- default: —
- class: add applies; remove applies
- doc: Cap echoed reasoning bytes per assistant message; messages above the cap omit reasoning so runaway thinking does not bloat later turns.
- current: — (default)

## `provider.salvage_tool_calls`

- type: `bool`
- default: `false`
- class: add applies; remove applies
- doc: Opt-in salvage of XML/prose tool calls when a local server fails to parse them into structured `tool_calls`. Default false.
- current: `false` (default)

## `provider.stream_usage`

- type: `Option<bool>`
- default: —
- class: add applies; remove applies
- doc: Whether to include `stream_options.include_usage` (default true).
- current: — (default)

## `provider.template_thinking`

- type: `bool`
- default: `false`
- class: add applies; remove applies
- doc: The server switches thinking in its chat template (`chat_template_kwargs.enable_thinking`), as vLLM, SGLang, llama.cpp and tensorfold do, so an effort also sets that switch (ADR 0082).
- current: `false` (default)

## `provider.top_p`

- type: `Option<f32>`
- default: —
- class: add applies; remove applies
- doc: Optional sampling parameters forwarded when configured.
- current: — (default)

## `providers`

- type: `BTreeMap<String, crate::providers::Provider>`
- default: `{}`
- class: table (set its keys individually)
- doc: Named endpoints besides the top-level one (`providers.rs`, ADR 0027).
- current: `{}` (default)

## `providers.*.api_key_secret`

- type: `Option<String>`
- default: —
- class: add applies; remove applies
- doc: The secret holding the key. Absent: the preset's, none for a local address (loopback, LAN, tailnet), else `<NAME>_API_KEY`. `""` means keyless.
- current: — (per entry)

## `providers.*.base_url`

- type: `String`
- default: `""`
- class: add applies; remove applies
- doc: Up to and including `/v1`. A preset knows its own.
- current: — (per entry)

## `providers.*.cache`

- type: `Option<CacheMode>`
- default: —
- class: add applies; remove applies
- doc: Overrides the endpoint's prompt-cache breakpoint mode.
- current: — (per entry)

## `providers.*.context_window`

- type: `Option<u32>`
- default: —
- class: add applies; remove applies
- doc: Defaults for this provider's models, under any model entry. A `context_window` here wins over a discovered one.
- current: — (per entry)

## `providers.*.dialect`

- type: `Option<Dialect>`
- default: —
- class: add applies; remove applies
- doc: Overrides the endpoint's request dialect.
- current: — (per entry)

## `providers.*.discover`

- type: `Discover`
- default: `"openai"`
- class: add applies; remove applies
- doc: How to learn its models and their windows; `off` asks nothing.
- current: — (per entry)

## `providers.*.extra_body`

- type: `BTreeMap<String, serde_json::Value>`
- default: `{}`
- class: add applies; remove applies
- doc: Extra top-level request body fields sent to this provider.
- current: — (per entry)

## `providers.*.first_byte_timeout`

- type: `Option<u64>`
- default: —
- class: add applies; remove applies
- doc: Seconds to wait for the response and its first bytes.
- current: — (per entry)

## `providers.*.headers`

- type: `BTreeMap<String, String>`
- default: `{}`
- class: add applies; remove applies
- doc: Extra headers sent to this provider's endpoint.
- current: — (per entry)

## `providers.*.idle_timeout`

- type: `Option<u64>`
- default: —
- class: add applies; remove applies
- doc: Seconds the stream may go silent after starting before the call fails.
- current: — (per entry)

## `providers.*.max_tokens`

- type: `Option<u32>`
- default: —
- class: add applies; remove applies
- doc: Default output cap for this provider's models.
- current: — (per entry)

## `providers.*.min_p`

- type: `Option<f32>`
- default: —
- class: add applies; remove applies
- doc: Minimum-p sampling override.
- current: — (per entry)

## `providers.*.models`

- type: `BTreeMap<String, ModelEntry>`
- default: `{}`
- class: add applies; remove applies
- doc: This provider's catalog. An entry here is served by the provider, so it names no `base_url` or `api_key_secret` of its own.
- current: — (per entry)

## `providers.*.models.*.aliases`

- type: `Vec<String>`
- default: `[]`
- class: add applies; remove applies
- doc: Other ids the model answers to, as the server's `/models` `aliases` field states them. They are searched and shown beside the model, never listed as rows of their own.
- current: — (per entry)

## `providers.*.models.*.api_key_secret`

- type: `String`
- default: `""`
- class: add applies; remove applies
- doc: The secret holding this model's endpoint key.
- current: — (per entry)

## `providers.*.models.*.base_url`

- type: `String`
- default: `""`
- class: add applies; remove applies
- doc: A different endpoint for this model. It takes its own key and none of the defaults' credentials: the extra `headers` stay behind, and without `api_key_secret` the endpoint gets no key (a local server).
- current: — (per entry)

## `providers.*.models.*.cache`

- type: `Option<CacheMode>`
- default: —
- class: add applies; remove applies
- doc: Prompt-cache breakpoint mode override for this model's endpoint.
- current: — (per entry)

## `providers.*.models.*.context_window`

- type: `Option<u32>`
- default: —
- class: add applies; remove applies
- doc: Tokens the model can take; compaction and the `ctx` meter plan against it. Absent means the top-level `context_window`.
- current: — (per entry)

## `providers.*.models.*.description`

- type: `String`
- default: `""`
- class: add applies; remove applies
- doc: A longer note, shown beside the list.
- current: — (per entry)

## `providers.*.models.*.dialect`

- type: `Option<Dialect>`
- default: —
- class: add applies; remove applies
- doc: Request dialect override for this model's endpoint.
- current: — (per entry)

## `providers.*.models.*.extra_body`

- type: `BTreeMap<String, serde_json::Value>`
- default: `{}`
- class: add applies; remove applies
- doc: Extra request body fields for this model, merged into the provider's: a table adds to the table of the same name, any other value replaces it.
- current: — (per entry)

## `providers.*.models.*.label`

- type: `String`
- default: `""`
- class: add applies; remove applies
- doc: One line for the picker: `"Haiku 5.5 — fast recon"`.
- current: — (per entry)

## `providers.*.models.*.max_tokens`

- type: `Option<u32>`
- default: —
- class: add applies; remove applies
- doc: Output cap per request. Absent means the top-level `max_tokens`.
- current: — (per entry)

## `providers.*.models.*.min_p`

- type: `Option<f32>`
- default: —
- class: add applies; remove applies
- doc: Minimum-p sampling override for this model.
- current: — (per entry)

## `providers.*.models.*.prefilled_think`

- type: `Option<bool>`
- default: —
- class: add applies; remove applies
- doc: Whether this model's template pre-fills an inline thinking marker.
- current: — (per entry)

## `providers.*.models.*.presence_penalty`

- type: `Option<f32>`
- default: —
- class: add applies; remove applies
- doc: Presence-penalty override for this model.
- current: — (per entry)

## `providers.*.models.*.pricing`

- type: `Option<Pricing>`
- default: —
- class: add applies; remove applies
- doc: Used for the cost figure when the provider reports none.
- current: — (per entry)

## `providers.*.models.*.pricing.completion`

- type: `f64`
- default: —
- class: add applies; remove applies
- doc: US dollars per million completion tokens.
- current: — (per entry)

## `providers.*.models.*.pricing.prompt`

- type: `f64`
- default: —
- class: add applies; remove applies
- doc: US dollars per million prompt tokens.
- current: — (per entry)

## `providers.*.models.*.reasoning`

- type: `Option<Reasoning>`
- default: —
- class: add applies; remove applies
- doc: Overrides how this model's reasoning is sent back.
- current: — (per entry)

## `providers.*.models.*.reasoning_effort`

- type: `Option<Effort>`
- default: —
- class: add applies; remove applies
- doc: Overrides how hard this model thinks on the main loop (ADR 0082).
- current: — (per entry)

## `providers.*.models.*.salvage_tool_calls`

- type: `Option<bool>`
- default: —
- class: add applies; remove applies
- doc: Whether to salvage tool calls the server fails to parse for this model.
- current: — (per entry)

## `providers.*.models.*.tags`

- type: `Vec<String>`
- default: `[]`
- class: add applies; remove applies
- doc: Short facts (`"reasoning"`, `"vision"`), shown as chips and searched.
- current: — (per entry)

## `providers.*.models.*.temperature`

- type: `Option<f32>`
- default: —
- class: add applies; remove applies
- doc: Sampling temperature. Absent means the top-level `temperature`.
- current: — (per entry)

## `providers.*.models.*.template_thinking`

- type: `Option<bool>`
- default: —
- class: add applies; remove applies
- doc: Whether an effort also sets this model's chat-template thinking switch.
- current: — (per entry)

## `providers.*.models.*.top_p`

- type: `Option<f32>`
- default: —
- class: add applies; remove applies
- doc: Top-p sampling override for this model.
- current: — (per entry)

## `providers.*.prefilled_think`

- type: `bool`
- default: `false`
- class: add applies; remove applies
- doc: Whether the server pre-fills an inline thinking marker.
- current: — (per entry)

## `providers.*.presence_penalty`

- type: `Option<f32>`
- default: —
- class: add applies; remove applies
- doc: Presence-penalty override.
- current: — (per entry)

## `providers.*.prompt_cache_key`

- type: `Option<bool>`
- default: —
- class: add applies; remove applies
- doc: Whether to send a stable `prompt_cache_key` to this provider.
- current: — (per entry)

## `providers.*.reasoning`

- type: `Option<Reasoning>`
- default: —
- class: add applies; remove applies
- doc: Overrides how reasoning is sent back to the provider.
- current: — (per entry)

## `providers.*.reasoning_effort`

- type: `Option<Effort>`
- default: —
- class: add applies; remove applies
- doc: As `[provider]`'s (ADR 0082).
- current: — (per entry)

## `providers.*.reasoning_max_bytes`

- type: `Option<usize>`
- default: —
- class: add applies; remove applies
- doc: Cap echoed reasoning bytes per assistant message.
- current: — (per entry)

## `providers.*.salvage_tool_calls`

- type: `bool`
- default: `false`
- class: add applies; remove applies
- doc: Whether to salvage XML/prose tool calls this server fails to parse.
- current: — (per entry)

## `providers.*.stream_usage`

- type: `Option<bool>`
- default: —
- class: add applies; remove applies
- doc: Whether to request stream usage on this provider.
- current: — (per entry)

## `providers.*.template_thinking`

- type: `Option<bool>`
- default: —
- class: add applies; remove applies
- doc: Whether an effort also toggles the server's thinking template switch.
- current: — (per entry)

## `providers.*.top_p`

- type: `Option<f32>`
- default: —
- class: add applies; remove applies
- doc: Top-p sampling override.
- current: — (per entry)

## `sandbox`

- type: `SandboxConfig`
- default: `{ ... }`
- class: table (set its keys individually)
- doc: Tool sandbox boundary and memory ceiling (`[sandbox]`).
- current: `{ ... }` (default)

## `sandbox.allow_env`

- type: `Vec<String>`
- default: `[]`
- class: add asks; remove applies
- doc: Variables shell commands get although they look like credentials, by exact name (`["NPM_TOKEN"]`). A command can send one anywhere it can connect; the model still sees the value redacted (ADR 0105).
- current: `[]` (default)

## `sandbox.allow_read`

- type: `Vec<String>`
- default: `[]`
- class: add asks; remove applies
- doc: Extra paths tools may read (`~/` expands).
- current: `[]` (default)

## `sandbox.allow_write`

- type: `Vec<String>`
- default: `[]`
- class: add asks; remove applies
- doc: Extra paths tools may read and write.
- current: `[]` (default)

## `sandbox.deny_read`

- type: `Vec<String>`
- default: `[]`
- class: add applies; remove asks
- doc: Extra glob patterns denied to file tools even inside allowed roots (layered over the built-in secret-file deny list; prefix `!` to exempt). Only read from `$CONSTRUCT_HOME/config.toml` (#450).
- current: `[]` (default)

## `sandbox.fallback`

- type: `Fallback`
- default: `"ask"`
- class: add asks; remove asks
- doc: What shell commands do when this machine can't sandbox them (ADR 0087).
- current: `"ask"` (default)

## `sandbox.memory_max`

- type: `String`
- default: `"50%"`
- class: add applies; remove applies
- doc: The most memory one shell call's process tree (or one MCP server's) may hold before it is killed: a share of RAM (`"50%"`), a size (`"8G"`, `"512M"`, bytes), or `"off"`. Applies with any `mode`. A share is lowered to 75% of the memory free when the call starts, never below 1 GiB; a size is taken as written.
- current: `"50%"` (default)

## `sandbox.mode`

- type: `String`
- default: `"workspace"`
- class: add asks; remove asks
- doc: "workspace" (default): tools read and write the working directory and read system paths and toolchains, nothing else under $HOME. "read-only": no writes outside construct's temp dir. "off": no boundary.
- current: `"workspace"` (default)

## `sandbox.network`

- type: `String`
- default: `"on"`
- class: add asks; remove asks
- doc: "on" (default): shell calls keep network access (#451). "off": opt-in network block wired to `Policy.no_network`.
- current: `"on"` (default)

## `script`

- type: `ScriptConfig`
- default: `{ ... }`
- class: table (set its keys individually)
- doc: The ceilings the JS scripts run under (`[script]`, #436). Skipped when default so an ordinary session's config hash stays unchanged.
- current: `{ ... }` (default)

## `script.codemode`

- type: `ScriptCodeConfig`
- default: `{ ... }`
- class: table (set its keys individually)
- doc: Code-mode programs, per call.
- current: `{ ... }` (default)

## `script.codemode.calls`

- type: `usize`
- default: `64`
- class: add applies; remove applies
- doc: The most tool calls one program may make.
- current: `64` (default)

## `script.codemode.memory_mb`

- type: `usize`
- default: `64`
- class: add applies; remove applies
- doc: The heap ceiling for one program's runtime, in megabytes.
- current: `64` (default)

## `script.codemode.output_kb`

- type: `usize`
- default: `256`
- class: add applies; remove applies
- doc: The most bytes a program may hand back to the model.
- current: `256` (default)

## `script.codemode.parallel`

- type: `usize`
- default: `8`
- class: add applies; remove applies
- doc: The most tool calls one program may run at the same time.
- current: `8` (default)

## `script.codemode.timeout`

- type: `String`
- default: `"10s"`
- class: add applies; remove applies
- doc: The wall clock for one program, a duration like `"10s"`.
- current: `"10s"` (default)

## `script.tools`

- type: `ScriptToolsConfig`
- default: `{ ... }`
- class: table (set its keys individually)
- doc: Tool scripts, per run.
- current: `{ ... }` (default)

## `script.tools.calls`

- type: `usize`
- default: `32`
- class: add applies; remove applies
- doc: The most tool calls one script may make on one run.
- current: `32` (default)

## `script.tools.memory_mb`

- type: `usize`
- default: `32`
- class: add applies; remove applies
- doc: The heap ceiling for one script's runtime, in megabytes.
- current: `32` (default)

## `script.tools.output_kb`

- type: `usize`
- default: `64`
- class: add applies; remove applies
- doc: The most bytes a tool may hand back to the model.
- current: `64` (default)

## `script.tools.timeout`

- type: `String`
- default: `"5s"`
- class: add applies; remove applies
- doc: The wall clock for loading a script and running one tool, a duration like `"5s"`.
- current: `"5s"` (default)

## `script.wakes`

- type: `ScriptWakesConfig`
- default: `{ ... }`
- class: table (set its keys individually)
- doc: Wake-filter scripts (`$CONSTRUCT_HOME/scripts/wakes/`), per event.
- current: `{ ... }` (default)

## `script.wakes.calls`

- type: `usize`
- default: `4`
- class: add applies; remove applies
- doc: The most read-only tool calls one script may make on one event (#435).
- current: `4` (default)

## `script.wakes.memory_mb`

- type: `usize`
- default: `16`
- class: add applies; remove applies
- doc: The heap ceiling for one script's runtime, in megabytes.
- current: `16` (default)

## `script.wakes.output_kb`

- type: `usize`
- default: `16`
- class: add applies; remove applies
- doc: The most bytes a script may hand back — a wake's summary and data.
- current: `16` (default)

## `script.wakes.timeout`

- type: `String`
- default: `"500ms"`
- class: add applies; remove applies
- doc: The wall clock for loading a script and running `onEvent`, a duration like `"500ms"`.
- current: `"500ms"` (default)

## `script.wakes.tool_time`

- type: `String`
- default: `"5s"`
- class: add applies; remove applies
- doc: The most tool time one script may spend on one event, held off its own clock, a duration like `"5s"`.
- current: `"5s"` (default)

## `temperature`

- type: `Option<f32>`
- default: —
- class: add applies; remove applies
- doc: Sampling temperature sent with model requests when set.
- current: — (default)

## `tools`

- type: `ToolsConfig`
- default: `{ ... }`
- class: table (set its keys individually)
- doc: Which tools exist this session and how they are grouped (`[tools]`).
- current: `{ ... }` (default)

## `tools.codemode`

- type: `CodeModeConfig`
- default: `{ ... }`
- class: table (set its keys individually)
- doc: Code-mode tool mode (`[tools.codemode]`).
- current: `{ ... }` (default)

## `tools.codemode.mode`

- type: `String`
- default: `"off"`
- class: add applies; remove applies
- doc: "off" (the default: no such tool), "on" (offered beside the other tools from the first request) or "only" (offered in place of every tool a program may call, which the model then reaches only through it). `CONSTRUCT_TOOLS_CODEMODE` for one run.
- current: `"off"` (default)

## `tools.disabled`

- type: `Vec<String>`
- default: `[]`
- class: add applies; remove asks
- doc: Tool names that must not exist this session, even if the model asks.
- current: `[]` (default)

## `tools.initial`

- type: `Vec<String>`
- default: `["all"]`
- class: add applies; remove applies
- doc: Tool groups on from the first request instead of when asked for (`web`, `memory`, `history`, `skills`, `developer`, `jobs`, ...). The default `all` shows every available group from the first request without `enable_tools` on the wire, caching definitions until a turn-boundary reload (MCP or live scripts) mutates the catalog. A custom list keeps lazy growth for explicit experiments; `[]` is core-only (ADR 0063, ADR 0104).
- current: `["all"]` (default)

## `tools.search_name`

- type: `String`
- default: `"grep"`
- class: add applies; remove applies
- doc: The wire name of the content-search tool: only the name changes, never the schema or the description. A knob for measuring whether models reach for a tool by that name (docs/adr, issue #10).
- current: `"grep"` (default)

## `tools.shell`

- type: `super::ShellConfig`
- default: `{ ... }`
- class: table (set its keys individually)
- doc: Shell tool limits (`[tools.shell]`).
- current: `{ ... }` (default)

## `tools.shell.background_timeout`

- type: `u64`
- default: `1800`
- class: add applies; remove applies
- doc: Seconds a background command may run before it is stopped and ends as `timeout`. A call's own `timeout` can only shorten it.
- current: `1800` (default)

## `tools.web`

- type: `WebConfig`
- default: `{ ... }`
- class: table (set its keys individually)
- doc: Web tool backend selection (`[tools.web]`).
- current: `{ ... }` (default)

## `tools.web.search`

- type: `String`
- default: `"auto"`
- class: add applies; remove applies
- doc: Which backend answers `web_search`: "auto" (the keyed backends in order Exa, Brave, Tavily, else DuckDuckGo) or one of "exa", "brave", "tavily", "ddg". A named backend is the only one tried.
- current: `"auto"` (default)

## `tui`

- type: `TuiConfig`
- default: `{ ... }`
- class: table (set its keys individually)
- doc: How the TUI presents the run (`[tui]`, #522). Skipped when default so an ordinary session's config hash stays unchanged.
- current: `{ ... }` (default)

## `tui.reasoning`

- type: `ReasoningMode`
- default: `"summary"`
- class: add applies; remove applies
- doc: How reasoning appears in the transcript (#522).
- current: `"summary"` (default)

## `verify_edits`

- type: `bool`
- default: `false`
- class: add applies; remove applies
- doc: Ask the model once before stopping if it edited files without running a verification command since its last edit (#452). Off by default so it can be A/B tested with `bench.py task --arm verify:'cfg:verify_edits = true'`.
- current: `false` (default)

## `wake`

- type: `WakeRuntimeConfig`
- default: `{ ... }`
- class: table (set its keys individually)
- doc: Process-wide wake runtime limits (`[wake]`, ADR 0079). Skipped when default so an ordinary session's config hash stays unchanged.
- current: `{ ... }` (default)

## `wake.default_ttl`

- type: `String`
- default: `"15m"`
- class: add applies; remove applies
- doc: Default expiry TTL for unconsumed wakes on restart so reboots do not stampede stale ticks.
- current: `"15m"` (default)

## `wake.idle_evict`

- type: `String`
- default: `"5m"`
- class: add applies; remove applies
- doc: Drop idle wake `Agent` instances from memory after this duration (rehydrated on next wake).
- current: `"5m"` (default)

## `wake.max_concurrent_turns`

- type: `usize`
- default: `2`
- class: add applies; remove applies
- doc: Maximum concurrent wake turns active in one process.
- current: `2` (default)

## `wake.webhooks`

- type: `BTreeMap<String, WakeWebhook>`
- default: `{}`
- class: table (set its keys individually)
- doc: Local webhook routes by name: `POST /hooks/<name>` (#548).
- current: `{}` (default)

## `wake.webhooks.*.auth`

- type: `String`
- default: `"hmac-sha256"`
- class: add refused; remove refused
- doc: `"hmac-sha256"` (a signature of the body, as GitHub sends) or `"bearer"` (`Authorization: Bearer <secret>`).
- current: — (per entry)

## `wake.webhooks.*.max_body`

- type: `usize`
- default: `65536`
- class: add refused; remove refused
- doc: The largest body accepted, in bytes.
- current: — (per entry)

## `wake.webhooks.*.rate`

- type: `u64`
- default: `60`
- class: add refused; remove refused
- doc: Requests accepted per minute; more are answered `429`.
- current: — (per entry)

## `wake.webhooks.*.secret`

- type: `String`
- default: `""`
- class: add refused; remove refused
- doc: The name of the secret (an env var or keyring entry), not its value.
- current: — (per entry)

## `wake.webhooks.*.signature_header`

- type: `String`
- default: `"x-hub-signature-256"`
- class: add refused; remove refused
- doc: The header an HMAC signature comes in (`sha256=<hex>`, or bare hex).
- current: — (per entry)

## `wake.webhooks.*.wake`

- type: `String`
- default: `""`
- class: add refused; remove refused
- doc: The `[[wakes]]` trigger (`kind = "webhook"`) the event feeds.
- current: — (per entry)

## `wake.webhooks_listen`

- type: `Option<String>`
- default: —
- class: add refused; remove refused
- doc: Where standalone `construct watch` accepts local webhooks (`127.0.0.1:port`). Unset, it opens no HTTP port; routes require it (#548).
- current: — (default)

## `wakes`

- type: `Vec<WakeTriggerConfig>`
- default: `[]`
- class: add asks; remove applies
- doc: Declarative wake triggers (`[[wakes]]`, ADR 0079). Skipped when empty so an ordinary session's config hash stays unchanged.
- current: `[]` (default)

## `wakes.[].coalesce`

- type: `Option<String>`
- default: —
- class: add asks; remove applies
- doc: Debounce/coalescing window to batch rapid bursts into one wake turn.
- current: — (per entry)

## `wakes.[].command`

- type: `Option<String>`
- default: —
- class: add asks; remove applies
- doc: Shell command executed under the sandbox for `kind = "command"`.
- current: — (per entry)

## `wakes.[].cooldown`

- type: `Option<String>`
- default: —
- class: add asks; remove applies
- doc: Minimum quiet period between delivered wake batches for this trigger.
- current: — (per entry)

## `wakes.[].debounce`

- type: `Option<String>`
- default: —
- class: add asks; remove applies
- doc: How a `file` or `log` source folds a burst into one event: for `file` the quiet time after the last change, for `log` the window from the first match. Folded events still pass `coalesce` and `cooldown`.
- current: — (per entry)

## `wakes.[].every`

- type: `Option<String>`
- default: —
- class: add asks; remove applies
- doc: Schedule interval for `timer` and `command` triggers (`"500ms"`, `"30s"`, `"5m"`, `"1h"`); how often `file` and `log` look at their paths (default `"1s"`).
- current: — (per entry)

## `wakes.[].kind`

- type: `String`
- default: `""`
- class: add asks; remove applies
- doc: Producer kind: `"timer"`, `"command"`, `"cli"`, or an extension kind (`"file"`, `"log"` from `construct-wakes`, #419; `"webhook"`, fed by the hub over the peer link, #420).
- current: — (per entry)

## `wakes.[].learn`

- type: `bool`
- default: `false`
- class: add asks; remove applies
- doc: Whether wake turns for this trigger may spawn background learning (`learn/`). Defaults to `false` so routine headless checks do not churn the learner.
- current: — (per entry)

## `wakes.[].match`

- type: `Option<String>`
- default: —
- class: add asks; remove applies
- doc: The regex a `log` line must match to count (`match = "50[0-9]"`).
- current: — (per entry)

## `wakes.[].match_summary`

- type: `Option<String>`
- default: —
- class: add asks; remove applies
- doc: Optional substring filter checked against `summary` before waking the model.
- current: — (per entry)

## `wakes.[].name`

- type: `String`
- default: `""`
- class: add asks; remove applies
- doc: Unique trigger name (used by `construct wake emit <name>`, dedicated lane lookup, and `Head.origin`).
- current: — (per entry)

## `wakes.[].path`

- type: `Option<String>`
- default: —
- class: add asks; remove applies
- doc: What a `file` trigger watches (a file, a directory or a glob) or the file a `log` trigger tails; relative to the working directory.
- current: — (per entry)

## `wakes.[].paths`

- type: `Vec<String>`
- default: `[]`
- class: add asks; remove applies
- doc: More of the same, for a `file` trigger that watches several.
- current: — (per entry)

## `wakes.[].prompt`

- type: `Option<String>`
- default: —
- class: add asks; remove applies
- doc: Operator-authored instruction delivered alongside the wake payload.
- current: — (per entry)

## `wakes.[].session`

- type: `String`
- default: `"dedicated"`
- class: add asks; remove applies
- doc: Session routing policy: `"fresh"`, `"dedicated"`, `"dedicated:<lane>"`, or `"shared"`.
- current: — (per entry)

## `wakes.[].ttl`

- type: `Option<String>`
- default: —
- class: add asks; remove applies
- doc: Expiry TTL for queued/unconsumed wakes on restart; defaults to `[wake].default_ttl`.
- current: — (per entry)

## `wakes.[].untrusted`

- type: `Option<bool>`
- default: —
- class: add asks; remove applies
- doc: Explicit trust override (`true` = untrusted data fenced from instructions). When omitted: `timer` defaults to trusted (`false`); `command` and `cli` default to untrusted (`true`).
- current: — (per entry)

