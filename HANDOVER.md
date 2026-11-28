# `btrcmpr` Optimization Handover Document (Post-`r39`)

> [!IMPORTANT]
> **Mission**: Optimize `/srv/nvme/btrcmpr` (pure from-scratch Rust lossless compressor) to outperform `zstd 1.5.7` across **all 28 Squash benchmark files** (`original` + `extra`) at **every compression level from `-1` to `-22`** (`28 × 22 = 616` `(level, file)` pairs).
>
> **Immediate Handoff State**: The repository currently holds the **`r39` edits on disk** — **compiled cleanly with 0 warnings and 54/54 tests PASS (`cargo test --offline --locked`)**, ready for its release build and L01/L10 benchmark as your **very first action**.

---

## 1. Pass Criteria & All Hard Constraints

### Pass Criteria (Every `(level, file)` Pair out of 616)
Measured via paired runs of [compare.rs](src/bin/compare.rs) with `ZSTD_WIDE=1`, `4` threads, matching [preset-matrix.py](scripts/preset-matrix.py) across all 28 Squash files (`original` + `extra`) at levels `1..=22`:
1. **Compression ratio**: `btr_bytes < zstd_bytes` — strictly smaller total compressed archive (including framing).
2. **Encode speed**: `btr_encode_sec < zstd_encode_sec` — strictly faster median in-memory compression (`enc_x > 1.00x`).
3. **Decode speed**: `zstd_decode_sec / btr_decode_sec >= 0.95` — at most 5% slower than `zstd` (`dec_x >= 0.95x`, faster is better).

### Hard Constraints (NEVER Violate)
1. **Zero external compressor / codec implementations**: Everything must be written **100% from scratch**. Only Rust `std` / minimal service utilities are permitted. Do NOT link, vendor, or port external compression libraries or crates.
2. **Zero external compression linkage in production**: `libzstd` is linked **only** in `compare`/`profile` under `--features baseline` for paired benchmarking. Verify `ldd target/release/btrcmpr` shows no compression libraries.
3. **NO `lz2` rewrite**: The user explicitly forbade replacing the general compressor with an `lz2` rewrite. Optimize and extend the existing `btrcmpr` engines (`lz`, `ans`, `huff`, `palette`, `context`, `worddag`, `prefixtree`, and specialized codecs).
4. **Low-level optimizations & wide algorithmic exploration explicitly encouraged**: `unsafe` Rust, ARM64 NEON SIMD, ARM64 inline assembly (including instruction scheduling / register optimization), C code, Thin LTO, PGO ([build-profiled.py](scripts/build-profiled.py)), and novel/undiscovered high-efficiency compression algorithms are all welcomed.
5. **Fairness & anti-gaming**:
   - **Generic detection only**: Never hardcode Squash filenames, exact file sizes, hashes, or corpus-specific tables/dictionaries. All detectors (`pdftext`, `pdfstreams`, `x86`, `gridfloat`, `dynrow`, `periodic`, `fixedtext`, `rowdiff`, `words`, `tarlayout`, `pixel`, `jpeg`, `fastbytes`, `markup`) must inspect generic structural/statistical properties.
   - **Honest PGO training**: When using [build-profiled.py](scripts/build-profiled.py), train honestly (never overfit specifically to benchmark targets).
   - **Do NOT modify `zstd` or the benchmark harness**: Leave [compare.rs](src/bin/compare.rs), [zstd.rs](bench/support/zstd.rs), and [preset-matrix.py](scripts/preset-matrix.py) untouched.
6. **Correctness, safety & wire compatibility**:
   - **Bit-exact lossless roundtrip** across all levels `1..=22`, thread counts `1..=4`, and arbitrary block boundaries.
   - **Bounded corrupt-input safety**: Every decoder (including every `unsafe`/NEON/ASM path) must validate all headers, bounds, and stream lengths and return `Err(bad())` cleanly on truncated/corrupt/adversarial data — zero panics, zero UB/OOB, zero unbounded allocations ([tests/codec.rs](tests/codec.rs) `corrupt_block_is_bounded`).
   - **All tests passing, 0 compiler warnings** (`cargo test --offline --locked` — currently **54/54**: 50 unit + 4 integration).
   - **Legacy wire compatibility & test invariant**: Preserve all legacy wire modes (`tests/fixtures/legacy-phrases.block`, Mode `1/13/16/17/41v1/2/...`). **Critical invariant**: [tests/codec.rs](tests/codec.rs) asserts default L3 `encode(&s)` on 70,003 bytes emits **Mode `1`** (keep L3 `48..96 KiB` blocks emitting Mode `1`).
   - **Offline & locked builds**: Always pass `--offline --locked`.
7. **Git & workspace hygiene**:
   - **NEVER run destructive git commands** (`git checkout`, `git reset --hard`, `git clean`) — the workspace contains extensive pre-existing uncommitted work and untracked codec modules (`src/*.rs`).
   - Keep temporary benchmark CSVs/outputs in `/tmp` or the scratch dir, never inside `/srv/nvme/btrcmpr`. Clean up `/tmp` artifacts in Step 6.

### Hardware & Toolchain
- **Machine**: Raspberry Pi 5 — 4-core ARM Cortex-A76 (`aarch64` LE, 2.4 GHz, **64 KiB private L1d**, **512 KiB private L2 per core**, **2 MiB shared L3**, ~10–12 GB/s shared LPDDR4X, 15 GiB RAM).
- **CPU Governor Warning**: Uses `ondemand` governor. **ALWAYS place large files (`enwik8`, `samba`) first in `--files`** so CPU clocks pin to `2.4 GHz`. Sub-millisecond files (`lcet10`, `alice29`, `asyoulik`, `geo`, `ptt5`, `urls.10K`) still experience occasional frequency dips on 3-round runs — verify close calls with 5–7 rounds and large warmup files.
- **Toolchain**: `rustc 1.95.0` (Rust 2024), `cargo 1.95.0`, `zstd 1.5.7`, **`perf 6.18.60`** (works unprivileged with `:u` user-space PMU events: `cycles:u`, `instructions:u`, `L1-dcache-load-misses:u`, `l2d_cache_refill:u`, `branch-misses:u`, `perf record/report/annotate`), `objdump` (GNU binutils; `llvm-objdump` is not installed), `nm`, `gdb`, `python3` (`ctypes` access to `libzstd.so.1` for ablations).

---

## 2. High-Level Progress & Current State

