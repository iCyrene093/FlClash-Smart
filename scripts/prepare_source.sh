#!/usr/bin/env bash
set -euo pipefail

git clone --depth 1 --branch "$UPSTREAM_TAG" https://github.com/concord-net/FlClash.git flclash
cd flclash
# Use the client's pinned bridge and UI plugin. The merge needs full history.
git -c url."https://github.com/".insteadOf=git@github.com: submodule update --init --recursive
python "$GITHUB_WORKSPACE/scripts/patch_source.py" . "$GITHUB_REPOSITORY" "$TARGET_TAG"

cd core/Clash.Meta
git fetch --no-tags https://github.com/vernesong/mihomo.git "$SMART_COMMIT"
git config user.name "github-actions[bot]"
git config user.email "github-actions[bot]@users.noreply.github.com"
if ! git merge --no-commit --no-ff "$SMART_COMMIT"; then
  # Only a real merge conflict can be handled by the resolver.
  git rev-parse --verify MERGE_HEAD
  python "$GITHUB_WORKSPACE/scripts/resolve_conflicts.py" .
  git add component/updater/update_geo.go tunnel/statistic/{manager,tracker}.go
fi
test -z "$(git ls-files --unmerged)"
go mod tidy
cd ..
go mod tidy

bundle=Clash.Meta/component/ca/ca-certificates.crt
curl -fsSL --retry 3 -o "$bundle" https://curl.se/ca/cacert-2026-09-25.pem
echo "a41b5d356aea97a529fe27e0f7316d2f9d946d75927476cf9cf1b90637d00505  $bundle" | sha256sum -c -
