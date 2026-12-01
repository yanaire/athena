#!/usr/bin/env bash
# Rebuild the Photon module from its released Rust source on Linux x64.
set -euo pipefail

if [ "$#" -ne 1 ] || [ "$(uname -s)/$(uname -m)" != Linux/x86_64 ]; then
  echo "Usage on Linux x64: scripts/rebuild-photon.sh NEW_OUTPUT_DIRECTORY" >&2
  exit 1
fi
output="$(realpath -m "$1")"
test ! -e "$output"
parent="$(dirname "$output")"
mkdir -p "$parent"
work="$(mktemp -d "$parent/athena-photon.XXXXXX")"
trap 'rm -rf -- "$work"' EXIT
source_root="$(cd "$(dirname "$0")" && pwd)"
mkdir -p "$work/downloads" "$work/output" "$work/upstream"

fetch_pinned() {
  path="$1"
  url="$2"
  checksum="$3"
  curl --proto '=https' -fsSL --retry 3 --retry-all-errors --connect-timeout 15 --max-time 180 "$url" -o "$path"
  printf '%s  %s\n' "$checksum" "$path" | sha256sum -c -
}

fetch_pinned "$work/downloads/photon.crate" \
  https://static.crates.io/crates/photon-rs/photon-rs-0.3.3.crate \
  06e9b6d764d6656aba14f5ae43fbf48ce98ff1b1a6beb4d2e801eb0729f88773
fetch_pinned "$work/downloads/wasm-pack.tar.gz" \
  https://github.com/rustwasm/wasm-pack/releases/download/v0.13.1/wasm-pack-v0.13.1-x86_64-unknown-linux-musl.tar.gz \
  c539d91ccab2591a7e975bcf82c82e1911b03335c80aa83d67ad25ed2ad06539
fetch_pinned "$work/downloads/wasm-bindgen.tar.gz" \
  https://github.com/wasm-bindgen/wasm-bindgen/releases/download/0.2.95/wasm-bindgen-0.2.95-x86_64-unknown-linux-musl.tar.gz \
  9b968263a372a6708bb5a7784053ea1b86aa9e93d17ec4d9b1dff9fc996bc53d
fetch_pinned "$work/upstream/phf-LICENSE" \
  https://raw.githubusercontent.com/rust-phf/rust-phf/c0b9ef98e798f807f94544aeb0fff429ef280efc/LICENSE \
  d8870d5e2ab20fc50915b711c5aa7588131c9abcc1bcb980da1efd7486522a46
fetch_pinned "$work/upstream/rust-COPYRIGHT" \
  https://raw.githubusercontent.com/rust-lang/rust/1.86.0/COPYRIGHT \
  172020dbfd5b53a226dfde77616190a48dcff519b0bc0e6deb91a8450782c4af
fetch_pinned "$work/upstream/rust-LICENSE-APACHE" \
  https://raw.githubusercontent.com/rust-lang/rust/1.86.0/LICENSE-APACHE \
  62c7a1e35f56406896d7aa7ca52d0cc0d272ac022b5d2796e7d6905db8a3636a
fetch_pinned "$work/upstream/rust-LICENSE-MIT" \
  https://raw.githubusercontent.com/rust-lang/rust/1.86.0/LICENSE-MIT \
  b71bd43a069ca0641a9ecfe585ca7b3c53b5cc1608f8b68321168698e28b5ea1

tar -xzf "$work/downloads/photon.crate" -C "$work"
tar -xzf "$work/downloads/wasm-pack.tar.gz" -C "$work"
tar -xzf "$work/downloads/wasm-bindgen.tar.gz" -C "$work"
crate="$work/photon-rs-0.3.3"
printf '%s  %s\n' aa3e9c86b0380b8cd5cb768985f7e270aab01a5b35c24cbfa8533fa74343318f "$crate/Cargo.lock" | sha256sum -c -
rustup toolchain install 1.86.0 --profile minimal --target wasm32-unknown-unknown
export RUSTUP_TOOLCHAIN=1.86.0
export PATH="$work/wasm-pack-v0.13.1-x86_64-unknown-linux-musl:$work/wasm-bindgen-0.2.95-x86_64-unknown-linux-musl:$PATH"
export WASM_PACK_CACHE="$work/wasm-pack-cache"
cargo_root="${CARGO_HOME:-$HOME/.cargo}"
export CARGO_ENCODED_RUSTFLAGS="--remap-path-prefix=$work=/athena-photon"$'\x1f'"--remap-path-prefix=$cargo_root=/cargo"
wasm-pack build --release --mode no-install --no-opt --no-pack --target nodejs \
  --out-name photon_rs --out-dir "$work/output" "$crate" --locked
cargo metadata --locked --format-version 1 --filter-platform wasm32-unknown-unknown \
  --manifest-path "$crate/Cargo.toml" > "$work/metadata.json"
python3 "$source_root/collect-photon-notices.py" "$work/metadata.json" "$crate/Cargo.lock" "$work/upstream" "$work/output"
cp "$crate/Cargo.lock" "$work/output/Cargo.lock"
mv "$work/output" "$output"
