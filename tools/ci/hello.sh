#!/bin/bash
# What people do first: a new package with a derive macro, built and run with an installed `cargo ftlr`, then changed.
set -euo pipefail
dir=$(mktemp -d)
trap 'rm -rf "$dir"' EXIT
cd "$dir"
cargo init --quiet --name hello
cargo add --quiet serde --features derive
cargo add --quiet serde_json
echo '#[derive(serde::Serialize)] struct A { b: u8 } fn main() { println!("{}", serde_json::to_string(&A { b: 5 }).unwrap()); }' > src/main.rs
test "$(cargo ftlr run)" = '{"b":5}'
sed -i 's/b: 5/b: 6/' src/main.rs
test "$(cargo ftlr run)" = '{"b":6}'
cargo ftlr check
sed -i 's/b: 6/b: "six"/' src/main.rs
if cargo ftlr check; then echo "a mistake was not found" >&2; exit 1; fi
echo "cargo ftlr works"
