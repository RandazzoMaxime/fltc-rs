#!/bin/bash
# The package that ftlr is measured with and that its optimized build learns from: tools/ci/project.sh DIRECTORY
set -euo pipefail
rev=e89fff89ac9af12e8d4ce9d5fd07beb408ca730f # ripgrep 15.2.0
git init --quiet "$1"
git -C "$1" fetch --quiet --depth 1 https://github.com/BurntSushi/ripgrep "$rev"
git -C "$1" checkout --quiet FETCH_HEAD
