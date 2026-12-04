#!/usr/bin/env python3
"""Measure the artifact's Rust line split, test count, and evidence-record count.

Called by `tools/recount-artifact.sh` (never by the push gate, which reads the committed record):

    git ls-files -- '*.rs' | python3 tools/recount-artifact-metrics.py ROOT members.csv

Output is TSV, one `key<TAB>value` per line:

    production.files / production.lines        member source with #[cfg(test)] items removed
    test.files / test.lines / test.functions   test-only paths, inline test items, annotated tests
    nonproduct.files / nonproduct.lines        spec/ evidence harnesses and vendor/
    crate.<name>.production_* / .test_lines    per-crate split
    all.files / all.lines                      the partition total, checked against `wc -l`

**Why a lexer, not a brace counter.** The tree has `#[cfg(test)]` on `use`, `const`, `mod` and on
methods inside production `impl`s; rholang source and JSON live in raw strings that contain braces;
test modules contain `'{'`/`'}'` char literals; and `#[test]` appears in comments and doc comments.
A textual scan miscounts all four. The mask below marks comments and every Rust literal form as
non-code, and attributes are read only where the mask says code.
"""
import os
import re
import sys

ROOT = sys.argv[1] if len(sys.argv) > 1 else "."
MEMBERS = set(sys.argv[2].split(",")) if len(sys.argv) > 2 else set()

CFG_ATTR = re.compile(r"#\s*\[\s*cfg\s*\(")
TEST_ATTR = re.compile(r"#\[\s*(?:tokio::test|wasm_bindgen_test|test)\b")
ITEM_MOD = re.compile(r"\bmod\s+([A-Za-z_][A-Za-z0-9_]*)\s*;")
CHAR_LIT = re.compile(r"'(?:\\x[0-9a-fA-F]{2}|\\u\{[0-9a-fA-F_]+\}|\\.|[^'\\])'")
RAW_PREFIX = re.compile(r"(?:br|rb|r)(#*)(\")")
TEST_PATH_PARTS = ("tests", "benches", "examples")
TEST_ONLY_NAMES = ("property_tests.rs", "test_support.rs")


def mask_code(text):
    """1 = code, 0 = comment/string/char literal."""
    n = len(text)
    mask = bytearray(b"1") * n

    def blank(a, b):
        for k in range(a, min(b, n)):
            mask[k] = 0

    i = 0
    while i < n:
        c = text[i]
        if c == "/" and i + 1 < n and text[i + 1] == "/":
            j = text.find("\n", i)
            j = n if j < 0 else j
            blank(i, j)
            i = j
            continue
        if c == "/" and i + 1 < n and text[i + 1] == "*":
            depth, j = 1, i + 2
            while j < n and depth:
                if text.startswith("/*", j):
                    depth, j = depth + 1, j + 2
                elif text.startswith("*/", j):
                    depth, j = depth - 1, j + 2
                else:
                    j += 1
            blank(i, j)
            i = j
            continue
        # A raw string prefix is a token start; `br"`, `rb"`, `r"`, with hashes.
        if c in "rb" and (i == 0 or not (text[i - 1].isalnum() or text[i - 1] == "_")):
            m = RAW_PREFIX.match(text, i)
            if m:
                close = '"' + "#" * len(m.group(1))
                j = text.find(close, m.end())
                j = n if j < 0 else j + len(close)
                blank(i, j)
                i = j
                continue
        if c == '"':
            j = i + 1
            while j < n:
                if text[j] == "\\":
                    j += 2
                    continue
                if text[j] == '"':
                    j += 1
                    break
                j += 1
            blank(i, j)
            i = j
            continue
        if c == "'":
            m = CHAR_LIT.match(text, i)
            if m:
                blank(i, m.end())
                i = m.end()
            else:
                i += 1
            continue
        i += 1
    return mask


def attr_body(text, mask, start):
    """Return (body_start, body_end, after) for the `cfg( … )` at `start`."""
    p = text.find("(", start)
    if p < 0:
        return None
    depth, j = 0, p
    n = len(text)
    while j < n:
        if mask[j]:
            if text[j] == "(":
                depth += 1
            elif text[j] == ")":
                depth -= 1
                if depth == 0:
                    return p + 1, j, j + 1
        j += 1
    return None


def top_level_parts(inner):
    parts, depth, cur = [], 0, []
    for ch in inner:
        if ch in "([{":
            depth += 1
        elif ch in ")]}":
            depth -= 1
        if ch == "," and depth == 0:
            parts.append("".join(cur).strip())
            cur = []
        else:
            cur.append(ch)
    parts.append("".join(cur).strip())
    return [p for p in parts if p]


def is_test_only(body):
    body = body.strip()
    if body == "test":
        return True
    m = re.fullmatch(r"all\s*\((.*)\)", body, re.S)
    if not m:
        return False
    return "test" in top_level_parts(m.group(1))


def line_start(text, pos):
    return text.rfind("\n", 0, pos) + 1


def extend_item_start(text, start):
    """Include immediately preceding `///` doc lines and `#[…]` attributes."""
    s = start
    while True:
        ls = line_start(text, s)
        if ls == 0:
            return s
        prev_end = ls - 1  # the newline before the current line
        prev_start = text.rfind("\n", 0, prev_end) + 1
        prev = text[prev_start:prev_end].strip()
        if prev.startswith("///") or prev.startswith("#["):
            s = prev_start
            continue
        return s


