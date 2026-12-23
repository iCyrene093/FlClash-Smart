"""Notify the maintainer of each new GoKernelSmart head and highlight Smart changes."""
import argparse
import json
import os
from pathlib import Path
import re
import subprocess
import tempfile

if __package__:
    from .check_upstream import SMART_BASELINE as BASELINE, smart_commit
else:
    from check_upstream import SMART_BASELINE as BASELINE, smart_commit

UPSTREAM = "https://github.com/iCyrene093/GoKernelSmart"
MARKER = re.compile(r"<!-- concord-smart-review-iCyrene093: ([0-9a-f]{40}) -->")
CONFIG_KEY = re.compile(r"smart|lightgbm|lgbm|collectdata|sample.rate|prefer.asn", re.I)


def gh(*args):
    return subprocess.check_output(["gh", *args], text=True)


def watched(path):
    return path.endswith(".go") and not path.endswith("_test.go") and (
        path.startswith("component/smart/")
        or path.startswith("adapter/outboundgroup/smart")
        or path.startswith(("tunnel/statistic/", "component/slowdown/"))
        or path in {"tunnel/tunnel.go", "tunnel/retry.go", "adapter/adapter.go"}
    )


def changes(base, head):
    # Compare complete trees, including rewritten branch history. GitHub's
    # compare API truncates large file lists and assumes an ancestor relation.
    with tempfile.TemporaryDirectory() as directory:
        def git(*args):
            return subprocess.check_output(["git", "-C", directory, *args], text=True)
        git("init", "--quiet")
        for commit in dict.fromkeys((base, head)):
            git("fetch", "--quiet", "--depth=1", UPSTREAM + ".git", commit)
        paths = git("diff", "--no-renames", "--name-only", base, head).splitlines()
        result = []
        for path in paths:
            if watched(path):
                result.append(path)
            elif path.endswith(".go") and not path.endswith("_test.go"):
                diff = git("diff", "--unified=0", base, head, "--", path)
                lines = [line[1:] for line in diff.splitlines()
                         if line.startswith(("+", "-")) and not line.startswith(("+++", "---"))]
                if any(CONFIG_KEY.search(line) for line in lines):
                    result.append(path)
        # Every new head deserves a notification, even a merge with no tree
        # changes. Only the Smart subset needs a detailed file list.
        summary = [f"本次共变更 {len(paths)} 个文件。"]
        if result:
            summary.append(f"其中 {len(result)} 个文件可能涉及 Smart，需人工检查 Rust 适配。")
            summary.append("")
            summary.extend(f"- `{path[:300]}`" for path in result[:100])
            if len(result) > 100:
                summary.append("仅列出前 100 个文件，其余请查看完整差异。")
        else:
            summary.append("按现有检测规则，未发现涉及 Smart 的源码变化。")
        return summary


def review_body(owner, base, head, summary):
    listing = "\n".join(summary)
    return f"""<!-- concord-smart-review-iCyrene093: {head} -->
@{owner}，GoKernelSmart 的 `main-smart` 分支已更新。

[查看完整差异]({UPSTREAM}/compare/{base}...{head}) · [查看目标提交]({UPSTREAM}/commit/{head})

{listing}

上游提交仅触发通知。构建使用固定版本的分类表，Go 代码不会自动移植到 Rust。如需发布适配结果，请在完成审查和验证后递增 `PORT_REVISION`。
"""


def main(dry_run=False):
    repo = os.environ["GITHUB_REPOSITORY"]
    owner = os.getenv("SMART_NOTIFY_USER") or repo.split("/")[0]
    if not re.fullmatch(r"[A-Za-z0-9][A-Za-z0-9-]{0,38}", owner):
        raise ValueError("SMART_NOTIFY_USER must be a GitHub username")
    head = smart_commit()
    issues = []
    page = 1
    while True:
        batch = json.loads(gh("api", f"repos/{repo}/issues?state=all&sort=created&direction=desc&per_page=100&page={page}"))
        issues.extend(batch)
        if len(batch) < 100:
            break
        page += 1
    previous = []
    for issue in issues:
        if "pull_request" in issue or issue["user"]["login"] not in (owner, "github-actions[bot]"):
            continue
        match = MARKER.search(issue.get("body") or "")
        if match:
            previous.append(match[1])
    if head in previous or (not previous and head == BASELINE):
        print(f"Already reviewed or notified: {head}")
        return
    base = previous[0] if previous else BASELINE
    try:
        summary = changes(base, head)
    except subprocess.CalledProcessError:
        # A rewritten branch can make the previous commit unreachable.
        summary = ["无法比较上游源码，请手动检查本次更新是否需要适配。"]
    if not summary:
        return
    body = review_body(owner, base, head, summary)
    if dry_run:
        print(body)
        return
    # One issue per target revision, regardless of whether older issues are closed.
    with tempfile.TemporaryDirectory() as directory:
        path = Path(directory, "issue.md")
        path.write_text(body, encoding="utf-8")
        print(gh("issue", "create", "--repo", repo, "--title",
                 f"GoKernelSmart 上游更新（{head[:12]}）", "--body-file", str(path)).strip())


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--dry-run", action="store_true")
    main(parser.parse_args().dry_run)
