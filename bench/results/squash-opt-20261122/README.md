# Squash-extra codec prototyping and evaluation notes (2026-11-22)

Source probes, profiling summaries, test logs, and screen/paired benchmark summaries collected while prototyping the specialized codecs (`gridfloat`, `dynrow`, `pdftext`, `pdfstreams`, `periodic`, `fixedtext`, `rowdiff`, `tarlayout`, `x86`, `jpeg`, `delta16`, `bitgroup`, `alphabet`, `fastbytes`) on the 25 extra Squash inputs.

## Contents

- `probes/` — standalone prototype and inspection scripts (`timing.py`, `records.py`, `urlprobe.py`, `xmlprobe.py`, `fax.rs`, `grid.rs`, `linebook.rs`, `pdfshape.rs`, `pdfsubst.rs`, `period.rs`, `rowdiff.rs`, `shape.rs`, `tab.rs`, `instructions.sh`, `profile-*.sh`, plus `lab/`, `lztry/`, and `parser21/` CSVs and harnesses)
- `summaries/` — screen and paired `summary.csv` snapshots for `before`, `v1`–`v22`, and `pgo20`
- `profiles/` — text `perf` summaries and logs for representative Squash-extra targets
- `logs/` — build, clippy, test, and probe run logs

Vulkan GPU experiments from the same day are archived under [../profiles/pi5-vulkan/](../profiles/pi5-vulkan/README.md).
