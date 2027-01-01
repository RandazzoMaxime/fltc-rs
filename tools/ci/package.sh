#!/bin/bash
# Makes what a release has, in target/release-files:
#     tools/ci/package.sh VERSION
# ftlr is optimized with a profile of its own work on a public package, and packed with its licenses.
set -euo pipefail
cd "$(dirname "$0")/../.."
version=$1
host=x86_64-unknown-linux-gnu
has=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
if [ "$version" != "$has" ]; then
  echo "version $version is asked for, and Cargo.toml has $has" >&2
  exit 1
fi
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
export FTLR_HOME=$work/home

cargo build --release --locked --bins -p cargo-ftlr
tools/ci/project.sh "$work/project"
(cd "$work/project" && FTLR_KEEP=1 CARGO_TARGET_DIR=$work/project-target "$OLDPWD/target/release/cargo-ftlr" build)
records=$(find "$work/project-target/ftlr" -path '*/out/rg.ftlr' -type d)
# The library comes from the compiler above, in the home that it made.
FTLR_LIBRARY=$(echo "$FTLR_HOME"/*/library) tools/pgo.sh "$records"

name=cargo-ftlr-$version-$host
mkdir -p "$work/$name" target/release-files
cp target/pgo/{cargo-ftlr,ftlr} LICENSE-APACHE LICENSE-MIT NOTICE.md README.md "$work/$name/"
strip "$work/$name"/{cargo-ftlr,ftlr}
rm -f target/release-files/*
# The same content gives the same file.
tar --sort=name --owner=0 --group=0 --numeric-owner --mtime="@$(git log -1 --format=%ct)" -C "$work" -cf - "$name" | gzip -9n > "target/release-files/$name.tar.gz"
(cd target/release-files && sha256sum "$name.tar.gz" > SHA256SUMS && cat SHA256SUMS)
