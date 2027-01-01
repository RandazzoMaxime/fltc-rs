#!/bin/bash
# Has ftlr compile itself, from target/release, and tests what comes out; then once more with that.
set -euo pipefail
cd "$(dirname "$0")/../.."
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
export FTLR_HOME=$work/home
outside=$PATH
mkdir "$work/0" "$work/1" "$work/2"

cp target/release/{cargo-ftlr,ftlr} "$work/0/"
export PATH=$work/0:$outside
# The tests start the `cargo-ftlr` that was built with them.
CARGO_TARGET_DIR=$PWD/target/self cargo ftlr test --release --locked --no-fail-fast
cp target/self/ftlr/release/{cargo-ftlr,ftlr} "$work/1/"

export PATH=$work/1:$outside
CARGO_TARGET_DIR=$work/target cargo ftlr build --release --locked --bins -p cargo-ftlr
cp "$work"/target/ftlr/release/{cargo-ftlr,ftlr} "$work/2/"

export PATH=$work/2:$outside
tools/ci/hello.sh
