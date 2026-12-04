# Contributing

Thanks for helping. Bug reports with a small `.eda` script that shows the problem are the most
useful thing you can send: tinyeda is deterministic, so the same script reproduces the same
result everywhere.

## Setup

```sh
cargo build --release
cargo test --release            # unit tests + every example routed and DRC-checked
cargo clippy --release --all-targets
cargo fmt --check
```

WebAssembly and npm (needs `rustup target add wasm32-unknown-unknown` and Node 18+):

```sh
tools/build-wasm.sh
cd npm && npm test
```

Checking output files with independent parsers (Python, in a virtual environment):

```sh
python -m venv .venv
.venv/bin/pip install gerbonara pygerber kiutils sexpdata
for f in examples/*.eda; do target/release/tinyeda build "$f" -o "out/build/$(basename "$f" .eda)"; done
.venv/bin/python tools/verify_outputs.py out/build/*
```

## Guidelines

- Keep the core library free of I/O and of new dependencies. Output must stay byte-identical
  between runs and between the native and WebAssembly builds.
- New checks get an error code, a source position and a concrete fix hint, plus a test.
- New parts and packages: add them to `src/library.rs` / `src/pkg.rs`, then make sure an example or
  test routes a board with them and passes DRC.
- Language changes must keep `tinyeda spec` at or under 600 tokens.
- Changes to routing or placement: run `python bench/bench.py` before and after and include both
  tables in the pull request.
- Changes to output formats: run `tools/verify_outputs.py` and look at the PNGs. If you have KiCad,
  run `python bench/kicad_check.py` too (pass `--kicad PATH/kicad-cli` if it is not found): KiCad
  must load every example and report nothing in its rule checks, and its netlist, drill and position
  files must equal tinyeda's. A parser accepting a file is not the same as KiCad accepting it.

## Pull requests

One topic per pull request, with tests. Describe what you checked by hand (for example, which
viewer you opened the Gerbers in). By contributing you agree that your work is released under the
Apache-2.0 licence of this project.