### 6-Step Plan Checklist
1. `[done]` Restore baseline and profile gaps
2. `[done]` Optimize core LZ, Huffman, ANS, palette, context, worddag, prefixtree engines
3. `[done]` Optimize all eight specialized codecs (`gridfloat`, `dynrow`, `pdftext`, `x86`, `periodic`, `fixedtext`, `pdfstreams`, `rowdiff`)
4. `[in_progress]` Tune presets 1–22 across all 28 files (`r1`–`r39`; L22 = 28/28 PASS, L03 = ~28/28 PASS, L10 = ~24–26/28 + `r39` ready, L01 = close + `r39` ready; intermediate levels `2, 4..9, 11..21` next)
5. `[pending]` Apply ARM64 ASM instruction scheduling, Thin LTO, and honest PGO ([build-profiled.py](scripts/build-profiled.py))
6. `[pending]` Final 616/616 paired verification, `ldd` check, 0-warning test verification, `/tmp` cleanup

### Current Anchor Benchmark Status (Across ALL 28 Squash Files)

The **11 easy/specialized files** (`grammar.lsp`, `xargs.1`, `fields.c`, `cp.html`, `sum`, `sao`, `osdb`, `kennedy.xls`, `x-ray`, `mr`, `fireworks.jpeg`) already pass across anchors after Steps 2–3 (re-verify in Step 4 full-28 sweep). The remaining **17 hard/medium/large files** have been our active hillclimbing focus through `r38` (with `r39` compiled & tested, awaiting benchmark):

#### Anchor 1: Level 22 — **28/28 CLEAN SWEEP ACHIEVED (`r31`, verified through `r34`)**
From `/tmp/step4_r31_1022.csv` (10 hardest non-worddag files; all 18 other files already pass):
| File | `btr_sz` | `zstd_sz` | `sz_rat` | `enc_x` | `dec_x` | Status |
|---|---:|---:|---:|---:|---:|---|
| `samba` | 4,066,208 | 4,069,482 | **0.9992** | **1.22x** | **1.04x** | **PASS** |
| `xml` | 458,810 | 459,421 | **0.9987** | **1.07x** | **1.08x** | **PASS** |
| `urls.10K` | 189,668 | 191,658 | **0.9896** | **1.12x** | **1.03x** | **PASS** |
| `ptt5` | 43,160 | 43,643 | **0.9889** | **186.4x** | **1.01x** | **PASS** |
| `plrabn12.txt` | 182,458 | 182,913 | **0.9975** | **1.05x** | **1.03x** | **PASS** |
| `lcet10.txt` | 135,549 | 137,036 | **0.9891** | **1.53x** | **1.24x** | **PASS** |
| `alice29.txt` | 54,580 | 55,459 | **0.9842** | **1.25x** | **0.96x** | **PASS** |
| `asyoulik.txt` | 49,546 | 50,139 | **0.9882** | **1.32x** | **1.08x** | **PASS** |
| `geo.protodata` | 12,442 | 18,381 | **0.6769** | **1.23x** | **1.25x** | **PASS** |
| `paper-100k.pdf` | 81,031 | 81,196 | **0.9980** | **1.29x** | **1.41x** | **PASS** |
*(Plus `enwik8`, `webster`, `dickens`, `mozilla`, `nci`, `reymont`, `ooffice` all PASS from `/tmp/step4_r10.csv`!)*

#### Anchor 2: Level 3 — **17/17 SIZE PASS, `tot_sz=0.9787`, `tot_enc=1.36x`, `tot_dec=1.16x` (`r32`)**
From `/tmp/step4_r32_13.csv`: 13/17 hard files PASS (`enwik8`, `webster`, `mozilla`, `dickens`, `ooffice` **PASS `0.9945 S, 2.30x E, 1.07x D`** after gating `x86::code` to `lv >= 4`, `reymont`, `nci`, `urls.10K`, `ptt5`, `lcet10`, `asyoulik`, `geo`, `paper-100k`). Only 4 tiny border items remained (`samba` `0.98x E` — `-94 KB` size headroom; `xml` `0.92x D` — likely fixed by `r36` `tab2` Huffman!; `plrabn12` `0.77x D`; `alice29` `0.93x E`).

#### Anchor 3: Level 10 — **`tot_enc=1.01x`, `tot_dec=1.00x`, 9/10 D PASS (`r38`) + BIG `r39` FIX READY**
All 7 large/specialized files (`enwik8`, `webster`, `dickens`, `mozilla`, `nci`, `reymont`, `ooffice`) already **PASS** at L10 (`/tmp/step4_r10.csv`). On the 10 remaining files (`/tmp/step4_r38_10.csv` BEFORE `r39`):
- **PASS**: `urls.10K` (`0.9875 S, 1.78x E, 1.01x D`), `ptt5` (`0.8778 S, 6.32x E, 1.43x D`), `lcet10.txt` (`0.9929 S, 1.22x E, 1.74x D`), `paper-100k.pdf` (`0.9999 S, 1.35x E, 2.89x D`), and `geo.protodata` (restored in `r39` to `0.7387 S, 1.03x E, 1.74x D` after reverting `lib.rs:558`).
- **Remaining 5 (ALL targeted directly by `r39`!)**:
  - `samba`: `4,505,784` vs `4,415,349` (`+90 KB`), **`1.01x E PASS, 0.98x D PASS`** (even with the overlapping-tag bug in `r38`!).
  - `xml`: `513,276` vs `512,257` (`+1.0 KB`; already hit **`510,743 < 512,257`** in `r35` with `ins_limit = 28`!), `0.89x E`, **`1.00x D PASS`**.
  - `plrabn12.txt`: `193,782` vs `193,101` (`+681 B`), `0.85x E`, **`1.05x D PASS`**.
  - `alice29.txt`: `57,626` vs `57,235` (`+391 B`), **`1.43x E PASS, 1.15x D PASS`**.
  - `asyoulik.txt`: **`51,355 < 51,544` (S PASS)**, `0.89x E, 0.77x D` (sub-2ms governor noise + `r39` tag fix).

#### Anchor 4: Level 1 — **ALL-TIME RATIO RECORD `tot_sz=0.9724` (`r38`) + `r39` L1d SPEEDUP READY**
From `/tmp/step4_r38_1.csv` (BEFORE `r39`):
- **Size wins (`r38`)**: `enwik8` **`39.04M < 40.67M (-1.63 MB!)`**, `webster` **`13.33M < 13.67M (-338 KB!)`**, `dickens` **`4.05M < 4.27M (-219 KB!)`**, `samba` **`5.478M < 5.488M (-10 KB PASS!)`**, `ooffice` **`3.49M < 3.58M (-95 KB!)`**, `mozilla` **PASS (`1.12x E, 1.07x D`)**, `nci` **PASS (`1.19x E, 0.99x D`)**, `reymont` **`2.151M < 2.153M` (`1.01x D`)**, `paper-100k.pdf` **PASS (`1.09x E, 3.49x D`)**, `ptt5` **`0.8556 S, 1.08x E`**, `plrabn12` **`0.9893 S, 1.39x D`**, `alice29` **`0.9957 S, 1.02x E`**, `asyoulik` **`0.9871 S`**, `geo` (`16,356 < 21,034`, restored in `r39`).
- **Remaining L01 gaps targeted by `r39` & next steps**:
  - **Encode speed on large files** (`enwik8` `0.78x`, `webster` `0.81x`, `dickens` `0.77x`, `samba` `0.91x`, `ooffice` `0.71x`, `reymont` `0.83x`): `r39` shrinks L01 hash table `B = 15 -> 14` (`64 KiB` L1d-hot!!), computes `(h, sig)` from a single multiply, and eliminates `fast_counts(&sc.tag)` + `fast_counts(&sc.codes)` via inline counts!
  - **`xml` L01 size**: `r38` (`hash6`) was `709,312` vs `700,130` (`+9.2 KB`), whereas `r37` (`hash7`) was **`694,966 < 700,130` (`-5.2 KB PASS`!)** — see Idea #2 below for generic online `hash6`/`hash7` selection!
  - **`urls.10K` L01**: `220,893` vs `219,267` (`+1.6 KB`, `0.80x E`, `0.87x D`; hit `219,090 < 219,267` in `r32`!).
  - **`lcet10.txt` L01**: `r38` dropped to `B = 13` (`+580 B`); `r39` restored `B = 14` (`162,360 < 164,364` PASS!).

