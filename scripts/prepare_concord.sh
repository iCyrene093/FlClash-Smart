#!/usr/bin/env bash
# Run against a clean Concord checkout, from either Git Bash or Linux.
set -euo pipefail
root=$(cd "$(dirname "$0")/.." && pwd)
cd "$1"
[[ "$SMART_COMMIT" =~ ^[0-9a-f]{40}$ ]]
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
mkdir -p "$tmp/lightgbm"
for path in lightgbm/lightgbm.go target.go; do
  if [[ -n "${SMART_SOURCE:-}" ]]; then
    cp "$SMART_SOURCE/component/smart/$path" "$tmp/$path"
    continue
  fi
  curl -fsSL --retry 3 -o "$tmp/$path" \
    "https://raw.githubusercontent.com/iCyrene093/GoKernelSmart/$SMART_COMMIT/component/smart/$path"
done
python "$root/scripts/smart_tables.py" "$tmp" "$tmp/tables.rs"
# An extracted core under a client checkout must not inherit its Git prefix.
export GIT_CEILING_DIRECTORIES="$(dirname "$(pwd -P)")"
git apply --check "$root/concord/integration.patch"
git apply "$root/concord/integration.patch"
cp "$root"/concord/smart/*.rs "$tmp/tables.rs" crates/group/src/smart/
