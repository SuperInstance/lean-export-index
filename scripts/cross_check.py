#!/usr/bin/env python3
"""Independent cross-check of the Rust index against a straightforward Python
walk of the 1 MiB prefix (record ordinals, kinds, lines, byte offsets/lengths
and full dependency-edge sets for a seeded random sample of declarations).
"""
import json
import os
import random
import subprocess

HERE = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
PRE = os.environ.get("PREFIX_DIR", os.path.join(HERE, "..", "..", "m4-scratch"))
NDJSON = os.path.join(PRE, "export-head.ndjson")
BIN = os.path.join(HERE, "target", "release", "lean-export-index")
IDX = os.path.join(HERE, "logs", "export-head.idx")

names = {}
exprs = {}
decls = []
byte_offsets = {}
off = 0
with open(NDJSON, "rb") as f:
    for ln, raw in enumerate(f, 1):
        byte_offsets[ln] = off
        off += len(raw)
        s = raw.strip()
        if not s:
            continue
        try:
            o = json.loads(s)
        except Exception:
            continue
        if "meta" in o:
            continue
        if "in" in o:
            names[o["in"]] = o
            continue
        if "ie" in o:
            exprs[o["ie"]] = o
            continue
        if "il" in o:
            continue
        for k in ("thm", "def", "inductive", "axiom", "quot", "opaque"):
            if k in o:
                decls.append((ln, raw.rstrip(b"\n"), k, o[k]))


def resolve(nid):
    parts = []
    while nid:
        r = names[nid]
        if "str" in r:
            parts.append(r["str"]["str"])
            nid = r["str"]["pre"]
        else:
            parts.append(str(r["num"]["i"]))
            nid = r["num"]["pre"]
    return ".".join(reversed(parts))


const2rec = {}
rec_primary = []
for idx, (ln, line, k, d) in enumerate(decls):
    if k == "inductive":
        for t in d["types"]:
            const2rec[t["name"]] = idx
        for c in d["ctors"]:
            const2rec[c["name"]] = idx
        for r in d["recs"]:
            const2rec[r["name"]] = idx
        rec_primary.append(resolve(d["types"][0]["name"]))
    else:
        const2rec[d["name"]] = idx
        rec_primary.append(resolve(d["name"]))


def roots(d, k):
    if k == "inductive":
        out = []
        for t in d["types"]:
            out.append(t["type"])
        for c in d["ctors"]:
            out.append(c["type"])
        for r in d["recs"]:
            out.append(r["type"])
            for rule in r.get("rules", []):
                out.append(rule["rhs"])
        return out
    out = [d["type"]]
    if "value" in d:
        out.append(d["value"])
    return out


def children(o):
    if "app" in o:
        return (o["app"]["fn"], o["app"]["arg"])
    if "lam" in o:
        return (o["lam"]["type"], o["lam"]["body"])
    if "forallE" in o:
        return (o["forallE"]["type"], o["forallE"]["body"])
    if "letE" in o:
        return (o["letE"]["type"], o["letE"]["value"], o["letE"]["body"])
    if "proj" in o:
        return (o["proj"]["struct"],)
    if "mdata" in o:
        return (o["mdata"]["expr"],)
    return ()


def expected_edges(idx, k, d):
    stack = list(roots(d, k))
    seen = set()
    targets = set()
    while stack:
        e = stack.pop()
        if e in seen:
            continue
        seen.add(e)
        o = exprs[e]
        if "const" in o:
            t = const2rec.get(o["const"]["name"])
            if t is not None and t != idx:
                targets.add(t)
        if "proj" in o:
            t = const2rec.get(o["proj"]["typeName"])
            if t is not None and t != idx:
                targets.add(t)
        stack.extend(children(o))
    for fld in ("all",):
        if fld in d:
            for nid in d[fld]:
                t = const2rec.get(nid)
                if t is not None and t != idx:
                    targets.add(t)
    return sorted(targets)


random.seed(7)
sample = sorted(random.sample(range(len(decls)), 40))
mismatches = 0
for idx in sample:
    ln, line, k, d = decls[idx]
    name = rec_primary[idx]
    out = subprocess.run([BIN, "lookup", IDX, name, "--json"], capture_output=True, text=True)
    if out.returncode != 0:
        print("LOOKUP FAILED", idx, name, out.stderr.strip())
        mismatches += 1
        continue
    j = json.loads(out.stdout)
    exp_edges = expected_edges(idx, k, d)
    ok = (
        j.get("found")
        and j["record"] == idx
        and j["line"] == ln
        and j["byte_off"] == byte_offsets[ln]
        and j["byte_len"] == len(line)
        and j["edges"] == exp_edges
        and j["kind"] == k
    )
    if not ok:
        mismatches += 1
        print("MISMATCH", idx, name, j, "expected", (idx, ln, byte_offsets[ln], len(line), exp_edges, k))
print(f"checked {len(sample)} sampled declarations; mismatches {mismatches}")