def item_end(text, mask, start):
    """End of the item at `start`: a semicolon at depth 0 or a balanced brace block."""
    n = len(text)
    par = brack = brace = 0
    i = start
    while i < n:
        if mask[i]:
            ch = text[i]
            if ch == "(":
                par += 1
            elif ch == ")":
                par = max(0, par - 1)
            elif ch == "[":
                brack += 1
            elif ch == "]":
                brack = max(0, brack - 1)
            elif ch == "{":
                brace += 1
            elif ch == "}":
                if brace > 0:
                    brace -= 1
                    if brace == 0 and par == 0 and brack == 0:
                        return i + 1
                else:
                    # A stray `}`: never eat past the enclosing block.
                    return i + 1
            elif ch == ";" and par == 0 and brack == 0 and brace == 0:
                return i + 1
        i += 1
    return n


def removal_spans(text, mask):
    spans = []
    externals = []
    for m in CFG_ATTR.finditer(text):
        s = m.start()
        if mask[s] == 0:
            continue
        body = attr_body(text, mask, s)
        if body is None:
            continue
        b0, b1, after = body
        if not is_test_only(text[b0:b1]):
            continue
        start = extend_item_start(text, s)
        end = item_end(text, mask, after)
        spans.append((start, end))
        mod = ITEM_MOD.search(text[after:end])
        if mod:
            externals.append(mod.group(1))
    spans.sort()
    merged = []
    for a, b in spans:
        if merged and a <= merged[-1][1]:
            merged[-1] = (merged[-1][0], max(merged[-1][1], b))
        else:
            merged.append((a, b))
    return merged, externals


def main():
    files = [p for p in sys.stdin.read().splitlines() if p]
    info = {}
    externals = set()
    for path in files:
        parts = path.split("/")
        top = parts[0]
        base = os.path.basename(path)
        if top in ("spec", "vendor") or top not in MEMBERS:
            cls = "nonproduct"
        elif any(p in TEST_PATH_PARTS for p in parts[:-1]) or base in TEST_ONLY_NAMES:
            cls = "test"
        else:
            cls = "production"
        text = open(os.path.join(ROOT, path), encoding="utf-8", errors="replace").read()
        entry = {"path": path, "top": top, "cls": cls, "lines": text.count("\n")}
        if cls != "nonproduct":
            mask = mask_code(text)
            entry["mask"] = mask
            entry["text"] = text
            entry["test_fns"] = sum(1 for m in TEST_ATTR.finditer(text) if mask[m.start()])
            if cls == "production":
                spans, mods = removal_spans(text, mask)
                entry["spans"] = spans
                entry["removed"] = sum(text[a:b].count("\n") for a, b in spans)
                for mod in mods:
                    d = os.path.dirname(path)
                    externals.add(os.path.join(d, mod + ".rs"))
                    externals.add(os.path.join(d, mod, "mod.rs"))
        info[path] = entry

    for path in externals:
        if path in info and info[path]["cls"] == "production":
            info[path]["cls"] = "test"

    totals = {
        "production": [0, 0],
        "test": [0, 0, 0],
        "nonproduct": [0, 0],
    }
    per_crate = {}
    for path, e in info.items():
        crate = e["top"] if e["top"] in MEMBERS else None
        bucket = per_crate.setdefault(crate, {"production_files": 0, "production_lines": 0,
                                              "test_lines": 0}) if crate else None
        if e["cls"] == "production":
            kept = e["lines"] - e["removed"]
            totals["production"][0] += 1
            totals["production"][1] += kept
            totals["test"][1] += e["removed"]
            if bucket is not None:
                bucket["production_files"] += 1
                bucket["production_lines"] += kept
                bucket["test_lines"] += e["removed"]
        elif e["cls"] == "test":
            totals["test"][0] += 1
            totals["test"][1] += e["lines"]
            if bucket is not None:
                bucket["test_lines"] += e["lines"]
        else:
            totals["nonproduct"][0] += 1
            totals["nonproduct"][1] += e["lines"]
        totals["test"][2] += e.get("test_fns", 0)

    all_files = sum(t[0] for t in totals.values())
    all_lines = sum(t[1] for t in totals.values())
    if all_files != len(files):
        sys.exit(f"recount-artifact-metrics: file partition {all_files} != tracked {len(files)}")
    if not (totals["production"][1] and totals["test"][1] and totals["test"][2]):
        sys.exit(f"recount-artifact-metrics: a bucket is empty — production={totals['production']} "
                 f"test={totals['test']}")

    out = [
        ("production.files", totals["production"][0]),
        ("production.lines", totals["production"][1]),
        ("test.files", totals["test"][0]),
        ("test.lines", totals["test"][1]),
        ("test.functions", totals["test"][2]),
        ("nonproduct.files", totals["nonproduct"][0]),
        ("nonproduct.lines", totals["nonproduct"][1]),
        ("all.files", all_files),
        ("all.lines", all_lines),
    ]
    for crate in sorted(c for c in per_crate if c):
        b = per_crate[crate]
        out.append((f"crate.{crate}.production_files", b["production_files"]))
        out.append((f"crate.{crate}.production_lines", b["production_lines"]))
        out.append((f"crate.{crate}.test_lines", b["test_lines"]))
    for k, v in out:
        print(f"{k}\t{v}")


if __name__ == "__main__":
    main()
