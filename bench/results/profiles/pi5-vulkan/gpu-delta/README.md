# Raspberry Pi 5: 16-bit prediction on VideoCore VII

Read the 9,970,564-byte Squash `mr` file as little-endian 16-bit samples in 512 KiB blocks. Each output is the minimum bit width for the zigzag-encoded differences of the next 16 samples. A scalar CPU reference checks every one of the 311,580 widths on every run. The final four bytes do not fill a group and the codec copies them directly.

Median wall time in milliseconds, four warmup rounds and 16 measured rounds per method, rotating method order. All GPU runs used the V3D 7.1.10.2 device and Mesa V3DV, a prepared pipeline, host-coherent mapped buffers, one dispatch and a fence wait. The copy column adds the input copy and copies the widths back. CPU times include starting three workers; the calling thread processes the fourth shard.

| Shader | Four-core CPU NEON | GPU resident | GPU with copies |
| --- | ---: | ---: | ---: |
| [One invocation per group](timings.csv) | 1.151 | 6.158 | 8.569 |
| [One invocation per group, block boundary by mask](mask.csv) | 1.132 | 5.438 | 8.028 |
| [Adjacent invocations read adjacent pairs, shared reduction](coalesced.csv) | 1.181 | 33.321 | 35.980 |

These times cover prediction and width selection, excluding bit packing, disk I/O and pipeline creation. CSV method IDs: 0 scalar CPU, 1 NEON CPU, 2 GPU resident, 3 GPU with copies.
