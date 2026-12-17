"""Select a compatible FlClash release and pin the exact Smart source for all builds."""
import json
import os
import re
import subprocess

CLIENT = "concord-net/FlClash"


def api(path):
    return json.loads(subprocess.check_output(["gh", "api", f"repos/{path}"]))


def client_release():
    # Always use the exact Concord revision pinned by the client release.
    page = 1
    while releases := api(f"{CLIENT}/releases?per_page=100&page={page}"):
        for release in releases:
            tag = release["tag_name"]
            if release["draft"] or release["prerelease"] or not re.fullmatch(r"v\d+\.\d+\.\d+", tag):
                continue
            tree = api(f"{CLIENT}/git/trees/{tag}")
            if any(item["path"] == "concord" and item["type"] == "commit" for item in tree["tree"]):
                return tag
            print(f"::warning::Skipping FlClash {tag}: no Concord submodule")
        page += 1
    raise RuntimeError("No stable FlClash release with Concord found")


def smart_commit():
    # Resolve the moving release tag, not the potentially newer Alpha branch.
    ref = api("vernesong/mihomo/git/ref/tags/Prerelease-Alpha")["object"]
    if ref["type"] == "tag":
        ref = api(f"vernesong/mihomo/git/tags/{ref['sha']}")["object"]
    if ref["type"] != "commit" or not re.fullmatch("[0-9a-f]{40}", ref["sha"]):
        raise ValueError("Invalid Smart release commit")
    return ref["sha"]


def plan(releases, upstream, commit, force):
    marker = f"<!-- smart: {upstream} {commit} -->"
    # Only versions of this client release participate in the revision count.
    pattern = re.compile(re.escape(upstream) + r"(?:\.([1-9]\d*))?")
    versions = {
        int(match[1] or 0): release for release in releases
        if (match := pattern.fullmatch(release["tag_name"]))
    }
    revision = max(versions, default=-1)
    previous = versions.get(revision)
    same = bool(previous and marker in (previous["body"] or ""))
    if not same:
        revision += 1
    return {
        "need_build": force or not same or previous["draft"],
        "existing": same,
        "target_tag": f"{upstream}.{revision}" if revision else upstream,
        "upstream_tag": upstream,
        "smart_commit": commit,
        "marker": marker,
    }


if __name__ == "__main__":
    from packages import matrix

    upstream = client_release()
    commit = smart_commit()
    releases = api(f"{os.environ['GITHUB_REPOSITORY']}/releases?per_page=100")
    outputs = plan(releases, upstream, commit, os.getenv("FORCE_BUILD") == "true")
    outputs["matrix"] = json.dumps(matrix(os.getenv("TARGET", "all")))
    with open(os.environ["GITHUB_OUTPUT"], "a", encoding="utf-8") as out:
        for key, value in outputs.items():
            line = f"{key}={str(value).lower() if isinstance(value, bool) else value}"
            print(line)
            print(line, file=out)
