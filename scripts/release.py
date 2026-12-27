# -*- coding: utf-8 -*-
"""自动发版：按 Conventional Commits 计算 semver 增量，更新 VERSION / CHANGELOG.md，提交并打 tag。

用法：
    python scripts/release.py [--bump major|minor|patch] [--date YYYY-MM-DD] [--push] [--dry-run]

规则：
    - BREAKING CHANGE / type!:  -> major
    - feat:                      -> minor
    - fix: / perf:               -> patch
    - docs/chore/refactor/test/style/build/ci/release: 不触发版本号
"""
from __future__ import annotations

import argparse
import re
import subprocess
import sys
from dataclasses import dataclass, field
from datetime import date, datetime
from pathlib import Path
from typing import Dict, List, Optional, Tuple

ROOT = Path(__file__).resolve().parents[1]
VERSION_FILE = "VERSION"
CHANGELOG_FILE = "CHANGELOG.md"
TAG_PREFIX = "v"
RELEASE_BRANCHES = ("main", "master")

SEMVER_RE = re.compile(r"^(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)$")
DATE_RE = re.compile(r"^\d{4}-\d{2}-\d{2}$")
CONVENTIONAL_RE = re.compile(
    r"^(?P<type>[A-Za-z]+)(?:\((?P<scope>[^()\r\n]+)\))?(?P<breaking>!)?:\s*(?P<subject>\S.*)$"
)
BREAKING_RE = re.compile(r"(?im)^BREAKING[ -]CHANGE:\s*(?P<text>.+)$")
VERSION_HEADING_RE = re.compile(r"^## \[(?P<version>[^\]]+)\] - (?P<date>\d{4}-\d{2}-\d{2})\s*$")
GROUP_HEADING_RE = re.compile(r"^###\s+(?P<title>.+?)\s*$")
ITEM_RE = re.compile(r"^[-*]\s+(?P<text>.+)$")

GROUP_ORDER = ("Added", "Changed", "Deprecated", "Removed", "Fixed", "Security")
BUMP_ORDER = {"patch": 1, "minor": 2, "major": 3}


class ReleaseError(Exception):
    """发版流程受阻（脚本必须以非零退出）。"""


@dataclass
class CommitChange:
    sha: str
    type: str
    scope: str
    subject: str
    breaking: bool
    bump: Optional[str]
    category: Optional[str]


@dataclass
class ReleasePlan:
    old_version: str
    new_version: str
    bump: str
    date: str
    commits: List[CommitChange] = field(default_factory=list)
    section: str = ""


# ---------- semver ----------
def parse_semver(text: str) -> Tuple[int, int, int]:
    match = SEMVER_RE.match(str(text).strip())
    if not match:
        raise ReleaseError(f"版本号格式不是 x.y.z：{text}")
    return int(match.group(1)), int(match.group(2)), int(match.group(3))


def format_semver(parts: Tuple[int, int, int]) -> str:
    return f"{parts[0]}.{parts[1]}.{parts[2]}"


def bump_semver(version: str, bump: str) -> str:
    if bump not in BUMP_ORDER:
        raise ReleaseError(f"不支持的版本增量：{bump}")
    major, minor, patch = parse_semver(version)
    if bump == "major":
        return format_semver((major + 1, 0, 0))
    if bump == "minor":
        return format_semver((major, minor + 1, 0))
    return format_semver((major, minor, patch + 1))


# ---------- git ----------
def _git(repo: Path, *args: str, check: bool = True) -> subprocess.CompletedProcess:
    try:
        result = subprocess.run(
            ["git", "-C", str(repo), *args],
            capture_output=True, text=True, encoding="utf-8", errors="replace",
        )
    except FileNotFoundError:
        raise ReleaseError("找不到 git 命令")
    if check and result.returncode != 0:
        detail = (result.stderr or result.stdout).strip()
        raise ReleaseError(f"git {' '.join(args)} 失败：{detail}")
    return result


def current_branch(repo: Path) -> str:
    return _git(repo, "rev-parse", "--abbrev-ref", "HEAD").stdout.strip()


def working_tree_dirty(repo: Path) -> bool:
    return bool(_git(repo, "status", "--porcelain").stdout.strip())


def head_tags(repo: Path) -> List[str]:
    return [line.strip() for line in _git(repo, "tag", "--points-at", "HEAD").stdout.splitlines()
            if line.strip()]


def short_hash(repo: Path) -> str:
    return _git(repo, "rev-parse", "--short=7", "HEAD").stdout.strip()


