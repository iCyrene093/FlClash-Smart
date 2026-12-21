#!/usr/bin/env bash
set -euo pipefail

# Local review can use an already populated, clean client tree including both submodules.
if [[ -n "${FLCLASH_SOURCE:-}" ]]; then
  cd "$FLCLASH_SOURCE"
  test -f concord/Cargo.toml && test -f plugins/prism_ui/pubspec.yaml || exit 1
else
  git clone --depth 1 --branch "$UPSTREAM_TAG" https://github.com/concord-net/FlClash.git flclash
  cd flclash
  # Use the client's pinned bridge and UI plugin.
  git -c url."https://github.com/".insteadOf=git@github.com: submodule update --init --recursive --depth 1
fi
python "$GITHUB_WORKSPACE/scripts/patch_source.py" . "$GITHUB_REPOSITORY" "$TARGET_TAG"
git apply --check "$GITHUB_WORKSPACE/scripts/proxy.patch"
git apply "$GITHUB_WORKSPACE/scripts/proxy.patch"

bash "$GITHUB_WORKSPACE/scripts/prepare_concord.sh" concord
# The editor filters its fields through the embedded core's schema.
dart tool/generate_concord_tiers.dart

# Flutter bundles assets/data on every platform. Include the Go sort port's
# redistribution notice with the app, using the source header verbatim.
sed -n '/^\/\/ Port of Go/q; s|^// *||p' "$GITHUB_WORKSPACE/concord/smart/stable.rs" > assets/data/Smart-Go-LICENSE.txt
grep -q 'Copyright 2009 The Go Authors' assets/data/Smart-Go-LICENSE.txt
grep -q 'OF THIS SOFTWARE' assets/data/Smart-Go-LICENSE.txt

bundle=concord/assets/ca-certificates.crt
curl -fsSL --retry 3 -o "$bundle" https://curl.se/ca/cacert-2026-09-25.pem
python - "$bundle" <<'PYTHON'
import hashlib
import sys
from pathlib import Path
if hashlib.sha256(Path(sys.argv[1]).read_bytes()).hexdigest() != "a41b5d356aea97a529fe27e0f7316d2f9d946d75927476cf9cf1b90637d00505":
    raise ValueError("Invalid CA bundle")
PYTHON
