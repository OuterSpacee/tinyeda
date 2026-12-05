"""Open what tinyeda writes in KiCad itself and compare.

usage: python bench/kicad_check.py [--kicad PATH/kicad-cli] [--bin PATH] [--runs N] [--keep DIR]

Needs KiCad (its `kicad-cli` program; found on PATH, in the usual install folders, or given with
--kicad) and a release build of tinyeda. Only the Python standard library is used. For every
example it runs `tinyeda build` and then lets KiCad

  1. load the board and run its design rule check with all severities, zones refilled, and the
     schematic-to-board parity test;
  2. load the schematic and run its electrical rule check;
  3. make a netlist from the schematic, a drill file, a position file and board statistics,
     which are compared with tinyeda's own netlist, drill file, pick-and-place file and summary.

A check that passes everything proves little, so damaged copies of one example are checked as
well: KiCad has to object to each of them. The report is written to bench/kicad.md.
"""
import argparse
import atexit
import csv
import io
import json
import os
import re
import shutil
import statistics
import subprocess
import sys
import tempfile
import time

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
# tinyeda puts the board's top-left corner at this point of the KiCad page (src/kicad.rs)
OX, OY = 50.0, 50.0


def find_kicad(given):
    if given:
        return given
    found = shutil.which("kicad-cli")
    if found:
        return found
    places = []
    for base in (os.environ.get("ProgramFiles"), os.environ.get("ProgramW6432"), "D:\\Program Files", "D:\\"):
        if base and os.path.isdir(os.path.join(base, "KiCad")):
            for v in sorted(os.listdir(os.path.join(base, "KiCad")), reverse=True):
                places.append(os.path.join(base, "KiCad", v, "bin", "kicad-cli.exe"))
    places += ["/Applications/KiCad/KiCad.app/Contents/MacOS/kicad-cli", "/usr/bin/kicad-cli", "/usr/local/bin/kicad-cli"]
    for p in places:
        if os.path.isfile(p):
            return p
    sys.exit("kicad-cli not found: install KiCad or pass --kicad PATH")


def run(cmd, cwd):
    return subprocess.run(cmd, cwd=cwd, capture_output=True, text=True, encoding="utf-8", errors="replace")


def timed(cmd, cwd, runs):
    times = []
    for _ in range(runs):
        t0 = time.perf_counter()
        run(cmd, cwd)
        times.append(time.perf_counter() - t0)
    return statistics.median(times) if times else None


def sexpr(text):
    """A KiCad s-expression as nested lists of strings."""
    tokens = re.findall(r'\(|\)|"(?:[^"\\]|\\.)*"|[^\s()]+', text)
    stack = [[]]
    for t in tokens:
        if t == "(":
            stack.append([])
        elif t == ")":
            done = stack.pop()
            stack[-1].append(done)
        else:
            stack[-1].append(t[1:-1].replace('\\"', '"').replace("\\\\", "\\") if t.startswith('"') else t)
    return stack[0][0]


def child(node, name):
    return next((c for c in node if isinstance(c, list) and c and c[0] == name), None)


def kicad_nets(path):
    """Net name -> set of 'REF.pin name', from KiCad's netlist; unconnected pins left out."""
    tree = sexpr(open(path, encoding="utf-8").read())
    nets = {}
    for net in child(tree, "nets")[1:]:
        name = child(net, "name")[1]
        if name.startswith("unconnected-("):
            continue
        pins = set()
        for node in net:
            if isinstance(node, list) and node[0] == "node":
                # KiCad writes the pin function as NAME_NUMBER; tinyeda names the pin only
                pin, fn = child(node, "pin")[1], child(node, "pinfunction")
                label = fn[1] if fn else pin
                if label.endswith("_" + pin):
                    label = label[: -len(pin) - 1]
                pins.add(child(node, "ref")[1] + "." + label)
        nets[name] = pins
    return nets