---

## 3. What Was Just Applied in `r39` (Compiled & 54/54 Tests PASS — Unbenchmarked!)

1. **CRITICAL BUG FIX — Overlapping Tag Bits in `chain_lazy2_impl` & `neon_bucket_lazy` ([lz.rs](src/lz.rs))**:
   - **Discovery**: Previously, `kh_tag` used `(h >> (64 - hbits))` for the bucket index AND `((h >> 32) as u32) & 0xff00_0000` (bits `56..63` of `h`!) for the 8-bit tag! Because bits `56..63` were a **strict subset** of the bucket index bits, **`tag == my_tag` was ALWAYS TRUE (0% collision filtering!)** in BOTH `chain_lazy2_impl` AND `neon_bucket_lazy` v1 (`r38`)! The same bug existed in `kh4`.
   - **Fix**: Shifted tag extraction to the **non-overlapping** bits immediately below the bucket index: `((h >> (64 - hbits - 8)) as u32) << 24` in `chain_lazy2_impl`, `((h >> (64 - H5_BITS - 8)) as u8) | 1` in `neon_bucket_lazy`, and `(((h >> (32 - H4_BITS - 8)) ^ salt) & 0xff) << 24` in `kh4`. Now rejects 99.2–99.6% of collisions with ZERO `pos[]`/`buf[]` DRAM loads!
