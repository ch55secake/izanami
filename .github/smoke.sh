#!/usr/bin/env bash
set -euo pipefail

bin=target/release/izanami
revision=$(git rev-parse HEAD)
temp=$(mktemp -d)
trap 'rm -rf "$temp"' EXIT
export IZANAMI_DB="$temp/backlog.sqlite3"

"$bin" hotspots .
"$bin" complexity . --json | jq -e --arg rev "$revision" \
  '.revision == $rev and .skipped_files == [] and (.functions | length > 0)'
"$bin" docs . --fixture .izanami/help.json --check --json | jq -e --arg rev "$revision" \
  '.revision == $rev and .references > 0 and .examples > 0'

# The release checkout can be shallow. Verify persistence across processes
# without requiring any particular number of qualifying findings.
"$bin" scan .
"$bin" repo list | grep -F "$revision"
"$bin" findings --json | jq -e 'type == "array"'
