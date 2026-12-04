"""Measure tinyeda: binary sizes, per-example timings, routing completion and DRC results.

usage: python bench/bench.py [--runs N] [--bin PATH]

Builds nothing itself: run `cargo build --release` (and tools/build-wasm.sh for the WASM size)
first. Prints a Markdown report and writes it to bench/results/<platform>.md. Timings are the
median wall-clock time of N runs of the release binary, including process start-up.
Only the Python standard library is needed; `tiktoken` is used for the spec token count when it
is installed.
"""
import shutil
import atexit
import argparse
import json
import os
import platform
import statistics
import subprocess
import sys
import tempfile
import time

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))


def default_bin():
    exe = "tinyeda.exe" if os.name == "nt" else "tinyeda"
    return os.path.join(ROOT, "target", "release", exe)


def timed(cmd, runs):
    times = []
    out = None
    for _ in range(runs):
        t0 = time.perf_counter()
        out = subprocess.run(cmd, capture_output=True, text=True, cwd=ROOT)
        times.append(time.perf_counter() - t0)
    return statistics.median(times), out


def ms(s):
    return f"{s * 1000:.0f} ms"


def kib(n):
    return f"{n / 1024:.0f} KiB"


def spec_tokens(binary):
    text = subprocess.run([binary, "spec"], capture_output=True, text=True).stdout
    try:
        import tiktoken

        return len(tiktoken.get_encoding("cl100k_base").encode(text)), "cl100k_base"
    except ImportError:
        return round(len(text) / 4), "chars/4 estimate"


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--runs", type=int, default=5)
    ap.add_argument("--bin", default=default_bin())
    a = ap.parse_args()
    if not os.path.exists(a.bin):
        sys.exit(f"{a.bin} not found: run cargo build --release first")

    lines = []
    p = lines.append
    p(f"# tinyeda benchmark ({platform.system()} {platform.machine()}, {platform.python_implementation()} {platform.python_version()})")
    p("")
    p(f"- release binary: {kib(os.path.getsize(a.bin))} ({os.path.getsize(a.bin)} bytes)")
    wasm = os.path.join(ROOT, "npm", "tinyeda.wasm")
    if os.path.exists(wasm):
        p(f"- WebAssembly module: {kib(os.path.getsize(wasm))} ({os.path.getsize(wasm)} bytes)")
    tok, how = spec_tokens(a.bin)
    p(f"- `tinyeda spec`: {tok} tokens ({how})")
    p(f"- timings: median of {a.runs} runs, wall clock, including process start")
    p("")
    p("| example | parts | check | schematic | board (place+route+DRC) | sim | full build | routed | vias | DRC errors | DRC warnings |")
    p("|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|")

    examples = sorted(f for f in os.listdir(os.path.join(ROOT, "examples")) if f.endswith(".eda"))
    tmp = tempfile.mkdtemp(prefix="tinyeda-bench-")
    atexit.register(shutil.rmtree, tmp, ignore_errors=True)  # do not leave the outputs in the temp folder
    for f in examples:
        path = os.path.join("examples", f)
        name = f[:-4]
        t_check, out = timed([a.bin, "check", path, "--json"], a.runs)
        parts = json.loads(out.stdout).get("parts", "?")
        t_sch, _ = timed([a.bin, "schematic", path, "-o", os.path.join(tmp, name + ".svg")], a.runs)
        t_board, out = timed([a.bin, "drc", path, "--json"], a.runs)
        d = json.loads(out.stdout)
        errors = sum(1 for i in d["issues"] if i.get("severity") == "error")
        warnings = len(d["issues"]) - errors
        has_sim = "\nsim " in "\n" + open(os.path.join(ROOT, path), encoding="utf-8").read()
        t_sim = timed([a.bin, "sim", path], a.runs)[0] if has_sim else None
        t_build, _ = timed([a.bin, "build", path, "-o", os.path.join(tmp, name)], a.runs)
        p(
            f"| {name} | {parts} | {ms(t_check)} | {ms(t_sch)} | {ms(t_board)} | {ms(t_sim) if t_sim else '-'} | {ms(t_build)} "
            f"| {d['routed']}/{d['connections']} | {d['vias']} | {errors} | {warnings} |"
        )
    report = "\n".join(lines) + "\n"
    print(report)
    os.makedirs(os.path.join(ROOT, "bench", "results"), exist_ok=True)
    out_path = os.path.join(ROOT, "bench", "results", f"{platform.system().lower()}.md")
    with open(out_path, "w", encoding="utf-8", newline="\n") as fh:
        fh.write(report)
    print(f"wrote {os.path.relpath(out_path, ROOT)}")


if __name__ == "__main__":
    main()
