#!/bin/bash
# Prints `version=` with the version of Cargo.toml, which has to be later than those that are published.
set -euo pipefail
cd "$(dirname "$0")/../.."
version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
last=$(git tag --list 'v[0-9]*' | sed 's/^v//' | sort -V | tail -1)
if [ -n "$last" ] && { [ "$version" = "$last" ] || [ "$(printf '%s\n' "$version" "$last" | sort -V | tail -1)" != "$version" ]; }; then
  echo "$last is published: give Cargo.toml and Cargo.lock a later version than $version" >&2
  exit 1
fi
echo "version=$version"
