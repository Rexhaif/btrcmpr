# Squash 28-file hillclimbing logs (2026-11-26 to 2026-11-28)

Evaluation CSVs, baselines, and diagnostic traces recorded during Steps 1–4 (`r1`–`r38`) of the all-28-Squash optimization campaign documented in [HANDOVER.md](../../../HANDOVER.md).

## Contents

- [baseline_1_3_10_22.csv](baseline_1_3_10_22.csv) — initial 28-file baseline across anchor levels 1, 3, 10, 22
- [baseline_extra13.csv](baseline_extra13.csv) — 13-file specialized/extra baseline across levels 1, 3, 10, 22
- [post_step3_1_3_10_22.csv](post_step3_1_3_10_22.csv) — anchor measurements after Step 3 specialized codec optimizations
- `iterations/` — per-iteration paired measurements `step4_r1.csv` through `step4_r38_1.csv` / `step4_r38_10.csv`
- `diagnostics/` — `diag_urls.csv`, GDB stack captures (`gdb_crash.txt`, `gdb_both.txt`), and single-thread profile snapshots (`prof_out.txt`, `prof36.txt`, `p38_1.txt`)

## Tools

- [bench/tools/bench.py](../../tools/bench.py) — fast paired diagnostic runner across all 28 Squash files
- [bench/tools/xray.py](../../tools/xray.py) — Mode 41 / Mode 44 sub-stream byte and entropy-mode inspector
