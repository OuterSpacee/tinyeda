#!/usr/bin/env sh
# Build the WebAssembly module and stage it in npm/ (needs the wasm32-unknown-unknown target:
# rustup target add wasm32-unknown-unknown). No wasm-bindgen or wasm-pack needed.
set -e
cd "$(dirname "$0")/.."
cargo build -p tinyeda-wasm --target wasm32-unknown-unknown --release
cp target/wasm32-unknown-unknown/release/tinyeda_wasm.wasm npm/tinyeda.wasm
cp LICENSE npm/LICENSE
cp NOTICE npm/NOTICE
ls -l npm/tinyeda.wasm