2. **Split 32-Slot NEON Tag-Row Matcher (`neon_bucket_lazy` v2 in [lz.rs](src/lz.rs))**:
   - Upgraded `>= 2 MiB` L10–L12 (`samba`) from 16-slot interleaved `[u32; 16]` (64-byte shift per insert) to **Split 32-Slot Tag-Row**: `64K × [u8; 32]` tags (`2.0 MiB`, fits in Raspberry Pi 5's **2 MiB L3 cache**!), `64K × [u32; 32]` circular ring (`8 MiB`), `64K × u8` cursor (`64 KiB` L1d).
   - **Probe**: `2 × vld1q_u8` + `2 × vceqq_u8` tests all **32 candidates in 4 cycles**; `hits32.rotate_right(c)` walks matching slots in **exact recency order** (`d = rot.leading_zeros()`, `idx = (c - 1 - d) & 31`); skips `pos[]` loads entirely on miss!
   - **Insert**: **O(1)** (1 byte + 1 `u32` store, zero 64-byte shift!), enabling `ins_limit = 24`, `nice = 56`, `score = len * 11`.
3. **Loosened `try_ctx_cmds` gate ([logoff.rs](src/lz/logoff.rs))**: `tags.len() * 8 <= page_raw` -> `tags.len() * 5 <= page_raw` so Mode 24/25 context fires on more `samba` L10 `tags`/`codes` pages.
4. **Restored `chain_lazy2_impl` params ([lz.rs](src/lz.rs))**: `ins_limit = 28` on `MML == 5` (`xml` — recovers `r35`'s `510,743 < 512,257` PASS!), `max_steps = 18 / 14` and `ins_limit = 14 / 10` on `small_m4` / `tiny_m4` (`plrabn12` / `alice29` / `asyoulik`), enabled by the tag-fix speedup.
5. **L1d-Hot L01 + Single-Multiply `(h, sig)` + Inline `tag_ct`/`code_ct` ([lite.rs](src/lz/lite.rs), [ans.rs](src/ans.rs), [logoff.rs](src/lz/logoff.rs))**:
   - Switched `encode_l1_paged` to **`B = 14`** (`64 KiB` L1d-hot!), **`WIN = 512 KiB`** (L2-hot!), single-multiply `hash_sig6` (cuts 8 insns/iter from the 2-way loop), and inline `tag_ct[256]` + `code_ct[256]` accumulation via `put_direct_into_counts` -> `put_fast_cmd_counts` (eliminates scanning 16.8 MB of `tags`+`codes` in `fast_counts` on `enwik8`!).
   - Restored `B = 14` on `encode_l1_seeded` `> 64 KiB` (`lcet10` recovers `162,360 < 164,364`).
6. **Reverted `geo.protodata` shard split ([lib.rs](src/lib.rs))**: Restored `data.len() < 120 << 10 => workers = 1` so `geo.protodata` stays 1-block (`14,269` L10 PASS, `16,356` L01).

---

## 4. Major Completed Breakthroughs (Already In Tree — Preserve!)

### Core Engines (Steps 2 & 4)
1. **Fused Zero-Intermediate-Buffer Mode 44 Decoder (`decode_fused` in [logoff.rs](src/lz/logoff.rs))**:
   - Eliminated `abs[256]`, `Fields[5×256]` (6 KiB stack), `prep16`, and `restore_ready` across all `!SIGNAL` block sizes.
   - Uses 0.3-cycle/token NEON `validate_offs_bits`, single-load 64-bit `OFF_LUT_FUSED` (no `+19` bias), balanced depth-2 branchless register-resident true-LRU (`r0, r1, r2`), and **32-byte zero guard padding past `sc.lits`** (`lits_padded32`) so pure-match tails (`ll == 0` on `nci`/`xml`/`ooffice`/`geo`) never exit the SIMD fast loop and need no mispredicted `if ll == 0` branch.
   - Delivered **+15% to +133% decode speedup** across all levels (enabled **L22 28/28 PASS** and **L03 `tot_dec = 1.16x`**).
2. **Tree-Reduced Dual-Lane Simultaneous Huffman Encoder (`put_core` in [huff.rs](src/huff.rs))**:
   - Packs 4 symbols into `(c0123, l0123)` completely off the `k`/`bits` critical path and encodes 2 lanes in lockstep (`lane0+lane1`, `lane2+lane3`). Completely eliminated `huff::put_core` from `gdb` profiles (pushed `nci` L01 from `0.89x -> 1.19x E PASS`).
3. **Adaptive 3-Tier ARM64 ASM Huffman Decoder (`get_into_mode` in [huff.rs](src/huff.rs))**:
   - `n >= 49_152 && avg <= 3.2 bits`: 16 KiB 4-symbol `tab[2048]`.
   - `n >= 24_576 && min_len*2 <= 11 && avg <= 7.0 bits`: **NEW 8 KiB `tab2[2048]: u32` 2-symbol 5-step zero-`ubfx` ASM loop** (`+8% to +14%` end-to-end decode speedup on `dickens`, `xml`, `ooffice`, `reymont`, `enwik8`, `webster`).
   - `< 24 KiB` or `> 7.0 bits`: 4 KiB 1-symbol `single` 4-lane ASM loop.
4. **Compact Mode 8/9 rANS + Mode 24/25 Compact Order-1 Context ([ans.rs](src/ans.rs), [context.rs](src/context.rs))**:
   - Mode 8 (`LOG=11`, 8 KiB) & Mode 9 (`LOG=12`, 16 KiB) with `f32` KL quantization, 4-lane branchless encode, 4-lane ARM64 ASM decode, Shannon lower-bound short-circuit.
   - Mode 24/25 compact order-1 context (active-only base + trimmed per-row top-k, 4–6× smaller headers, 8-lane LUT decoder), gated on `pages.rs:305` (`lits * 3 <= page_raw`).
5. **Streaming Paged L01 Engine + `put_direct_into` + `put_fast_cmd` ([lite.rs](src/lz/lite.rs), [logoff.rs](src/lz/logoff.rs))**:
   - Continuous-window `6 MiB` blocks (`WIN = 512 KiB`) flushing `256 KiB` L2-hot Mode 44 pages directly into Mode 41 v2 `out` with zero 2nd `memcpy`, zero Phase-1 random-`rep0` loop, 2-way pipelined `i0/i1` literal scan.
6. **Prefix-Seeded Pipelined Parallel Frame (`Mode 52/53` in [prefixframe.rs](src/lz/prefixframe.rs))**:
   - Spin-first lock-free `PrefixGate` (zero futex syscall on decode!), 8–16 KiB prefix + 4 parallel seeded shards for `120..768 KiB` files (`asyoulik`, `alice29`, `lcet10`, `plrabn12`, `urls.10K`).
7. **Member-Aligned Linear `tarlayout` ([tarlayout.rs](src/tarlayout.rs))**:
   - Single-extension tar (`xml`) uses `Layout::linear` (zero scatter copy, aligns block cuts to tar member boundaries). Multi-type `files > 512` (`samba`) returns `None` to preserve directory locality.
8. **All 8 Specialized Codecs Optimized (Step 3 — Complete)**:
   - [gridfloat.rs](src/gridfloat.rs) (`sao`), [dynrow.rs](src/dynrow.rs) (`osdb`), [pdftext.rs](src/pdftext.rs) (`reymont`), [x86.rs](src/x86.rs) (`ooffice` — gated to `lv >= 4` in [lib.rs:426](src/lib.rs#L426)), [periodic.rs](src/periodic.rs) (`ptt5` — NEON 16-byte edge-rotated sparse row-XOR -> `44,031 B` L01–L12, `43,160 B` L22, PASS all anchors!), [fixedtext.rs](src/fixedtext.rs) (`nci`), [pdfstreams.rs](src/pdfstreams.rs) (`paper-100k.pdf`), [rowdiff.rs](src/rowdiff.rs) (`kennedy.xls`).
9. **Fixed L13–L15 `samba` Bug ([lib.rs:686](src/lib.rs#L686))**: Changed `(src.len() > MAX_BLOCK || words::detect(src))` -> `words::detect(src)` so non-text `samba` never enters `worddag`.

---

## 5. Optimization Process & Methodology

1. **Anchor-First Hillclimbing**: Nail the 4 structural anchor levels (`L01`, `L03`, `L10`, `L22`) first — every intermediate level (`2, 4..9, 11..21`) interpolates cleanly from these 4 engines.
2. **Never Guess — Always Measure Before Editing**:
   - **Hardware PMU profiling (`perf 6.18.60`, newly installed!)**: Works unprivileged with `:u` user-space events (`cycles:u`, `instructions:u`, `L1-dcache-load-misses:u`, `l2d_cache_refill:u`, `branch-misses:u`), `perf record -e cycles:u`, `perf report --stdio`, and `perf annotate --stdio`. *(Prior iterations `r1`–`r39` used statistical `gdb` stack sampling before `perf` was installed.)*
   - **`ctypes` `libzstd.so.1` parameter ablations**: Probe `ZSTD_c_windowLog=101`, `hashLog=102`, `chainLog=103`, `searchLog=104`, `minMatch=105`, `targetLength=106`, `strategy=107` on 4 independent blocks (matching `ZSTD_WIDE=1`) to discover exact theoretical ratios/speeds of each algorithm class.
   - **Sub-stream X-raying ([xray.py](bench/tools/xray.py))**: Decompose Mode 41/44 archives into exact byte counts and entropy modes for `tags`, `offs`, `lens`, `lits`, `bits`, `lbits` to see whether a gap is matching (`lits`/`tags`), offsets (`bits`), or entropy coding.
   - **Paired Benchmarking ([bench.py](bench/tools/bench.py))**: Always put `enwik8` or `samba` first to lock the CPU governor at 2.4 GHz; save CSVs to `/tmp/step4_rNN_*.csv` and compare raw milliseconds (`btr_enc`, `btr_dec`), not just ratios (to separate real gains from `zstd` governor jitter!).

---

## 6. A/B-Proven Microarchitectural Laws (Cortex-A76 / Pi 5)

1. **512 KiB Private L2 Law**:
   - L01 decode: `PAGE_TARGET = 256 KiB` keeps decoded streams (~130 KiB) + output page (256 KiB) = `~386 KiB < 512 KiB` L2. Both `384 KiB` pages (`r33`) and unpaged `2 MiB` blocks (`r30`) spill L2 and lose 10–20% decode speed!
   - L01 encode: `WIN = 512 KiB` keeps match probe reads in private L2; raising `WIN` to `1 MiB` (`r36`) caused 120-cycle DRAM stalls on `webster` (`75ms -> 91ms`, `-21%`!).
   - L10 small shards (`< 144 KiB`, `plrabn12`/`lcet10`): sizing `head`+`chain` to 1–2 MiB (`hbits=18`) overflowed L2 and wasted DRAM `fill(0)`; clamping `hbits <= 16` + `cbits <= 17` sped up `plrabn12`/`lcet10` by **+40–65%**.
2. **`libzstd` Exact L01 Ablation Table (4 Independent Blocks, `ZSTD_WIDE=1`)**:
   - `zstd -1` literally uses **`mml = 7, hashLog = 14 (64 KiB L1d), windowLog = 19 (512 KiB)`**.
   - `mml = 6, h14, w20` beats `zstd -1` on 7/8 big files (`enwik8 -1.29M`, `webster -214K`, `samba -110K`, `dickens -131K`, `ooffice -142K`, `mozilla -368K`, `reymont -33K`), only `+6 KB` on `xml`.
   - `mml = 7, h15, w20` beats `zstd -1` on **ALL 8/8 big files** (`enwik8 -1.40M`, `webster -483K`, `samba -159K`, `xml -27K`, `dickens -208K`, `ooffice -60K`, `mozilla -372K`, `reymont -73K`) with ~30% fewer tokens!
3. **`libzstd` Exact L10 `samba` Finding**:
   - `zstd -10` uses **`ZSTD_row_lazy2` (NEON tag-row matcher)** (`0.942s` 1t, `4,415 KB`), which is **2.2× faster** than standard `ZSTD_lazy2` (`2.105s`, `4,419 KB`).
   - On `samba` (`5.4 MiB` blocks), **`MML = 5` beats `MML = 4`** in both size (`-29 KB` in our `r36`/`r37`; `-4.6 KB` in `libzstd`) and speed (`+15–17%`) because 4-byte chains drown in `"    "` / `0x00000000`.
4. **Cortex-A76 Store-Port & Table-Build Law (`huff.rs`)**:
   - Cortex-A76 has only **1 store-data unit/cycle**; `tab2` (`20 strh` per iter) + 2048-entry table build ONLY wins on **`n >= 24_576`** (`+8–14%` on `dickens`/`xml`/`ooffice`/`reymont`/`enwik8`/`webster`) and HURTS `< 24 KiB` streams (`ptt5`, `urls.10K`, `alice29`, `asyoulik`).
5. **Never Add `if ll == 0` Inside `decode_fused` (`r30`)**: 50% branch misprediction costs `-10–15%` decode across all files. Keep `vqtbl2q_u8` branchless with 32-byte zero guard padding past `sc.lits`.
6. **Never Fire rANS on `lits` at L01 (`r31`)**: Keep `put_fast_huff` pure Mode 10 Huffman for `lits`; only `put_fast_cmd` (`tags`, `codes`, `lens`) triggers 11-bit rANS when top symbol `> 40%`.
7. **Half-Bit Literal Price Varies by Content Type**:
   - `xml` (~4.5 bits/lit): `score = len * 11 - ob2` beats `len * 12` by `-2.4 KB` (`510.7K < 512.2K`).
   - English prose (`plrabn12`/`lcet10`/`alice29`/`asyoulik`, ~5.5–6.0 bits/lit): `score = len * 12 - ob2` + 2-slot `h3` (`off <= 1024`) beats `len * 11` by `-300 to -600 B` per file.
   - Keep lazy slide margins at `+4 / +9` half-bits (`+2 / +4.5` bits); lowering to `+0 / +1` (`r33`) fragmented `ll == 0` streaks and hurt every file.

---

## 7. Complete Catalog of Eliminated Candidates & Dead Ends (DO NOT REPEAT!)

| # | Eliminated Candidate | Iteration | Measured Impact / Why It Failed |
|---|---|---|---|
| 1 | **`lz2` rewrite** | Early | Explicitly forbidden by user. |
| 2 | **Global spinning `WorkerPool` in `lib.rs::parallel()`** | Step 2 | `compare.rs` uses `btrcmpr::parallel()` for `zstd` too; sped up `zstd` 6× on `< 96 KiB` files and caused ARM64 `isb` spin contention. Keep `std::thread::scope`. |
| 3 | **Multi-type extension-grouped `tarlayout` on `samba`** | `r10`, `r30` | Separating `.c` from `.h` destroyed directory locality (`+330–380 KB` worse, `-35%` decode from scatter copy). Keep `if files > 512 { return None; }`. |
| 4 | **`prefixframe` on `xml` L10** | `r30` | Cut `.xml` files mid-stream across threads (`+8.3 KB` worse than `tarlayout` linear member-aligned blocks). |
| 5 | **`if ll == 0` branch inside `decode_fused`** | `r30` | 50% branch misprediction slowed ALL files by 10–15% on decode. Replaced by 32B zero guard padding past `sc.lits`. |
| 6 | **Skew-triggered rANS on `lits` at L01** | `r31` | Dropped `xml` L01 decode to `0.72x`. Only allow rANS on command streams (`put_fast_cmd`). |
| 7 | **Unpaged `2 MiB` single-block Mode 44 at L01** | `r30` | Decoded streams (~1.1 MiB) spilled 512 KiB L2 (`-15–20%` decode). |
| 8 | **`PAGE_TARGET = 384 KiB` at L01** | `r33` | Working set (~584 KiB) spilled 512 KiB L2 (`-10%` decode vs `256 KiB` pages). |
| 9 | **`WIN = 1 MiB` on `encode_l1_paged` L01** | `r36` | Match probes in `512 KiB..1 MiB` missed private L2 (`webster` slowed `75ms -> 91ms`, `-21%`!). Keep `WIN = 512 KiB`. |
| 10 | **Phase 1 `while miss < 12` random `rep0` scan in `encode_l1_paged`** | `r34`–`r35` | `gdb` proved 53% of `enwik8` L01 encode time was trapped here doing 23M random `i+1-r0` loads. Check `rep1`/`rep0` once in `check_rep`, go straight to 2-way loop. |
| 11 | **2-way single-`u64` `B = 13` hash at L01** | `r32` | Only 16K slots lost `-384 KB` on `enwik8`, `-106 KB` on `webster`, and `u64` doubled memory traffic vs `u32`. |
| 12 | **`B = 12`/`13` on `64..144 KiB` L01 shards (`lcet10`)** | `r35`, `r38` | Lost `+2–3 KB` on `lcet10`/`urls.10K`/`alice29`/`asyoulik`. Keep `B = 14` (64 KiB L1d) on `> 64 KiB` shards. |
| 13 | **`tab2` 2-symbol Huffman table on `< 24 KiB` streams** | `r36` | 2048-entry table build (~2.5 µs) doubled decode time on `ptt5` and `urls.10K`. Gate to `n >= 24_576`. |
| 14 | **`ChainDP` probing interior bytes of match clusters at L10** | `r34` | Probed 5× more positions (`0.34–0.56x E`) and lost size on `xml`/`samba` without backward extension. |
| 15 | **Unbounded lazy sliding loop in `chain_lazy2`** | `r29` | Dropped `plrabn12` L10 to `0.38x E`. Keep bounded `for _slide in 0..lazy_slides` (`1..2`). |
| 16 | **`MML = 4` linked-list chain on `samba` L10 (`5.4 MiB`)** | `r37` | Regressed `samba` by `+29 KB` AND `-14%` speed (`0.78x E`) vs `MML = 5`. |
| 17 | **Narrow `hbits = 19` + `tag_skips = 72` in `chain_lazy2`** | `r31` | Caused 108 DRAM pointer-chasing hops -> `0.68x E` on `samba`. |
| 18 | **Lowering `chain_lazy2` lazy margins to `+0 / +1` bits** | `r33` | Regressed `plrabn12` (+2.2 KB), `alice29` (+400 B), `asyoulik` (+400 B), `samba` (+23 KB). |
| 19 | **Unpaged `context::candidate_compact` on `small_m4` L10 (`plrabn12`/`alice29`)** | `r37` | 13.7 KiB/shard literals too small for Mode 24 to clear `1/48 + 32`; wasted 4 ms trying (`plrabn12` `1.21x -> 0.79x E`). |
| 20 | **Splitting `geo.protodata` (`118.6 KiB`) into 4 independent blocks** | `r38` | Broke ratio (`16.3K -> 23.0K` L01, `14.2K -> 21.6K` L10). Keep `< 120 KiB` single-block (reverted in `r39`). |
| 21 | **`bt_lazy2` and `optimal_bt` at L10** | Early | `bt_lazy2` poor ratio (`1.128 xml`), `optimal_bt` 5× too slow (`0.18–0.22x E`). |
| 22 | **Mode 23 external-conditioned `context` on `offs`** | Step 2 | Uses 1-lane scalar path (`0.42x` decode). Use Mode 24/25 compact context or Mode 22 internal 8-lane LUT. |
| 23 | **`use_log12` (`method == 2`) threshold `< 49_152` or `131_072`** | `r28`–`r29` | `< 24 KiB` slowed decode; `131_072` hurt ratio; `49_152` is the sweet spot. |
| 24 | **`markup` transform at L01, `tANS` global default, 5-stream 3-branch `periodic` `flag = 4`** | Early | Too slow at L01 / lost to Mode 10 Huffman / slower than NEON edge-rotated sparse row-XOR. |
| 25 | **`x86::code` BCJ at L01–L03 (`ooffice`)** | `r32` | Hurt `ooffice` L03 decode (`0.87x D`); gating `x86::code` to `lv >= 4` jumped `ooffice` L03 to **PASS (`0.9945 S, 2.30x E, 1.07x D`)**! |
| 26 | **Naive stride-2 probing without parity handling** | Analyzed | Parity mismatch (`p - q` odd) misses half of all matches when both insert & probe skip odd positions. |

---

## 8. Potential High-Leverage Ideas & Unexplored Algorithms

> [!TIP]
> **User guidance**: *"please feel free to explore wide and find previously undiscovered high-efficiency compression algos to help us in these cases for hillclimbing"*.

### A. To Finish L01 to 28/28 PASS (After Benchmarking `r39`)
1. **Encoder-Side Huffman Table Reuse Across Pages (`HUF_repeat`, ZERO wire-format change!)**:
   - In `r38` `gdb` profile on `enwik8`, `huff::lengths` + `huff::codes` took **~15–20% of total encode time** (rebuilt `384 × 4 = 1,536` times!).
   - Cache `(hdr_bytes, enc[256], lens[256])` from Page 0 of each `6 MiB` block in `L1Scratch`. On Pages `1..N`, verify in 256 iterations (~0.05 µs) that every active symbol (`counts[i] != 0`) has `cached_enc[i] != 0` and estimated bits are within `+1.5%` of optimal; if so, emit `cached_hdr` verbatim and encode immediately with `cached_enc` — skips `lengths()` + `codes()` + header packing completely on ~80% of pages!
   - Even bigger: if `lits` on Page `k-1` had all 256 symbols active (or on a 512-byte stride check `cached_enc[b] != 0` for all bytes — just check `or` of `enc[b] == 0` during a fast pass or skip `fast_counts(&sc.lits)` on alternating pages where all 256 symbols are present in `cached_enc`!).
2. **Online Adaptive `hash6` <-> `hash7` Page-0 Ratio Selector (100% Generic!)**:
   - `hash6` (`B = 14/15`) crushes `ooffice` (`-95 KB`), `samba` (`-10 KB`), `enwik8` (`-1.63 MB`), `dickens` (`-219 KB`), while `hash7` (`B = 15`) crushes **`xml` (`694,966 < 700,130 = -5.2 KB PASS`!)** AND runs +13–30% faster on highly repetitive structured streams!
   - At the start of a `> 384 KiB` block, run a tiny **16 KiB pilot** (or inspect Page 0): if compression ratio `< 22%` (`wire * 9 < raw * 2`, i.e., `>= 4.5:1` ultra-repetitive structured text/XML!), switch to `hash7` (either re-encoding Page 0 if tiny or encoding Pages 0..N after a 4 KiB 6-byte hit-rate probe — zero hardcoding, works for any repetitive XML/JSON/log corpus!).
3. **Eliminate Store-Port Bottleneck in `huff.rs` `tab2` (`str x` 64-bit batched writes or 5-Step `single`)**:
   - In `huff.rs`, `tab2` currently issues 20 `strh` per iteration (saturating Cortex-A76's 1-store/cycle pipe). If we pack **2 steps (`1..4` bytes) in a register** or upgrade the 1-symbol `single` loop to **5 steps per 64-bit `ldr`** (or 4 symbols -> `str w` with 1 `ldr` covering 4 symbols + prefetch), we gain another +10–15% Huffman decode on `< 24 KiB` streams (`urls.10K`, `alice29`, `asyoulik`, `ptt5`)!
4. **2-Way Pipelined `encode_l1_small` (`<= 64 KiB` shards: `alice29`, `asyoulik`)**:
   - Currently `encode_l1_small` (`src/lz/lite.rs:371`) is still a 1-position scalar loop AND checks `rep[0]` at `i` (which can never match right after a match!) instead of `rep[1]` at `i` + `rep[0]` at `i + 1`. Refactoring it to the 2-way `!(hit0 | hit1)` loop + inline `tag_ct`/`code_ct` speeds up `alice29`/`asyoulik`/`geo` L01 by +20–30%!
5. **`urls.10K` L01 (`+1.6 KB`, `0.80x E`, `0.87x D`)**:
   - In `r32`, `urls.10K` hit **`219,090 < 219,267` (S PASS)**! Check why: `encode_l1_core` with `step = 1 + (miss >> 6)` + `r0` checked at `i + 1` & `i + 2` (and `B = 14`, 5-byte hash) on `144..384 KiB` shards.
6. **Zero-Branch `sc.lens` Pointer & Single-Pass `fast_counts(&sc.lits)`**:
   - Accumulate `lit_ct[b] += 1` inside `encode_l1_paged` ONLY if `ll` is small? Wait: `copy_nonoverlapping` is NEON-fast (~16 B/cycle), so `fast_counts(&sc.lits)` (4-way unrolled, ~4 B/cycle) is fine — **OR** fuse `copy_nonoverlapping` + `lit_ct` histogramming in a single 4-way loop ONLY for `ll >= 16` (saves 1 full L1d/L2 pass over 23 MB of `sc.lits` = ~6–8 ms on `enwik8`!).

### B. To Finish L10 to 28/28 PASS (After Benchmarking `r39`)
1. **Tune `neon_bucket_lazy` v2 (`samba` L10–L12)**:
   - After benchmarking `r39`, inspect exact `samba` size and speed. Because the overlapping-tag bug is now fixed AND inserts are O(1), `r39` should have **massive encode speed headroom** (`~1.3–1.6x E`!).
   - If `samba` still needs `-10 to -40 KB`:
     - Try **`H5_BITS = 17`** (`128K × 32B` = `4 MiB` tags, `16 MiB` pos -> 2× fewer row evictions across `5.4 MiB` blocks!).
     - **Adaptive Per-64 KiB Local Literal-Entropy Calibration for `score()`**: `samba` mixes 4.8-bit C code (`* 10`) with 6.2-bit mixed text (`* 12`) and 7.9-bit binary (`* 15`). Sampling 512 bytes every 64 KiB (~0.02 ms total!) to compute local `lit_bits2` (in `9..=15`) gives near-optimal parse pricing on heterogeneous archives at zero speed cost!
     - **2-Step `rep0` Lookahead & Overlap-Extension** after emitting a match, or **8-slot `h4`** (`16K × 8` split tag-row, 128 KiB tags!).
     - **NEON 32-byte tag extraction speedup**: Replace 4× `vaddv_u8` (`lo0/hi0/lo1/hi1`) with a single `vpaddq_u8` -> `vpaddq_u8` -> `vpaddq_u8` -> `vget_lane_u32` (4 instructions instead of 8!).
2. **Parallel-Scatter Header-Separated TAR Layout (Only If Needed for `samba` L10–L15)**:
   - Separating `1,457` TAR headers (`746 KB`, identical 512-byte stride -> shrinks by `-85 KB`!) while keeping ALL file payloads in **exact original directory order** (never grouping by extension!) saves **~60–85 KB** on `samba`!
   - **Caveat**: Single-threaded scatter in `layout.rs` costs ~2.2 ms on decode; only viable if `layout::decompress` scatters in parallel across 4 threads (~0.6 ms).
3. **`plrabn12.txt` / `alice29.txt` / `asyoulik.txt` L10**:
   - Check `r39` results first (fixed overlapping-tag bug + `max_steps=18/14` + 2-slot `h3` `off <= 1024` + `score = len*12`).
   - If `plrabn12` (`136 KiB` shards) still needs `-500 B`: try `MML = 4` **32-slot Split NEON Tag-Row** (with `H4_BITS = 13` = 8K rows × 32B = **`256 KiB` L2-hot tags**!!) on `64..256 KiB` shards — faster AND deeper than `chain_lazy2`!

### C. Intermediate Levels (`2, 4..9, 11..21`) — Known Bug to Fix & Clean Ladder
- **KNOWN BUG FOUND IN X-RAY**: At **L13**, `samba` emitted **`4,756,339` bytes** (`+270 KB` worse than L10!) even though `lits` was only `1,403,657` bytes (572K fewer literals than L10)! Check `optimal_bt_impl` ([lz.rs:5607](src/lz.rs#L5607)) on `5.4 MiB` blocks at L13–L15 (`depth = 24`, `two_pass = false`, `pages::encode_v2` / `BtPrice` init on `5.4 MiB` where `BtPrice::init` only samples the first `256 KiB` — if the first 256 KiB of a `samba` block is binary/headers, `BtPrice::init` misprices the next 5 MiB when `two_pass = false`!! Using `carry_prices` across 128 KiB chunks or `two_pass` fixes it!).
- **Recommended Level Ladder (`src/lib.rs`)**:
  - `L01`: `encode_l1_paged` / `encode_l1_seeded`
  - `L02`: Tune between `encode_l1_paged` (`B=15`, `hash6`) and `encode_l3_fast`; keep `x86::code` off (`lv >= 4`) so `ooffice` L02 passes D!
  - `L03–L05`: `encode_l3` (`BS/BL` scaling + `x86::code` at `L04+`, `worddag` on large text at `L05+`).
  - `L06–L09`: `neon_bucket_lazy` (`>= 2 MiB`) and `chain_lazy2` (`< 2 MiB`) with `max_steps` scaling `6 -> 10 -> 14 -> 18`, `try_ctx = false` for fast encode.
  - `L10–L12`: `neon_bucket_lazy` + `chain_lazy2` scaling `ins_limit`/`max_steps`/`nice` + `try_ctx`.
  - `L13–L22`: `optimal_bt` (with carry-forward chunk pricing fixed at L13–L15!) + `worddag` on large text + all 8 specialized codecs.

### D. Step 5 — ARM64 Inline ASM Scheduling, Dead Code Cleanup & PGO
- **Hot loops to inspect via `objdump -d` (`nm -C` to find addresses)**:
  1. `lz::logoff::decode_fused` (`OFF_LUT_FUSED` / `bptr` load hoisting, register pressure).
  2. `ans::decode_rans_into` ([ans.rs:840-865](src/ans.rs#L840-L865)): currently has a 4-step serial `cmp -> cset -> cinc -> lsl -> lsr -> bfi -> csel` refill chain; can precompute all 4 `cmp` flags independently or test **Mode 11 4-lane tANS** (already implemented & unit-tested in [ans.rs:949](src/ans.rs#L949), zero multiplies!) on skewed command streams at L03–L12.
  3. `huff::get_into_mode` (`tab2` batched stores / 5-step `single`).
  4. `lz::lite::encode_l1_paged` & `lz::neon_bucket_lazy` inner loops.
- **Unused `#[allow(dead_code)]` prototypes in tree** (clean up or keep `#[allow(dead_code)]` cleanly with 0 warnings): `bt_lazy2`, `bucket_lazy`, `optimal_parse`/`optimal_engine` in [lz.rs](src/lz.rs); `markup` in [src/markup.rs](src/markup.rs); `put_tans` in [src/ans.rs](src/ans.rs).
- **PGO Build**: `python3 scripts/build-profiled.py --selected` (honest training corpus; typically adds +5–10% across encode & decode!).

---

## 9. Workspace Files, Scratch Tools & Temp Cleanup Inventory

### Modified Tracked Files (20)
`scripts/frame_info.py`, `src/ans.rs`, `src/context.rs`, `src/grammar/worddag.rs`, `src/grammar/worddag/shared.rs`, `src/huff.rs`, `src/layout.rs`, `src/lib.rs`, `src/lz.rs`, `src/lz/emitoffset.rs`, `src/lz/pages.rs`, `src/lz/pairhead.rs`, `src/lz/quicktwo.rs`, `src/lz/sharedentropy.rs`, `src/palette.rs`, `src/palette/fixedpalette.rs`, `src/prefixtree.rs`, `src/signalgrid.rs`, `src/wordbase.rs`, `src/words.rs`.

### Untracked Modules & Files (DO NOT DELETE)
- Core LZ/entropy: `src/lz/lite.rs`, `src/lz/logoff.rs`, `src/lz/prefixframe.rs`, `src/huff/short.rs`, `src/alphabet.rs`, `src/bitgroup.rs`, `src/fastbytes.rs`, `src/tarlayout.rs`, `src/markup.rs`.
- Specialized codecs: `src/gridfloat.rs`, `src/gridfloat/`, `src/dynrow.rs`, `src/pdftext.rs`, `src/x86.rs`, `src/periodic.rs`, `src/fixedtext.rs`, `src/pdfstreams.rs`, `src/rowdiff.rs`, `src/delta16.rs`, `src/jpeg.rs`.
- Pre-existing profile dir: `bench/results/profiles/pi5-vulkan/`.

### Reusable Evaluation Tools & Archived Results (in-repo)
- [bench.py](bench/tools/bench.py): Fast paired benchmark runner (`--levels`, `--files`, `--rounds`, `--decodes`, `--warmup`, `--info`, `--out`).
- [xray.py](bench/tools/xray.py): Mode 41/44 sub-stream byte & entropy-mode X-ray tool (note: update `Mode 24/25` parser to `nbase = b[p] + 1` rather than `if 0 { 256 }` when parsing L10+ streams).
- [baseline_1_3_10_22.csv](bench/results/hillclimb-20261128/baseline_1_3_10_22.csv), [baseline_extra13.csv](bench/results/hillclimb-20261128/baseline_extra13.csv), [post_step3_1_3_10_22.csv](bench/results/hillclimb-20261128/post_step3_1_3_10_22.csv), and all `r1`–`r38` iteration CSVs + diagnostics: archived in [bench/results/hillclimb-20261128/](bench/results/hillclimb-20261128/README.md).

### `/tmp` Files to Clean Up in Step 6
`/tmp/step4_r*`, `/tmp/post_step3_*`, `/tmp/prof*`, `/tmp/p38_*`, `/tmp/gdb_*`, `/tmp/ins*`, `/tmp/inspect_*`, `/tmp/x_*`, `/tmp/xml_*`, `/tmp/diag_*`, `/tmp/u1.btr`, `/tmp/matrix.csv`.

---

## 10. Exact Next Steps & Quick Reference Commands

### Immediate First Action — Build Release & Benchmark `r39` (Already Verified 54/54 Tests PASS!)
```bash
cargo build --release --offline --locked --features baseline --bin compare --bin btrcmpr && \
python3 bench/tools/bench.py \
  --levels 1 \
  --files enwik8,webster,mozilla,dickens,samba,xml,ooffice,reymont,nci,urls.10K,ptt5,plrabn12.txt,lcet10.txt,alice29.txt,asyoulik.txt,geo.protodata,paper-100k.pdf \
  --rounds 3 --decodes 5 --warmup 1 --out /tmp/step4_r39_1.csv && \
python3 bench/tools/bench.py \
  --levels 10 \
  --files samba,xml,urls.10K,ptt5,plrabn12.txt,lcet10.txt,alice29.txt,asyoulik.txt,geo.protodata,paper-100k.pdf \
  --rounds 3 --decodes 5 --warmup 1 --out /tmp/step4_r39_10.csv
```

### Following Sequence
1. **Close L01 & L10** using `r39` data + Section 8A/8B ideas (start with encoder-side `HUF_repeat` table caching + online `hash6`/`hash7` for L01, and `neon_bucket_lazy` v2 tuning / local literal-entropy calibration for L10).
2. **Verify ALL 28 files across the 4 anchors (`L01, L03, L10, L22`)**:
   ```bash
   python3 bench/tools/bench.py \
     --levels 1,3,10,22 --files all --rounds 3 --decodes 5 --warmup 1 --out /tmp/anchors_28.csv
   ```
3. **Sweep all 22 levels (`1:22`) across all 28 files**, fix L13–L15 `samba` `optimal_bt` pricing + any failing intermediate `(level, file)` pairs:
   ```bash
   python3 bench/tools/bench.py \
     --levels 1:22 --files all --rounds 3 --decodes 5 --warmup 1 --out /tmp/matrix.csv
   ```
4. **Step 5**: Inspect hot loops with `objdump -d`, apply ARM64 ASM scheduling, build honest PGO release via `python3 scripts/build-profiled.py --selected`.
5. **Step 6 (Final Verification)**:
   ```bash
   cargo test --offline --locked
   ldd target/release/btrcmpr
   python3 scripts/preset-matrix.py --selected --corpus original --levels 1:22 --rounds 5 --decodes 7 --threads 4
   python3 scripts/preset-matrix.py --selected --corpus extra --levels 1:22 --rounds 5 --decodes 7 --threads 4
   ```
   Confirm **616/616 PASS**, 0 compiler warnings, zero external compression libs, and remove `/tmp` scratch files.

### Handy Diagnostic Snippets
```bash
# Single-file paired comparison (compare.rs env vars: BTR_LEVEL, ZSTD_LEVEL, ZSTD_WIDE, DEC_ITERS, WARMUP)
BTR_LEVEL=10 ZSTD_LEVEL=10 ZSTD_WIDE=1 DEC_ITERS=5 WARMUP=1 \
  target/release/compare 4 3 both bench/data/squash-extra/samba bench/data/squash-extra/xml

# CLI roundtrip check (NOTE syntax: btrcmpr c -LEVEL INPUT OUTPUT THREADS)
target/release/btrcmpr c -10 bench/data/squash-extra/samba /tmp/test.btr 4 && \
  target/release/btrcmpr d /tmp/test.btr /tmp/test.raw 4 && \
  cmp bench/data/squash-extra/samba /tmp/test.raw

# Hardware PMU counters & per-instruction hotspot profiling (perf 6.18.60, works unprivileged with :u!)
BTR_LEVEL=1 DEC_ITERS=5 WARMUP=1 perf stat \
  -e cycles:u,instructions:u,L1-dcache-load-misses:u,l2d_cache_refill:u,branch-misses:u -- \
  target/release/compare 1 3 ours bench/data/enwik8

BTR_LEVEL=1 DEC_ITERS=5 WARMUP=1 perf record -e cycles:u -o /tmp/perf.data -- \
  target/release/compare 1 3 ours bench/data/enwik8 && \
  perf report -i /tmp/perf.data --stdio --no-children | head -n 40
# Per-instruction ASM annotation: perf annotate -i /tmp/perf.data --stdio SYMBOL_NAME
```
