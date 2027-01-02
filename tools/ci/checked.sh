#!/bin/bash
# Prints `checked=true` if this commit is the merge of a pull request that passed all of `Release` with the same files.
# When in doubt it is `false`, and everything runs again. Needs GH_TOKEN and GITHUB_REPOSITORY.
set -euo pipefail
cd "$(dirname "$0")/../.."
checked=false
if head=$(git rev-parse --verify --quiet 'HEAD^2') && [ "$(git rev-parse 'HEAD^{tree}')" = "$(git rev-parse "$head^{tree}")" ]; then
  runs="repos/$GITHUB_REPOSITORY/actions/workflows/release.yml/runs?head_sha=$head&event=pull_request&status=success"
  passed=$(gh api "$runs" --jq .total_count) || passed=0
  if [ "$passed" -gt 0 ]; then checked=true; fi
fi
echo "checked=$checked"
