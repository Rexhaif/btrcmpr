# Raspberry Pi 5 Vulkan timings

Four Cortex-A76 cores and the integrated VideoCore VII (V3D 7.1.10.2, Mesa V3DV 26.2.0). Each row times a stage on a whole Squash file. The CPU and GPU produced identical results on every run.

| Stage | Four CPU cores | GPU, input resident | GPU, including copies |
|---|---:|---:|---:|
| Score candidate row distances, `x-ray` | 0.77 ms | 13.83 ms | 15.28 ms |
| Predict 16-bit samples and select group widths, `mr` | 1.13 ms | 5.44 ms | 8.03 ms |

For `x-ray`, eight blocks each score 8,161 distances at 48 samples. The CPU vectorizes across consecutive distances; the shader assigns independent scores to invocations. For `mr`, each group predicts 16 samples from their predecessors and finds the maximum number of bits needed by the differences. The CPU uses NEON. A shader variant that gave neighboring invocations adjacent input words and used a shared reduction took 33.32 ms.

Times are medians of 16 rounds, rotating execution order after four warmups. Resident times include submitting one dispatch to a prepared pipeline and waiting for its fence. Copy times also include copying input into mapped memory and results back to an ordinary CPU buffer. Neither measurement includes disk I/O, pipeline creation, or the rest of the codec.

A second test dispatched the first one to six 512 KiB blocks of `mr` to the GPU while all four cores processed the remaining groups. The fastest split (5.26% on GPU) took 1.32 ms resident or 1.48 ms with copies; the paired CPU control took 1.21 ms. Each split used two runs of 80 rounds after 12 warmups per run. All 311,580 group widths matched the scalar reference.

[All six splits](splits.csv) · [Per-round timings](rounds.csv.gz) · [Row-stride probe source](gpu-stride/README.md) · [16-bit delta probe source](gpu-delta/README.md)
