#!/usr/bin/env python3
"""X-ray Mode 41 / Mode 44 sub-stream byte breakdown and entropy mode distribution."""
import os, struct, subprocess, sys, tempfile
from collections import Counter
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "scripts"))
from corpus import INPUTS

def skip_var(buf, p):
    v = sh = 0
    while True:
        b = buf[p]; p += 1
        v |= (b & 127) << sh
        if b < 128: return p, v
        sh += 7

def skip_ans(buf, p):
    start = p
    n = struct.unpack_from("<I", buf, p)[0]; p += 4
    m = buf[p]; p += 1
    if m == 0:
        return p + n, m, n, (p + n) - start
    if m == 1:
        return p + 1, m, n, (p + 1) - start
    if m == 10:
        flag = buf[p]; p += 1
        if flag < 128:
            nb = flag + 1
            na = sum(bin(x).count("1") for x in buf[p:p+nb])
            p += nb + (na + 1) // 2
        else:
            p += 128
        for _ in range(4):
            p, nb = skip_var(buf, p)
            p += (nb + 7) // 8
        return p, m, n, p - start
    if m in (2, 3):
        # Compact rANS table: count (u16) + entries? Let's just return m!
        return None, m, n, 0
    return None, m, n, 0

def inspect_file(name, lv):
    with tempfile.NamedTemporaryFile(suffix=".btr", delete=False) as tf:
        tp = tf.name
    try:
        subprocess.run(
            [str(ROOT / "target/release/btrcmpr"), "c", f"-{lv}", str(ROOT / INPUTS[name].path), tp, "4"],
            check=True, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
        )
        data = open(tp, "rb").read()
    finally:
        os.unlink(tp)
    raw, word = struct.unpack_from("<QI", data, 8)
    limit = word & 0x7FFFFFFF
    p = 20
    if word >> 31:
        count = struct.unpack_from("<I", data, p)[0]; p += 4
        sizes = []
        for _ in range(count):
            p, sz = skip_var(data, p); sizes.append(sz)
        pieces = struct.unpack_from("<I", data, p)[0]; p += 4
        for _ in range(pieces):
            p, _ = skip_var(data, p); p, _ = skip_var(data, p)
    else:
        count = (raw + limit - 1) // limit
    totals = Counter()
    modes = {k: Counter() for k in ("tags", "offs", "lens", "lits")}
    raws = Counter()
    pages = 0
    for _ in range(count):
        bl = struct.unpack_from("<I", data, p)[0]; p += 4
        b = data[p:p+bl]; p += bl
        if b[0] == 41 and b[1] == 2:
            q = 2
            while q < len(b):
                praw, pwlen = struct.unpack_from("<II", b, q); q += 8
                pw = b[q:q+pwlen]; q += pwlen
                pages += 1
                if pw[0] == 44:
                    minb = pw[1]; log_len = bool(minb & 0x80)
                    r = 2
                    for k in ("tags", "offs", "lens", "lits"):
                        nr, m, un, cl = skip_ans(pw, r)
                        modes[k][m] += 1
                        raws[k] += un
                        if nr is None:
                            totals["unparsed"] += pwlen - r
                            break
                        totals[k] += cl
                        r = nr
                    else:
                        blen = struct.unpack_from("<I", pw, r)[0]; r += 4
                        totals["bits"] += blen + 4; r += blen
                        if log_len:
                            lblen = struct.unpack_from("<I", pw, r)[0]; r += 4
                            totals["lbits"] += lblen + 4; r += lblen
        elif b[0] == 44:
            pages += 1
            minb = b[1]; log_len = bool(minb & 0x80)
            r = 2
            for k in ("tags", "offs", "lens", "lits"):
                nr, m, un, cl = skip_ans(b, r)
                modes[k][m] += 1
                raws[k] += un
                if nr is None:
                    totals["unparsed"] += len(b) - r
                    break
                totals[k] += cl
                r = nr
            else:
                blen = struct.unpack_from("<I", b, r)[0]; r += 4
                totals["bits"] += blen + 4; r += blen
                if log_len:
                    lblen = struct.unpack_from("<I", b, r)[0]; r += 4
                    totals["lbits"] += lblen + 4; r += lblen
    print(f"L{lv:02d} {name:10s} tot={len(data):10d} blks={count:2d} pages={pages:3d} | "
          f"tags={totals['tags']:7d}({raws['tags']:7d}) offs={totals['offs']:7d} "
          f"lens={totals['lens']:6d} lits={totals['lits']:8d}({raws['lits']:8d}) "
          f"bits={totals['bits']:7d} lbits={totals['lbits']:5d} unp={totals['unparsed']:7d}")
    print(f"    modes: tags={dict(modes['tags'])} offs={dict(modes['offs'])} lens={dict(modes['lens'])} lits={dict(modes['lits'])}")

for name in ["enwik8", "webster", "dickens", "samba", "xml", "ooffice"]:
    inspect_file(name, 1)
