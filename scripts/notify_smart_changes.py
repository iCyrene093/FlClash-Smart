"""Notify the maintainer when GoKernelSmart sources need port review."""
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
        paths = git("diff", "--name-only", base, head).splitlines()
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
        return result


def review_body(owner, base, head, files):
    listing = "\n".join(f"- `{path}`" for path in files)
    return f"""<!-- concord-smart-review-iCyrene093: {head} -->
@{owner}，GoKernelSmart 的 Smart 相关源码发生变化，需要人工评估并适配 Concord 的 Rust 实现。

本次比较从 `{base}` 到 `{head}`，对应上游 `main-smart` 分支。

[查看完整差异]({UPSTREAM}/compare/{base}...{head}) · [查看目标提交]({UPSTREAM}/commit/{head})

涉及以下文件。

{listing}

请重点检查 LightGBM 特征和模型格式、节点评分、连接统计、采集字段及配置语义，并视需要更新本仓库的 `concord/smart/` 和 `concord/integration.patch`。

自动构建只提取上游分类表，Go 算法不会自动移植成 Rust。本提醒依据源码变化，可能包含注释、重构或分类表调整，需人工判断实际适配范围。关闭此 Issue 不会自动修改内核，也不会针对同一目标提交重复提醒。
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
    if head == BASELINE or head in previous:
        print(f"No new Smart revision to notify: {head}")
        return
    base = previous[0] if previous else BASELINE
    files = changes(base, head)
    if not files:
        print(f"No Smart source changes between {base} and {head}")
        return
    body = review_body(owner, base, head, files)
    if dry_run:
        print(body)
        return
    # One issue per target revision, regardless of whether older issues are closed.
    with tempfile.TemporaryDirectory() as directory:
        path = Path(directory, "issue.md")
        path.write_text(body, encoding="utf-8")
        print(gh("issue", "create", "--repo", repo, "--title",
                 f"Concord Smart 需人工适配上游更新（{head[:12]}）", "--body-file", str(path)).strip())


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--dry-run", action="store_true")
    main(parser.parse_args().dry_run)
