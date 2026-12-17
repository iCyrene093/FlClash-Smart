#!/usr/bin/env bash
set -euo pipefail

git clone --depth 1 --branch "$UPSTREAM_TAG" https://github.com/concord-net/FlClash.git flclash
cd flclash
# Use the client's pinned bridge and UI plugin.
git -c url."https://github.com/".insteadOf=git@github.com: submodule update --init --recursive --depth 1
python "$GITHUB_WORKSPACE/scripts/patch_source.py" . "$GITHUB_REPOSITORY" "$TARGET_TAG"

bash "$GITHUB_WORKSPACE/scripts/prepare_concord.sh" concord

bundle=concord/assets/ca-certificates.crt
curl -fsSL --retry 3 -o "$bundle" https://curl.se/ca/cacert-2026-09-25.pem
python - "$bundle" <<'PYTHON'
import hashlib
import sys
from pathlib import Path
if hashlib.sha256(Path(sys.argv[1]).read_bytes()).hexdigest() != "a41b5d356aea97a529fe27e0f7316d2f9d946d75927476cf9cf1b90637d00505":
    raise ValueError("Invalid CA bundle")
PYTHON
