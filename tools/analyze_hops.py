#!/usr/bin/env python3
"""Host-side: reconstruct the AFHDS 2A hop table from afhds2a_hops.py output.
Usage: python3 tools/analyze_hops.py logs/afhds2a_hops-*.txt"""
import sys

pts = []
for line in open(sys.argv[1]):
    p = line.split()
    if len(p) == 3 and p[0] == "H":
        pts.append((int(p[1]), int(p[2], 16)))
if len(pts) < 20:
    sys.exit("too few samples (%d)" % len(pts))
t0 = pts[0][0]


def fit(P):
    err = 0.0
    for t, _ in pts:
        x = (t - t0) / P
        err += abs(x - round(x))
    return err / len(pts)


# coarse then fine search for the packet period
best = min((fit(P / 10), P / 10) for P in range(25000, 60001, 5))
P = best[1]
for step in (0.1, 0.01, 0.001):
    P = min((fit(P + k * step), P + k * step) for k in range(-60, 61))[1]
print("packet period: %.3f us (mean phase error %.3f)" % (P, fit(P)))

idx = [(round((t - t0) / P), ch) for t, ch in pts]
for L in range(2, 65):
    table = {}
    ok = True
    for k, ch in idx:
        j = k % L
        if table.setdefault(j, ch) != ch:
            ok = False
            break
    if ok and len(table) == L:
        # align so the table starts at a stable point (lowest channel first is arbitrary; keep k%L order)
        print("hop cycle length:", L)
        print("hop table (in transmit order):", " ".join("%02X" % table[j] for j in range(L)))
        print("as C array: {" + ", ".join("0x%02X" % table[j] for j in range(L)) + "}")
        break
else:
    chs = sorted(set(c for _, c in pts))
    print("no consistent cycle found; distinct channels (%d): %s" % (len(chs), " ".join("%02X" % c for c in chs)))
