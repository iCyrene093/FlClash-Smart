"""Match FlClash's release matrix, merging full or partial builds by package name."""
import hashlib
import json
import os
import shutil
from pathlib import Path

TARGETS = [
    ("android", "split", "ubuntu-latest"),
    ("windows", "amd64", "windows-2022"),
    ("windows", "arm64", "windows-11-arm"),
    ("macos", "amd64", "macos-26-intel"),
    ("macos", "arm64", "macos-26-intel"),
    ("linux", "amd64", "ubuntu-22.04"),
    ("linux", "arm64", "ubuntu-24.04-arm"),
]


def matrix(target, reuse=()):
    jobs = [dict(platform=p, arch=a, runner=r)
            for p, a, r in TARGETS if target in ("all", p) and f"artifact-{p}-{a}" not in reuse]
    if not jobs:
        raise ValueError(f"No builds to schedule for target {target}")
    return {"include": jobs}


def expected(version):
    suffixes = {
        "android": ["-arm64.apk", "-armv7.apk", "-amd64.apk"],
        "windows": ["-setup.exe", "-portable.zip"],
        "linux": [".deb", ".rpm", ".AppImage"],
        "macos": [".dmg"],
    }
    return {
        f"FlClash-{version}-{platform}{'' if arch == 'split' else '-' + arch}{suffix}"
        for platform, arch, _ in TARGETS for suffix in suffixes[platform]
    }


def merge(version, target, sources, output):
    allowed = expected(version)
    wanted = {name for name in allowed if target == "all" or name.startswith(f"FlClash-{version}-{target}-")}
    entries = {}
    built = set()
    output.mkdir(exist_ok=True)
    for directory in sources:
        previous = directory.name == "previous"
        for item in json.loads((directory / "manifest.json").read_text())["artifacts"]:
            name = item["name"]
            if name not in allowed or item["version"] != version or item["channel"] != "stable":
                raise ValueError(f"Unexpected package {name}")
            if previous and name in wanted:
                continue
            if name in entries or (not previous and name not in wanted):
                raise ValueError(f"Duplicate or unrequested package {name}")
            package = directory / name
            with package.open("rb") as source:
                digest = hashlib.file_digest(source, "sha256").hexdigest()
            if not item["size"] or package.stat().st_size != item["size"] or digest != item["sha256"]:
                raise ValueError(f"Incorrect size or checksum for {name}")
            shutil.copyfile(package, output / name)
            entries[name] = item
            if not previous:
                built.add(name)
    if built != wanted or len({v["commit"] for v in entries.values()}) != 1:
        raise ValueError(f"Missing packages or mismatched client commits: {wanted - built}")
    checksums = f"FlClash-{version}-SHA256SUMS"
    manifest = {"checksums": checksums, "artifacts": [entries[k] for k in sorted(entries)]}
    (output / "manifest.json").write_text(json.dumps(manifest, indent=2) + "\n")
    sums = "".join(f"{entries[k]['sha256']}  {k}\n" for k in sorted(entries))
    (output / checksums).write_text(sums)
    (output / "SHA256SUMS.txt").write_text(sums)
    return allowed == entries.keys()


if __name__ == "__main__":
    complete = merge(os.environ["TAG"][1:], os.environ["TARGET"], Path("artifacts").iterdir(), Path("dist"))
    with open(os.environ["GITHUB_OUTPUT"], "a") as out:
        print(f"complete={str(complete).lower()}", file=out)
