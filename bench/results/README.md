# Benchmark results

The tracked results retain aggregate scores and per-run measurements for
comparisons. Benchmark runs also write detailed JSON here, journals under
`journals/`, and notes from `bench.py note` to `logs/observations.local.md`.
Git ignores these new local artifacts. The tracked
[observations](logs/observations.md) record earlier benchmark findings.

Analysis commands accept paths to the original files. For example, pass the
original JSON to `bench/bench.py compare` or `bench/replay.py pairs`. Pass the
run's journal directory to `bench/triage.py --home`. Keep those originals together
when archiving a run.

To share a new result, put a reviewed summary in `bench/results/public/`.
Include the task and model, run counts, aggregate metrics, and the relevant
commit IDs. Leave machine paths, hostnames, session IDs, request traces,
command output, patches, and credentials in the local evidence.
