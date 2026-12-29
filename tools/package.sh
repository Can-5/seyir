#!/usr/bin/env bash
# Builds dist/seyir-VERSION-linux-x86_64.tar.gz. With --install it is also put into ~/.local.
set -euo pipefail
cd "$(dirname "$0")/.."
# Panic messages hold source paths. Without this the package would tell the builder's user name.
separator=$'\x1f'
CARGO_ENCODED_RUSTFLAGS="--remap-path-prefix=$HOME=/home${separator}--remap-path-prefix=${CARGO_HOME:-$HOME/.cargo}=/cargo${separator}--remap-path-prefix=$PWD=/seyir"
export CARGO_ENCODED_RUSTFLAGS
CFLAGS="-ffile-prefix-map=$HOME=/home" CXXFLAGS="-ffile-prefix-map=$HOME=/home"
export CFLAGS CXXFLAGS
cargo build --release --workspace
version=$(target/release/seyir --version | cut -d' ' -f2)
name=seyir-$version-linux-x86_64
rm -rf "dist/$name"
mkdir -p "dist/$name/bin"
cp target/release/seyir "dist/$name/bin/"
mkdir -p "dist/$name/lib/seyir"
cp target/release/libseyir_clock.so "dist/$name/lib/seyir/"
cp LICENSE README.md tools/install.sh "dist/$name/"
if grep -rqa -- "$HOME" "dist/$name"; then
  echo "the package still holds the path $HOME" >&2
  exit 1
fi
tar -C dist --owner=0 --group=0 --numeric-owner -czf "dist/$name.tar.gz" "$name"
(cd dist && sha256sum "$name.tar.gz" | tee "$name.tar.gz.sha256")
if [ "${1:-}" = --install ]; then "dist/$name/install.sh"; fi
