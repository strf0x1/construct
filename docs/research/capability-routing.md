# Discovering tools, skills and scripts in Construct

## What external evidence supports

ToolRet assembled about 7,600 retrieval tasks over 43,000 tools. The authors found that even strong general-purpose information retrieval models struggled and showed a downstream effect on tool use. This makes tool retrieval a plausible bottleneck and a poor place to assume that an off-the-shelf embedding wins. Its queries supply target tools. Construct also needs to recognize turns where the core tools suffice. [ToolRet, Findings of ACL 2025](https://aclanthology.org/2025.findings-acl.1258/)

Anthropic measured an increase from 79.5% to 88.1% on its internal Opus 4.5 MCP evaluation with on-demand tool search. The agent can search again after discovering what it needs during execution. The extra model round trip has a cost. Those results motivate an on-demand recovery arm for Construct, particularly with large MCP catalogs. They leave the best always-visible set for an ordinary coding session open. [Anthropic’s tool search evaluation and design](https://www.anthropic.com/research/advanced-tool-use)

The Tool-DE authors found retrieval gains from expanding tool descriptions with fields such as when to use a tool and its limitations. A cheap Construct experiment would be to add a real trigger example to each description, holding the ranking algorithm fixed. For example, “find which commit first broke the parser” supplies vocabulary absent from the name `git-bisect`. Collect examples independently of the evaluation queries. [Lu et al., tool document expansion](https://arxiv.org/abs/2510.22670)

## Which methods to test

| Candidate | Where it fits | What would justify it |
|---|---|---|
| Field-weighted BM25 with an explicit-name boost | Rank a changing catalog using name, description and trigger examples. New entries can compete on their first turn. SQLite FTS5 supports per-column weights. | High recall on named and technical requests with a tolerable false-suggestion rate on core-only turns. [SQLite FTS5](https://www.sqlite.org/fts5.html#the_bm25_function) |
| Regularized logistic regression over word and character n-grams | Make a few stable intent decisions such as whether the user wants a durable preference saved. Train on labeled positive and negative turns. | Enough independent examples per intent to beat the current rules on held-out projects. One output class per learned skill would require training data every time a new skill arrives. |
| Local text embeddings plus lexical retrieval | Precompute one vector per entry, encode the query once, and combine the two ranked lists. Start with exact vector scoring at the observed catalog size. | Gains on paraphrases and newly introduced capabilities justify the model download, resident memory and cold-start latency. |
| Jev on a shortlist | Compare the existing decision model against the same inexpensive candidates. Optionally ask it only on ambiguous cases. | Gains on ambiguity pay for the extra request. Track shortlist omissions separately because reranking cannot rescue them. |
| Agent-initiated discovery | Let the model query the same index after opening files, encountering an error or receiving a follow-up. Keep direct core operations available. | Recovery improves completed tasks enough to cover extra model turns. Include discovery-only and proactive-plus-discovery arms to measure the incremental value of preselection. |

A retrieval entry needs a stable identifier, kind, scope and short searchable description. A new skill should become discoverable as soon as it enters the library. A future script can inherit its skill’s metadata when it is only an implementation detail. Give it its own entry when an agent can reasonably choose it independently. Filter for actual session availability before ranking. Keep activation typed: expose a tool group, suggest a skill for loading, or return a script reference with its invocation contract. Choosing a script in a search result should only reveal how to use it.

Thresholds determine whether the user ever sees the ranker’s best match. Tune them on a development split with many everyday core-only requests. Raw BM25 scores change with the corpus, so rerun that check as entries accumulate. Measure candidate recall and false suggestions separately. For “trace the regression and open an issue,” also count whether the selected set contains every necessary capability. As the library grows, add near-duplicate skills and newly written entries with no prior usage to the evaluation.

If journal data is used for learning, record what the agent was offered alongside what it used and whether the task succeeded. Missing use of an unseen capability is unlabeled. Reserve entire projects or later sessions for validation to avoid learning the wording of the test set. Introduce learned popularity as a tie-breaker only after checking whether it suppresses new capabilities.

## What Construct's own data says

The current router asks Jev one question per eligible optional built-in group and MCP server, plus a skill-fit question and a choice among up to 254 skills. Larger skill catalogs already pass through a lexical shortlist. The local path uses fixed group triggers and word overlap. Jev sees a short previous reply for follow-ups. The local ranker sees only the current request. The model can also activate groups with `enable_tools`. That gives an experiment two distinct points to intervene, before the first request and after the model learns more. [Router](../../crates/construct-core/src/router/mod.rs), [local fallback](../../crates/construct-core/src/router/local.rs), [activation policy](../adr/0005-tool-groups-only-grow.md)

| Method on the 18 held-out requests | Correct group sets | Correct first skill or abstention |
|---|---:|---:|
| Local router, archived run | 11 | 14 |
| Jev, same archived run | 16 | 16 |
| Existing TF-IDF and logistic regression prototype, rescored | 9 | 13 |
| SQLite BM25 over skill descriptions and names | untested | 14 |
| Always abstain from suggesting skills | — | 13 |

The Jev run logged 106 ms median and 174 ms p95 routing time. An early end-to-end comparison also found a median 17 model requests with Jev against 28 with local routing across six runs, using an older routing design. These results justify keeping Jev as a control. [Archived paired results](../../bench/jev/results/eval-20261020-104146.json), [experiment history](../adr/0003-strict-nouls-for-jev-routing.md)

For the local pilot, use the 14 entries from the fixture library as FTS5 rows. Index name and description with the Porter tokenizer, weight them 2 and 1 respectively, OR together all lowercase ASCII alphanumeric query tokens, and rank by BM25 with name as the tie-breaker. Choose the most conservative minimum relevance among the observed top scores maximizing top-one-or-abstain accuracy on the 47 development cases (41 correct, minimum negated BM25 of 4.9914 rounded). Freeze it for the holdout and honor the scorer's acceptable alternatives. The classifier row uses the workspace prototype's saved weights and 0.5 threshold with the same acceptable alternatives. Its training rule produced models for only three of the fourteen skills. [Library](../../bench/jev/library.json), [development labels](../../bench/jev/routes.jsonl), [holdout labels](../../bench/jev/routes_holdout.jsonl), [scoring rules](../../bench/jev/eval.py)

On the five held-out turns requiring a skill, BM25 placed an acceptable answer in the first three **five times**, but its threshold selected the right skill only **twice**. It missed the contract-negotiation request about getting a vendor to agree on nullable timestamps. It also suggested a migration skill for a production row-count lookup. Jev got all five required skills in this archived run. Five cases constrain what we can infer, and a shortlist containing a good answer still leaves the decision of whether to surface it. No live Jev call or agent-task trial was part of this pilot.

## Decision experiment

First compare the current router, a core-first discovery arm, BM25 with abstention, and the identical BM25 shortlist judged by Jev. Give each routed arm the same recovery path and freeze the model, catalog and core schemas. Add an all-eligible-up-front arm on small catalogs to test the small-menu hypothesis directly. Interleave repeated runs of the same tasks. Include ordinary edits, paraphrases, requests with two capabilities, follow-ups, and tasks whose dependency emerges only after inspecting the repo. Repeat with new project skills and realistic near-neighbor distractors. Score checked task completion first, then latency to the first useful action, extra model calls, unnecessary activations, uncached input tokens and routing p95. Include both short and multi-turn workloads. Construct already measured a larger initial menu costing 8% more on six single-turn tasks, while pre-enabling two groups cut uncached input on the three-turn cache-growth probe. [Cache experiments](../adr/0063-tool-growth-misses-the-cache.md), [existing mid-turn experiment proposal](jev-tool-routing.md)

If local retrieval repeatedly leaves the right item out of the shortlist, test hybrid embeddings on those misses. If the item is usually present but the router activates the wrong thing, spend the next experiment on abstention or reranking. Select a default after comparing the end-to-end outcomes across catalog sizes.