def latest_version_tag(repo: Path) -> Optional[str]:
    """返回最近可达的 vX.Y.Z tag；仓库还没有 tag 时返回 None。"""
    result = _git(repo, "describe", "--tags", "--abbrev=0", "--match", f"{TAG_PREFIX}[0-9]*",
                  check=False)
    if result.returncode != 0:
        return None
    tag = result.stdout.strip()
    if not tag:
        return None
    if not tag.startswith(TAG_PREFIX) or not SEMVER_RE.match(tag[1:]):
        raise ReleaseError(f"最近 tag 不是 vX.Y.Z 格式：{tag}")
    return tag


# ---------- VERSION / CHANGELOG ----------
def read_version(repo: Path) -> str:
    path = Path(repo) / VERSION_FILE
    if not path.exists():
        raise ReleaseError(f"找不到 {VERSION_FILE}")
    version = path.read_text(encoding="utf-8-sig").strip()
    parse_semver(version)
    return version


def write_version(repo: Path, version: str) -> None:
    (Path(repo) / VERSION_FILE).write_text(version + "\n", encoding="utf-8")


def sync_release_metadata(repo: Path, version: str) -> None:
    repo = Path(repo)
    replacements = [
        ("package.json", re.compile(r'("version"\s*:\s*")[^\"]+(\")'), rf"\g<1>{version}\g<2>"),
        ("src-tauri/tauri.conf.json", re.compile(r'("version"\s*:\s*")[^\"]+(\")'), rf"\g<1>{version}\g<2>"),
        ("Cargo.toml", re.compile(r'^(version\s*=\s*")[^\"]+(\")', re.MULTILINE), rf"\g<1>{version}\g<2>"),
    ]
    for relative, pattern, replacement in replacements:
        path = repo / relative
        text = path.read_text(encoding="utf-8-sig")
        updated, count = pattern.subn(replacement, text, count=1)
        if count != 1:
            raise ReleaseError(f"无法同步 {relative} 的版本号")
        path.write_text(updated, encoding="utf-8")

    lock_path = repo / "Cargo.lock"
    lock = lock_path.read_text(encoding="utf-8-sig")
    for name in ("mailhub-app", "mailhub-backupd", "mailhub-core", "mailhub-mcp", "mailhub-onboard"):
        pattern = re.compile(
            rf'(\[\[package\]\]\nname = "{re.escape(name)}"\nversion = ")[^\"]+(\")'
        )
        lock, count = pattern.subn(rf"\g<1>{version}\g<2>", lock, count=1)
        if count != 1:
            raise ReleaseError(f"Cargo.lock 里找不到本地包 {name}")
    lock_path.write_text(lock, encoding="utf-8")


def parse_changelog(text: str) -> List[Dict]:
    """解析 Keep a Changelog 格式的 CHANGELOG.md，返回按文件顺序（新到旧）的条目。"""
    entries: List[Dict] = []
    current: Optional[Dict] = None
    group: Optional[Dict] = None
    in_item = False
    for raw_line in text.splitlines():
        line = raw_line.rstrip()
        heading = VERSION_HEADING_RE.match(line)
        if heading:
            version = heading.group("version")
            if not SEMVER_RE.match(version):
                raise ReleaseError(f"CHANGELOG.md 版本号格式不是 x.y.z：{version}")
            current = {"version": version, "date": heading.group("date"), "groups": []}
            entries.append(current)
            group = None
            in_item = False
            continue
        if line.startswith("## "):
            current = None
            group = None
            in_item = False
            continue
        if current is None:
            continue
        group_heading = GROUP_HEADING_RE.match(line)
        if group_heading:
            group = {"title": group_heading.group("title").strip(), "items": []}
            current["groups"].append(group)
            in_item = False
            continue
        item = ITEM_RE.match(line)
        if item and group is not None:
            group["items"].append(item.group("text").strip())
            in_item = True
            continue
        if in_item and group is not None and line.startswith((" ", "\t")) and line.strip():
            group["items"][-1] = group["items"][-1] + " " + line.strip()
            continue
        if line.strip():
            in_item = False
    return entries


def _insert_changelog_section(text: str, section: str) -> str:
    lines = text.splitlines()
    insert_at = None
    for index, line in enumerate(lines):
        if VERSION_HEADING_RE.match(line.rstrip()):
            insert_at = index
            break
    section_text = section.strip("\n")
    if insert_at is None:
        header = text.rstrip()
        if not header:
            header = "# Changelog"
        return f"{header}\n\n{section_text}\n"
    before = "\n".join(lines[:insert_at]).rstrip()
    after = "\n".join(lines[insert_at:]).lstrip("\n").rstrip()
    if before:
        return f"{before}\n\n{section_text}\n\n{after}\n"
    return f"{section_text}\n\n{after}\n"


