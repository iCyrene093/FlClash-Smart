"""Select a compatible FlClash release and pin the exact Smart source for all builds."""
import json
import os
import re
import subprocess

CLIENT = "concord-net/FlClash"
# Reviewed source for the category tables of new releases and parity tests.
SMART_BASELINE = "8bd579896f77c7f4515eb0c2524ad0029c08a82c"
# Bump for a local Rust port release, even when the upstream tags have not moved.
PORT_REVISION = 10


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
    # Only the notification job follows the moving branch.
    ref = api("iCyrene093/GoKernelSmart/git/ref/heads/main-smart")["object"]
    if ref["type"] != "commit" or not re.fullmatch("[0-9a-f]{40}", ref["sha"]):
        raise ValueError("Invalid Smart branch commit")
    return ref["sha"]


def plan(releases, upstream, commit=None, force=False):
    # Only versions of this client release participate in the revision count.
    pattern = re.compile(re.escape(upstream) + r"(?:\.([1-9]\d*))?")
    versions = {
        int(match[1] or 0): release for release in releases
        if (match := pattern.fullmatch(release["tag_name"]))
    }
    revision = max(versions, default=-1)
    previous = versions.get(revision)
    body = (previous["body"] or "") if previous else ""
    # The workflow never supplies an explicit table override. Rebuilds of an
    # existing tag reuse its source for drafts and partial builds too.
    # New tags use the reviewed local pin.
    if commit is None:
        saved = re.search(
            rf"<!-- smart: {re.escape(upstream)} ([0-9a-f]{{40}}) concord-{PORT_REVISION} -->",
            body,
        )
        commit = saved[1] if saved else SMART_BASELINE
    marker = f"<!-- smart: {upstream} {commit} concord-{PORT_REVISION} -->"
    same = marker in body
    if not same:
        revision += 1
    return {
        "need_build": force or not same or previous["draft"],
        "existing": same,
        "target_tag": f"{upstream}.{revision}" if revision else upstream,
        "upstream_tag": upstream,
        "smart_commit": commit,
        "smart_baseline": SMART_BASELINE,
        "marker": marker,
    }


def reusable_artifacts(run_id, upstream, commit, tag, downloads=None):
    """Resume only a trusted release build whose source inputs are unchanged."""
    if not run_id:
        return []
    if not re.fullmatch(r"[0-9]+", run_id):
        raise ValueError("Invalid workflow run ID")
    repo = os.environ["GITHUB_REPOSITORY"]
    path = f"{repo}/actions/runs/{run_id}"
    run = api(path)
    branch = os.environ["GITHUB_REF_NAME"]
    if (run["head_repository"]["full_name"] != repo or run["head_branch"] != branch
            or run["path"] != ".github/workflows/sync-and-build.yml"
            or run["event"] not in ("workflow_dispatch", "schedule")
            or run["status"] not in ("in_progress", "completed")):
        raise ValueError("Resume requires a release run on the same branch")
    changed = api(f"{repo}/compare/{run['head_sha']}...{os.environ['GITHUB_SHA']}")
    if changed["status"] not in ("identical", "ahead") or any(
            item["filename"].startswith(("concord/", "scripts/")) and
            item["filename"] not in ("scripts/packages.py", "scripts/check_upstream.py")
            for item in changed["files"]):
        raise ValueError("Smart sources changed since the selected build")
    artifacts = api(f"{path}/artifacts?per_page=100")["artifacts"]
    names = [item["name"] for item in artifacts if not item["expired"] and item["name"].startswith("artifact-")]
    suffix = f"-{tag}-{upstream}-{commit}"
    if not names or not all(name.endswith(suffix) for name in names):
        raise ValueError("The requested run has different upstream sources")
    # Capture exactly the completed uploads now, even if other jobs finish later.
    if downloads is not None:
        for name in names:
            downloads[name.removesuffix(suffix)] = [run_id, name]
    return [name.removesuffix(suffix) for name in names]


if __name__ == "__main__":
    from packages import matrix

    upstream = client_release()
    releases = api(f"{os.environ['GITHUB_REPOSITORY']}/releases?per_page=100")
    outputs = plan(releases, upstream, force=os.getenv("FORCE_BUILD") == "true")
    target = os.getenv("TARGET", "all")
    resume = os.getenv("RESUME_RUN", "")
    if resume and target != "all":
        raise ValueError("Resume only applies to all-platform releases")
    downloads = {}
    for run_id in resume.split(","):
        reusable_artifacts(run_id.strip(), upstream, outputs["smart_commit"], outputs["target_tag"], downloads)
    jobs = matrix(target, downloads)
    outputs["build_jobs"] = bool(jobs["include"])
    outputs["matrix"] = json.dumps(jobs)
    outputs["downloads"] = json.dumps(list(downloads.values()))
    with open(os.environ["GITHUB_OUTPUT"], "a", encoding="utf-8") as out:
        for key, value in outputs.items():
            line = f"{key}={str(value).lower() if isinstance(value, bool) else value}"
            print(line)
            print(line, file=out)