def tinyeda_nets(binary, eda):
    d = json.loads(run([binary, "netlist", eda, "--format", "json"], ROOT).stdout)
    off_board = {p["ref"] for p in d["parts"] if p["package"] == "VIRTUAL"}
    nets = {}
    for n in d["nets"]:
        pins = {p for p in n["pins"] if p.split(".")[0] not in off_board}
        if pins:
            nets[n["name"]] = pins
    return nets


def drill_hits(path):
    """(x, y, diameter) of every hole in an Excellon file, in mm."""
    tools, cur, hits = {}, None, []
    for line in open(path, encoding="utf-8", errors="replace"):
        line = line.strip()
        m = re.fullmatch(r"T(\d+)C([\d.]+)", line)
        if m:
            tools[m.group(1)] = float(m.group(2))
            continue
        m = re.fullmatch(r"T(\d+)", line)
        if m:
            cur = m.group(1)
            continue
        m = re.fullmatch(r"X(-?[\d.]+)Y(-?[\d.]+)", line)
        if m and cur in tools:
            hits.append((float(m.group(1)), float(m.group(2)), tools[cur]))
    return hits


def same_points(a, b, tol=0.002):
    """Number of entries of `a` without a partner in `b` plus entries of `b` left over."""
    left = list(b)
    missing = 0
    for p in a:
        k = next((i for i, q in enumerate(left) if all(abs(x - y) <= tol for x, y in zip(p, q))), None)
        if k is None:
            missing += 1
        else:
            left.pop(k)
    return missing + len(left)


def mm(s):
    return float(str(s).split()[0])


def check(kicad, d, name, parity=True):
    """Run KiCad's two checks in a build directory; returns counts and the raw findings."""
    cmd = [kicad, "pcb", "drc", "--format", "json", "--severity-all", "--refill-zones", "-o", "kicad-drc.json", name + ".kicad_pcb"]
    if parity:
        cmd.insert(5, "--schematic-parity")
    r1 = run(cmd, d)
    r2 = run([kicad, "sch", "erc", "--format", "json", "--severity-all", "-o", "kicad-erc.json", name + ".kicad_sch"], d)
    out = {"loaded": os.path.isfile(os.path.join(d, "kicad-drc.json")) and os.path.isfile(os.path.join(d, "kicad-erc.json"))}
    if not out["loaded"]:
        out["log"] = (r1.stdout + r1.stderr + r2.stdout + r2.stderr).strip()[-400:]
        return out
    drc = json.load(open(os.path.join(d, "kicad-drc.json"), encoding="utf-8"))
    erc = json.load(open(os.path.join(d, "kicad-erc.json"), encoding="utf-8"))
    ev = [v for s in erc.get("sheets", []) for v in s.get("violations", [])]
    out.update(
        drc_errors=sum(v["severity"] == "error" for v in drc["violations"]),
        drc_warnings=sum(v["severity"] != "error" for v in drc["violations"]),
        unconnected=len(drc.get("unconnected_items", [])),
        parity=len(drc.get("schematic_parity", [])),
        erc_errors=sum(v["severity"] == "error" for v in ev),
        erc_warnings=sum(v["severity"] != "error" for v in ev),
        kinds=sorted({v["type"] for v in drc["violations"] + drc.get("schematic_parity", []) + ev}),
        ignored=sorted({c["description"] for c in drc.get("ignored_checks", []) + erc.get("ignored_checks", [])}),
    )
    return out


def edit(path, fn):
    s = open(path, encoding="utf-8").read()
    t = fn(s)
    if t == s:
        return False
    open(path, "w", encoding="utf-8", newline="\n").write(t)
    return True


