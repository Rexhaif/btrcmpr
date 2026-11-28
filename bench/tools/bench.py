#!/usr/bin/env python3
"""Fast diagnostic benchmark runner for all 28 Squash files."""
import argparse, csv, os, statistics, subprocess, sys, tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "scripts"))
from corpus import INPUTS

p = argparse.ArgumentParser()
p.add_argument("--bin", default=str(ROOT / "target/release/compare"))
p.add_argument("--cli", default=str(ROOT / "target/release/btrcmpr"))
p.add_argument("--levels", default="1,3,10,22")
p.add_argument("--files", default="all")
p.add_argument("--rounds", type=int, default=3)
p.add_argument("--decodes", type=int, default=5)
p.add_argument("--warmup", type=int, default=1)
p.add_argument("--info", action="store_true")
p.add_argument("--out", type=Path)
args = p.parse_args()

levels = []
for part in args.levels.split(","):
    if ":" in part:
        a, b = map(int, part.split(":"))
        levels.extend(range(a, b + 1))
    else:
        levels.append(int(part))

if args.files == "all":
    files = sorted(INPUTS.keys(), key=lambda k: INPUTS[k].size)
else:
    files = args.files.split(",")

if args.info:
    sys.path.insert(0, str(ROOT / "scripts"))
    import frame_info

results = []
for lv in levels:
    passed = 0
    s_pass = e_pass = d_pass = 0
    tot_btr_sz = tot_zstd_sz = 0
    tot_btr_enc = tot_zstd_enc = 0.0
    tot_btr_dec = tot_zstd_dec = 0.0
    print(f"\n=== LEVEL {lv} ===")
    print(f"{'file':16s} {'raw':>10s} {'btr_sz':>10s} {'zstd_sz':>10s} {'sz_rat':>7s} {'enc_x':>7s} {'dec_x':>7s} {'status':>6s} {'mode'}")
    for name in files:
        inp = INPUTS[name]
        fpath = ROOT / inp.path
        with tempfile.NamedTemporaryFile(suffix=".csv", delete=False) as tf:
            tcsv = tf.name
        env = dict(
            os.environ,
            ZSTD_LEVEL=str(lv),
            BTR_LEVEL=str(lv),
            ZSTD_WIDE="1",
            WARMUP=str(args.warmup),
            TRIALS_CSV=tcsv,
            DEC_ITERS=str(args.decodes),
        )
        try:
            subprocess.run(
                [args.bin, "4", str(args.rounds), "both", str(fpath)],
                env=env, check=True, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, cwd=ROOT
            )
            with open(tcsv) as f:
                rows = list(csv.DictReader(f))
        finally:
            os.unlink(tcsv)
        btr = [r for r in rows if r["codec"] == "btrcmpr"]
        zst = [r for r in rows if r["codec"] == "zstd"]
        bsz = int(btr[0]["compressed_bytes"])
        zsz = int(zst[0]["compressed_bytes"])
        benc = statistics.median(float(r["compress_seconds"]) for r in btr)
        zenc = statistics.median(float(r["compress_seconds"]) for r in zst)
        bdec = statistics.median(float(r["decompress_seconds"]) for r in btr)
        zdec = statistics.median(float(r["decompress_seconds"]) for r in zst)
        so = bsz < zsz
        eo = benc < zenc
        do = (zdec / bdec) >= 0.95
        ok = so and eo and do
        s_pass += so; e_pass += eo; d_pass += do; passed += ok
        tot_btr_sz += bsz; tot_zstd_sz += zsz
        tot_btr_enc += benc; tot_zstd_enc += zenc
        tot_btr_dec += bdec; tot_zstd_dec += zdec
        fl = ("" if so else "S") + ("" if eo else "E") + ("" if do else "D")
        mode_str = ""
        if args.info:
            with tempfile.NamedTemporaryFile(suffix=".btr", delete=False) as af:
                apath = af.name
            try:
                subprocess.run([args.cli, "c", f"-{lv}", str(fpath), apath, "4"], check=True, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
                inf = frame_info.inspect(apath)
                reps = ",".join(f"{r['tag']}:{r['blocks']}" for r in inf["representations"])
                lay = f" lay={inf['layout_pieces']}" if inf["layout_pieces"] else ""
                mode_str = f"[{reps}{lay}]"
            finally:
                os.unlink(apath)
        print(f"{name:16s} {inp.size:10d} {bsz:10d} {zsz:10d} {bsz/zsz:7.4f} {zenc/benc:6.2f}x {zdec/bdec:6.2f}x {fl or 'PASS':>6s} {mode_str}", flush=True)
        results.append(dict(level=lv, file=name, raw=inp.size, btr_sz=bsz, zstd_sz=zsz, btr_enc=benc, zstd_enc=zenc, btr_dec=bdec, zstd_dec=zdec, pass_all=int(ok), flags=fl or "PASS", mode=mode_str))
    print(f"--- L{lv:02d} SUMMARY: PASS={passed}/{len(files)} (S={s_pass}, E={e_pass}, D={d_pass}) | tot_sz={tot_btr_sz/tot_zstd_sz:.4f} tot_enc={tot_zstd_enc/tot_btr_enc:.2f}x tot_dec={tot_zstd_dec/tot_btr_dec:.2f}x ---")

if args.out:
    with args.out.open("w", newline="") as f:
        w = csv.DictWriter(f, fieldnames=list(results[0].keys()))
        w.writeheader()
        w.writerows(results)