# ---------- commit parsing ----------
def parse_commit_message(sha: str, subject: str, body: str = "") -> Optional[CommitChange]:
    match = CONVENTIONAL_RE.match(subject.strip())
    if not match:
        return None
    commit_type = match.group("type").lower()
    scope = (match.group("scope") or "").strip()
    commit_subject = match.group("subject").strip()
    breaking = bool(match.group("breaking")) or bool(BREAKING_RE.search(body or ""))

    bump: Optional[str] = None
    if breaking:
        bump = "major"
    elif commit_type == "feat":
        bump = "minor"
    elif commit_type in ("fix", "perf"):
        bump = "patch"

    category: Optional[str] = None
    if breaking:
        category = "Changed"
    elif commit_type == "feat":
        category = "Added"
    elif commit_type == "fix":
        category = "Fixed"
    elif commit_type == "perf":
        category = "Changed"

    return CommitChange(
        sha=sha, type=commit_type, scope=scope, subject=commit_subject,
        breaking=breaking, bump=bump, category=category,
    )


def _is_release_commit(change: CommitChange) -> bool:
    return change.type == "chore" and change.scope == "release"


def collect_commits(repo: Path, since_tag: Optional[str]) -> List[CommitChange]:
    """读取 since_tag..HEAD 的提交（升序），解析 Conventional Commits。"""
    rev_range = f"{since_tag}..HEAD" if since_tag else "HEAD"
    output = _git(repo, "log", "--reverse", "--format=%H%x1f%s%x1f%b%x1e", rev_range).stdout
    changes: List[CommitChange] = []
    for record in output.split("\x1e"):
        record = record.lstrip("\r\n")
        if not record.strip():
            continue
        parts = record.split("\x1f", 2)
        if len(parts) < 2:
            continue
        sha, subject = parts[0].strip(), parts[1].strip()
        body = parts[2] if len(parts) > 2 else ""
        change = parse_commit_message(sha, subject, body)
        if change is None or _is_release_commit(change):
            continue
        changes.append(change)
    return changes


def _group_entries(commits: List[CommitChange]) -> Dict[str, List[str]]:
    groups: Dict[str, List[str]] = {}
    for change in commits:
        if not change.category:
            continue
        groups.setdefault(change.category, []).append(change.subject)
    if not groups:
        groups["Changed"] = ["常规维护与内部调整"]
    return groups


def _render_section(version: str, release_date: str, groups: Dict[str, List[str]]) -> str:
    lines = [f"## [{version}] - {release_date}"]
    ordered = [title for title in GROUP_ORDER if title in groups]
    ordered += [title for title in groups if title not in GROUP_ORDER]
    for title in ordered:
        lines.extend(["", f"### {title}", ""])
        lines.extend(f"- {item}" for item in groups[title])
    return "\n".join(lines) + "\n"


# ---------- release planning / execution ----------
def check_release_context(repo: Path, allow_branch: bool = False) -> str:
    branch = current_branch(repo)
    if branch == "HEAD":
        raise ReleaseError("当前处于 detached HEAD，不能在分离头指针上发版")
    if not allow_branch and branch not in RELEASE_BRANCHES:
        raise ReleaseError(f"请在 main/master 分支发版（当前：{branch}）")
    if working_tree_dirty(repo):
        raise ReleaseError("工作区不干净，请先提交或清理改动后再发版")
    return branch