def controls(kicad, built, name, work):
    """Damaged copies of one example. Each entry: (what was done, what KiCad must report, result)."""
    pcb_text = open(os.path.join(built, name + ".kicad_pcb"), encoding="utf-8").read()
    poured = set(re.findall(r"\(zone \(net (\d+)\)", pcb_text))
    seg = next(m for m in re.finditer(r"  \(segment [^\n]*\(net (\d+)\)[^\n]*\n", pcb_text) if m.group(1) not in poured)
    # KiCad gives a track the net of the pad it touches when it loads a board, so a track with a
    # wrong net number is repaired silently and is no test; a track over foreign copper is.
    xs = [float(v) for v in re.findall(r"\(gr_line \(start ([\d.]+) ", pcb_text)]
    ys = [float(v) for v in re.findall(r"\(gr_line \(start [\d.]+ ([\d.]+)\)", pcb_text)]
    w, h = max(xs) - OX, max(ys) - OY
    across = f'  (segment (start {OX + 2} {OY + h / 3:.3f}) (end {OX + w - 2} {OY + 2 * h / 3:.3f}) (width 0.25) (layer "F.Cu") (net {seg.group(1)}) (tstamp 7e1ade0a-0000-4000-8000-00000000ffff))\n'
    pad = re.search(r'\(net (\d+) "([^"]+)"\) \(tstamp [^)]+\) \(pinfunction', pcb_text)
    other_net = next(m for m in re.finditer(r'\n  \(net (\d+) "([^"]+)"\)', pcb_text) if m.group(1) != pad.group(1) and not m.group(2).startswith("unconnected"))

    def swap_pad(s):
        return s.replace(pad.group(0), pad.group(0).replace(f'(net {pad.group(1)} "{pad.group(2)}")', f'(net {other_net.group(1)} "{other_net.group(2)}")', 1), 1)

    def rename_label(s):
        m = re.search(r'\(global_label "([^"]+)" \(shape passive\) \(at [\d.]+ [\d.]+ (?:0|180)\)', s)
        return s.replace(m.group(0), m.group(0).replace(f'"{m.group(1)}"', f'"{m.group(1)}_X"', 1), 1)

    cases = [
        ("one track segment deleted from the board", "an unconnected item", "pcb", lambda s: s.replace(seg.group(0), "", 1), lambda r: r["unconnected"] > 0),
        ("one track added straight across the board", "a design rule error", "pcb", lambda s: s.replace(seg.group(0), across + seg.group(0), 1), lambda r: r["drc_errors"] > 0),
        ("one pad put on another net", "a schematic parity issue", "pcb", swap_pad, lambda r: r["parity"] > 0),
        ("one net label renamed in the schematic", "a schematic parity issue", "sch", rename_label, lambda r: r["parity"] > 0),
        ("one no-connect mark deleted from the schematic", "an electrical rule error", "sch", lambda s: re.sub(r"  \(no_connect [^\n]*\n", "", s, count=1), lambda r: r["erc_errors"] > 0),
    ]
    rows = []
    for i, (what, expect, which, fn, ok) in enumerate(cases):
        d = os.path.join(work, f"control-{i + 1}")
        shutil.copytree(built, d, ignore=shutil.ignore_patterns("kicad-*.json", "*.kicad_prl", "k"))
        if not edit(os.path.join(d, f"{name}.kicad_{which}"), fn):
            rows.append((what, expect, "the example has nothing of that kind to damage", None))
            continue
        r = check(kicad, d, name)
        if not r["loaded"]:
            rows.append((what, expect, "KiCad did not load the file", False))
            continue
        got = f"{r['drc_errors']} DRC errors, {r['unconnected']} unconnected, {r['parity']} parity issues, {r['erc_errors']} ERC errors"
        rows.append((what, expect, got, ok(r)))
    return rows


def folder_size(path):
    total = files = 0
    for base, _, names in os.walk(path):
        for n in names:
            try:
                total += os.path.getsize(os.path.join(base, n))
                files += 1
            except OSError:
                pass
    return total, files


