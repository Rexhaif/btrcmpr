# Benchmark results

| Run | Data |
|---|---|
| enwik8, x-ray and Mozilla, levels 1–22 | [Release comparison](presets/native-combined-1/release.md), [build and trial hashes](presets/native-combined-1/release.json) |
| 25 other Squash inputs, levels 1, 3, 10 and 22 | [Per-file outcomes](squash-extra-20261122/outcomes.md), [ratios and throughput](squash-extra-20261122/comparisons.csv), [round-trip verification](squash-extra-20261122/verification.json) |
| Squash-extra codec prototyping (2026-11-22) | [Probes, summaries, logs, and perf profiles](squash-opt-20261122/README.md) |
| 28-file Squash hillclimbing `r1`–`r38` (2026-11-26 to 2026-11-28) | [Baselines, iteration CSVs, and diagnostics](hillclimb-20261128/README.md), [Optimization handover](../../HANDOVER.md) |
| ARM performance counters | [enwik8 encode at level 10](profiles/enwik8-general/combined-10/interpretation.md), [Mozilla at level 1](profiles/combined-01-mozilla/README.md) |
| Raspberry Pi 5 Vulkan GPU timings | [Summary and split sweeps](profiles/pi5-vulkan/README.md), [row-stride probe](profiles/pi5-vulkan/gpu-stride/README.md), [16-bit delta probe](profiles/pi5-vulkan/gpu-delta/README.md) |
| Archive compatibility | [Archive compatibility and timing checks](compatibility/README.md) |