def plan_release(repo: Path, bump: Optional[str] = None, release_date: Optional[str] = None) -> ReleasePlan:
    if bump is not None and bump not in BUMP_ORDER:
        raise ReleaseError(f"不支持的版本增量：{bump}")
    version = read_version(repo)
    tag = latest_version_tag(repo)
    if tag is not None:
        tag_version = tag[len(TAG_PREFIX):]
        if tag_version != version:
            raise ReleaseError(
                f"{VERSION_FILE}（{version}）与最近 tag {tag} 不一致，禁止手改 {VERSION_FILE}"
            )

    commits = collect_commits(repo, tag)
    detected: Optional[str] = None
    for change in commits:
        if change.bump and (detected is None or BUMP_ORDER[change.bump] > BUMP_ORDER[detected]):
            detected = change.bump
    chosen = bump or detected
    if chosen is None:
        since = f"自 {tag} 以来" if tag else "仓库历史中"
        raise ReleaseError(f"{since}没有可发版的提交（需要 feat / fix / perf / BREAKING CHANGE）")

    new_version = bump_semver(version, chosen)
    if release_date is None:
        release_date = date.today().isoformat()
    if not DATE_RE.match(release_date):
        raise ReleaseError(f"date 格式应为 YYYY-MM-DD：{release_date}")
    try:
        datetime.strptime(release_date, "%Y-%m-%d")
    except ValueError:
        raise ReleaseError(f"date 不是有效日期：{release_date}")

    changelog_path = Path(repo) / CHANGELOG_FILE
    existing = changelog_path.read_text(encoding="utf-8-sig") if changelog_path.exists() else "# Changelog\n"
    if re.search(rf"(?m)^## \[{re.escape(new_version)}\]", existing):
        raise ReleaseError(f"{CHANGELOG_FILE} 中已存在版本 {new_version}")
    groups = _group_entries(commits)
    section = _render_section(new_version, release_date, groups)
    return ReleasePlan(
        old_version=version, new_version=new_version, bump=chosen,
        date=release_date, commits=commits, section=section,
    )


def apply_release(repo: Path, plan: ReleasePlan) -> None:
    repo = Path(repo)
    write_version(repo, plan.new_version)
    sync_release_metadata(repo, plan.new_version)
    changelog_path = repo / CHANGELOG_FILE
    existing = changelog_path.read_text(encoding="utf-8-sig") if changelog_path.exists() else "# Changelog\n"
    changelog_path.write_text(_insert_changelog_section(existing, plan.section), encoding="utf-8")

    tag_name = f"{TAG_PREFIX}{plan.new_version}"
    if tag_name in _git(repo, "tag", "--list", tag_name).stdout.split():
        raise ReleaseError(f"tag {tag_name} 已存在")
    _git(repo, "add", VERSION_FILE, CHANGELOG_FILE, "package.json", "src-tauri/tauri.conf.json", "Cargo.toml", "Cargo.lock")
    _git(repo, "commit", "-m", f"chore(release): {tag_name}")
    _git(repo, "tag", "-a", tag_name, "-m", tag_name)


def push_release(repo: Path) -> str:
    branch = current_branch(repo)
    remote = _git(repo, "remote", check=False)
    if remote.returncode != 0 or "origin" not in remote.stdout.split():
        raise ReleaseError("没有配置 origin 远程仓库，无法推送")
    _git(repo, "push", "--follow-tags", "origin", branch)
    return branch


def _print_plan(plan: ReleasePlan, dry_run: bool) -> None:
    print(f"版本号：{plan.old_version} -> {plan.new_version}（{plan.bump}）")
    print("更新条目：")
    print(plan.section.rstrip())
    if dry_run:
        print("（dry-run）未写入任何文件")


def main(argv: Optional[List[str]] = None) -> int:
    try:
        sys.stdout.reconfigure(encoding="utf-8", errors="replace")
    except Exception:  # noqa: BLE001
        pass
    parser = argparse.ArgumentParser(description="按 Conventional Commits 自动发版")
    parser.add_argument("--repo-root", default=str(ROOT))
    parser.add_argument("--bump", choices=("major", "minor", "patch"), default=None)
    parser.add_argument("--date", default=None, help="发版日期 YYYY-MM-DD，默认今天")
    parser.add_argument("--push", action="store_true", help="提交打 tag 后推送 origin")
    parser.add_argument("--dry-run", action="store_true", help="只打印计划，不写入")
    parser.add_argument("--allow-branch", action="store_true", help="允许在非 main/master 分支发版")
    args = parser.parse_args(argv)

    try:
        repo = Path(args.repo_root).resolve()
        check_release_context(repo, args.allow_branch)
        plan = plan_release(repo, args.bump, args.date)
        _print_plan(plan, args.dry_run)
        if args.dry_run:
            return 0
        apply_release(repo, plan)
        tag_name = f"{TAG_PREFIX}{plan.new_version}"
        print(f"已更新 {VERSION_FILE}、{CHANGELOG_FILE}")
        print(f"已提交：chore(release): {tag_name}")
        print(f"已打标签：{tag_name}")
        if args.push:
            branch = push_release(repo)
            print(f"已推送 origin/{branch} 和标签 {tag_name}")
        else:
            print("下一步：运行 node scripts/publish-update.mjs 构建、签名并发布；需要推送时执行 git push --follow-tags")
    except ReleaseError as exc:
        print(f"发版失败：{exc}")
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