def main():
    sys.stdout.reconfigure(encoding="utf-8", errors="replace")
    ap = argparse.ArgumentParser()
    ap.add_argument("--kicad")
    ap.add_argument("--bin", default=os.path.join(ROOT, "target", "release", "tinyeda.exe" if os.name == "nt" else "tinyeda"))
    ap.add_argument("--runs", type=int, default=5)
    ap.add_argument("--keep", help="work directory to keep (default: a temporary one, removed at the end)")
    a = ap.parse_args()
    if not os.path.isfile(a.bin):
        sys.exit(f"{a.bin} not found: run cargo build --release first")
    kicad = find_kicad(a.kicad)
    version = run([kicad, "version"], ROOT).stdout.strip()
    work = a.keep or tempfile.mkdtemp(prefix="tinyeda-kicad-")
    if not a.keep:
        atexit.register(shutil.rmtree, work, ignore_errors=True)
    os.makedirs(work, exist_ok=True)
    tiny_version = run([a.bin, "version"], ROOT).stdout.strip()
    examples = sorted(f for f in os.listdir(os.path.join(ROOT, "examples")) if f.endswith(".eda"))
    rows = []
    for f in examples:
        name = f[:-4]
        eda = os.path.join(ROOT, "examples", f)
        d = os.path.join(work, name)
        if os.path.isdir(d):
            shutil.rmtree(d)
        b = run([a.bin, "build", eda, "-o", d], ROOT)
        summary = run([a.bin, "drc", eda], ROOT).stdout
        m = re.search(r"board ([\d.]+) x ([\d.]+) mm, (\d+) parts, (\d+)/(\d+) connections routed, (\d+) tracks.*?(\d+) vias", summary)
        row = {"name": name, "built": b.returncode == 0 and m is not None}
        rows.append(row)
        if not row["built"]:
            continue
        w, h, parts, routed, conns, tracks, vias = (float(m.group(1)), float(m.group(2)), *map(int, m.groups()[2:]))
        row.update(parts=parts, tracks=tracks, vias=vias, routed=f"{routed}/{conns}")
        row.update(check(kicad, d, name))
        if not row["loaded"]:
            continue
        k = os.path.join(d, "k")
        os.makedirs(k, exist_ok=True)
        # netlist
        run([kicad, "sch", "export", "netlist", "-o", os.path.join("k", "netlist.net"), name + ".kicad_sch"], d)
        kn, tn = kicad_nets(os.path.join(k, "netlist.net")), tinyeda_nets(a.bin, eda)
        row["nets"] = len(tn)
        row["pins"] = sum(len(v) for v in tn.values())
        row["net_diff"] = sum(1 for n in set(kn) | set(tn) if kn.get(n) != tn.get(n))
        # holes
        run([kicad, "pcb", "export", "drill", "-o", "k/", "--excellon-separate-th", name + ".kicad_pcb"], d)
        diff = holes = 0
        for kind in ("PTH", "NPTH"):
            kp, tp = os.path.join(k, f"{name}-{kind}.drl"), os.path.join(d, "gerber", f"{name}-{kind}.drl")
            kh = [(x - OX, h + y + OY, dia) for x, y, dia in drill_hits(kp)] if os.path.isfile(kp) else []
            th = drill_hits(tp) if os.path.isfile(tp) else []
            holes += len(th)
            diff += same_points(kh, th)
        row.update(holes=holes, hole_diff=diff)
        # positions
        run([kicad, "pcb", "export", "pos", "--format", "csv", "--units", "mm", "-o", os.path.join("k", "pos.csv"), name + ".kicad_pcb"], d)
        kpos = {r["Ref"]: (float(r["PosX"]) - OX, h + float(r["PosY"]) + OY, float(r["Rot"]) % 360) for r in csv.DictReader(open(os.path.join(k, "pos.csv"), encoding="utf-8"))}
        text = "".join(line for line in open(os.path.join(d, f"{name}-pnp.csv"), encoding="utf-8") if not line.startswith("#"))
        tpos = {r["Designator"]: (float(r["Mid X"]), float(r["Mid Y"]), float(r["Rotation"]) % 360) for r in csv.DictReader(io.StringIO(text))}
        both = sorted(set(kpos) & set(tpos))
        row["placed"] = len(both)
        row["pos_diff"] = sum(1 for r in both if any(abs(x - y) > 0.002 for x, y in zip(kpos[r], tpos[r])))
        # statistics
        run([kicad, "pcb", "export", "stats", "--format", "json", "-o", os.path.join("k", "stats.json"), name + ".kicad_pcb"], d)
        st = json.load(open(os.path.join(k, "stats.json"), encoding="utf-8"))
        board_text = open(os.path.join(d, name + ".kicad_pcb"), encoding="utf-8").read()
        board_parts = len(re.findall(r"\n  \(footprint ", board_text))
        row["footprints"] = board_parts
        row["silk_refs"] = len(re.findall(r'\(fp_text reference "[^"]*" \(at [^)]*\) \(layer "F.SilkS"\)', board_text))
        row["stats_same"] = (
            abs(mm(st["board"]["width"]) - w) < 0.01
            and abs(mm(st["board"]["height"]) - h) < 0.01
            and st["vias"]["through"] == vias
            and st["components"]["total"]["total"] == board_parts
        )
        row["size"] = f"{m.group(1)} x {m.group(2)}"
        # speed
        if a.runs > 0:
            row["t_build"] = timed([a.bin, "build", eda, "-o", os.path.join(work, "timing")], ROOT, a.runs)
            row["t_drc"] = timed([kicad, "pcb", "drc", "--format", "json", "--severity-all", "--refill-zones", "-o", os.path.join("k", "t.json"), name + ".kicad_pcb"], d, a.runs)
        print(f"{name}: " + ", ".join(f"{k_}={row[k_]}" for k_ in ("drc_errors", "drc_warnings", "unconnected", "parity", "erc_errors", "erc_warnings", "net_diff", "hole_diff", "pos_diff", "stats_same")))
    ok = [r for r in rows if r.get("loaded")]
    control_name = "attiny85-node" if any(r["name"] == "attiny85-node" for r in ok) else (ok[0]["name"] if ok else None)
    ctl = controls(kicad, os.path.join(work, control_name), control_name, work) if control_name else []
    kicad_root = os.path.dirname(os.path.dirname(os.path.abspath(kicad)))
    ksize = folder_size(kicad_root) if os.path.basename(os.path.dirname(os.path.abspath(kicad))) == "bin" else None

    L = ["# tinyeda's output in KiCad", "",
         f"Written by `bench/kicad_check.py`. KiCad {version} (`kicad-cli`), {tiny_version}, {len(rows)} examples.",
         "Each example is built with `tinyeda build`; KiCad then loads the board and the schematic from the build",
         "directory, which is a KiCad project (project file, library tables, symbol and footprint library).", "",
         "## KiCad's own checks", "",
         "Design rule check with every severity reported, zones refilled by KiCad, and the schematic-to-board parity",
         "test; electrical rule check on the schematic. Rules and severities are KiCad's defaults for a new project.", "",
         "| Example | Parts | Tracks | Vias | DRC errors | DRC warnings | Unconnected | Parity issues | ERC errors | ERC warnings |",
         "|---|--:|--:|--:|--:|--:|--:|--:|--:|--:|"]
    for r in rows:
        if not r["built"]:
            L.append(f"| {r['name']} | tinyeda build failed | | | | | | | | |")
        elif not r["loaded"]:
            L.append(f"| {r['name']} | {r['parts']} | {r['tracks']} | {r['vias']} | KiCad did not load it | | | | | |")
        else:
            L.append(f"| {r['name']} | {r['parts']} | {r['tracks']} | {r['vias']} | {r['drc_errors']} | {r['drc_warnings']} | {r['unconnected']} | {r['parity']} | {r['erc_errors']} | {r['erc_warnings']} |")
    clean = [r for r in ok if not any(r[k] for k in ("drc_errors", "drc_warnings", "unconnected", "parity", "erc_errors", "erc_warnings"))]
    L += ["", f"{len(ok)} of {len(rows)} examples load in KiCad; {len(clean)} of {len(rows)} pass both checks with nothing reported."]
    kinds = sorted({k for r in ok for k in r["kinds"]})
    if kinds:
        L.append("Kinds of findings: " + ", ".join(f"`{k}`" for k in kinds) + ".")
    ignored = sorted({k for r in ok for k in r["ignored"]})
    if ignored:
        L += ["", "Checks that KiCad has switched off by default, and that are therefore not part of this: " + "; ".join(ignored) + "."]
    L += ["", f"Reference designators: {sum(r['silk_refs'] for r in ok)} of the {sum(r['footprints'] for r in ok)} footprints have theirs on the silkscreen. tinyeda leaves a designator off",
          "when no place is clear of pads, holes, other text and the board edge; it is then on the fabrication layer only."]
    L += ["", "## Damaged copies: KiCad has to object", "",
          f"Copies of `{control_name}` with one thing changed by this script. They show that the checks above look at",
          "what they are said to look at.", "",
          "| Change | KiCad must report | KiCad reports | As expected |", "|---|---|---|---|"]
    for what, expect, got, good in ctl:
        L.append(f"| {what} | {expect} | {got} | {'' if good is None else 'yes' if good else '**no**'} |")
    L += ["", "## The same design in both programs", "",
          "- Netlist: KiCad's netlist of the schematic against `tinyeda netlist`, net by net, pin by pin (simulation",
          "  sources, which are not on the board, left out).",
          "- Holes: KiCad's drill files of the board against tinyeda's, position and diameter to 2 µm.",
          "- Positions: KiCad's position file against tinyeda's pick-and-place file, position to 2 µm and rotation.",
          "- Statistics: board width and height, number of vias and of footprints, from KiCad's board statistics.", "",
          "| Example | Nets | Pins | Nets that differ | Holes | Holes that differ | Parts in both position files | Positions that differ | Board size, vias, footprints |",
          "|---|--:|--:|--:|--:|--:|--:|--:|---|"]
    for r in ok:
        L.append(f"| {r['name']} | {r['nets']} | {r['pins']} | {r['net_diff']} | {r['holes']} | {r['hole_diff']} | {r['placed']} | {r['pos_diff']} | {r['size']} mm, {r['vias']}, {'same' if r['stats_same'] else '**different**'} |")
    L += ["", f"Totals: {sum(r['nets'] for r in ok)} nets with {sum(r['pins'] for r in ok)} pins, {sum(r['net_diff'] for r in ok)} different; "
              f"{sum(r['holes'] for r in ok)} holes, {sum(r['hole_diff'] for r in ok)} different; "
              f"{sum(r['placed'] for r in ok)} part positions, {sum(r['pos_diff'] for r in ok)} different."]
    L += ["", "## Speed and size", ""]
    if a.runs > 0 and ok:
        L += [f"Median of {a.runs} runs, whole process each. The two columns are different jobs: tinyeda starts from the script and",
              "places the parts, routes the board, checks it and writes every output file; KiCad only loads the finished",
              "board, refills the zones and checks it. KiCad has no command that places and routes a board.", "",
              "| Example | `tinyeda build` (script to all files) | `kicad-cli pcb drc` (check of the finished board) |", "|---|--:|--:|"]
        for r in ok:
            L.append(f"| {r['name']} | {r['t_build'] * 1000:,.0f} ms | {r['t_drc'] * 1000:,.0f} ms |")
        L.append("")
    L += ["| Size on disk | Bytes | Files |", "|---|--:|--:|", f"| `{os.path.basename(a.bin)}` | {os.path.getsize(a.bin):,} | 1 |"]
    if ksize:
        L.append(f"| KiCad install folder | {ksize[0]:,} | {ksize[1]:,} |")
    L.append("")
    open(os.path.join(ROOT, "bench", "kicad.md"), "w", encoding="utf-8", newline="\n").write("\n".join(L))
    print("\nwrote bench/kicad.md" + (f"; work files are in {work}" if a.keep else ""))
    bad = len(rows) - len(clean) + sum(1 for c in ctl if c[3] is False) + sum(r["net_diff"] + r["hole_diff"] + r["pos_diff"] + (0 if r["stats_same"] else 1) for r in ok)
    sys.exit(1 if bad else 0)


if __name__ == "__main__":
    main()
