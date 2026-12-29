#!/usr/bin/env python3
"""Validate the documentation corpus layout, frontmatter, and links.

Standard library only.  Run from the repository root:

    python3 .github/scripts/check-docs.py

Exits non-zero and prints every problem it finds.
"""

from __future__ import annotations

import datetime
import os
import re
import subprocess
import sys
from pathlib import Path

REPO = Path(__file__).resolve().parents[2]
DOCS = REPO / "docs"
README = DOCS / "README.md"

ALLOWED_DIRS = ("architecture", "contracts", "decisions", "status", "archive", "specs")
INDEXED_DIRS = ("architecture", "contracts", "decisions", "status", "specs")

KINDS = {"status", "decision", "architecture", "contract", "archive", "index"}
STATUSES = {"active", "historical", "superseded", "draft"}
DOMAINS = {"core", "android", "router", "runtime", "security", "cross-platform", "meta"}
FRONTMATTER_KEYS = ("title", "kind", "status", "date", "updated", "domain")

LINK_RE = re.compile(r"\[[^\]]*\]\(([^)\s]+)(?:\s+\"[^\"]*\")?\)")
FENCE_RE = re.compile(r"```.*?```", re.DOTALL)
SCHEME_RE = re.compile(r"^[A-Za-z][A-Za-z0-9+.-]*:")
DATE_RE = re.compile(r"^\d{4}-\d{2}-\d{2}$")
SPEC_DOCS_RE = re.compile(r"docs/[A-Za-z0-9_./-]+\.md")
FILENAME_DATE_RE = re.compile(r"-(\d{4}-\d{2}-\d{2})\.md$")
FRONTMATTER_BLOCK_RE = re.compile(r"^---\n.*?\n---\n", re.DOTALL)
HEADING_RE = re.compile(r"^(#{1,6})\s+")
EMPTY_HEADING_RE = re.compile(r"^#{1,6}\s*$")

errors: list[str] = []
notes: list[str] = []


def rel(path: Path) -> str:
    return path.relative_to(REPO).as_posix()


def read(path: Path) -> str:
    return path.read_text(encoding="utf-8")


def parse_frontmatter(path: Path, text: str) -> dict[str, str]:
    """Parse the simple ``key: value`` YAML block we use; no PyYAML."""
    if not text.startswith("---\n"):
        errors.append(f"{rel(path)}: missing YAML frontmatter")
        return {}
    end = text.find("\n---\n", 4)
    if end < 0:
        errors.append(f"{rel(path)}: unterminated YAML frontmatter")
        return {}
    data: dict[str, str] = {}
    for lineno, line in enumerate(text[4:end].splitlines(), start=2):
        if not line.strip():
            continue
        if line.lstrip().startswith("#"):
            continue
        key, sep, value = line.partition(":")
        if not sep:
            errors.append(f"{rel(path)}:{lineno}: frontmatter line is not 'key: value'")
            continue
        key = key.strip()
        value = value.strip()
        if len(value) >= 2 and value[0] == value[-1] == '"':
            value = value[1:-1]
        data[key] = value
    return data


def resolves_superseded_by(path: Path, target: str) -> bool:
    candidates = [
        REPO / target,
        DOCS / target,
        Path(os.path.normpath(path.parent / target)),
    ]
    return any(candidate.is_file() for candidate in candidates)


def check_frontmatter(path: Path, text: str) -> dict[str, str]:
    data = parse_frontmatter(path, text)
    if not data:
        return {}
    for key in FRONTMATTER_KEYS:
        if key not in data:
            errors.append(f"{rel(path)}: frontmatter missing '{key}'")
    if not data.get("title"):
        errors.append(f"{rel(path)}: frontmatter 'title' is empty")
    kind = data.get("kind")
    if kind is not None and kind not in KINDS:
        errors.append(f"{rel(path)}: invalid kind '{kind}' (allowed: {sorted(KINDS)})")
    status = data.get("status")
    if status is not None and status not in STATUSES:
        errors.append(f"{rel(path)}: invalid status '{status}' (allowed: {sorted(STATUSES)})")
    domain = data.get("domain")
    if domain is not None and domain not in DOMAINS:
        errors.append(f"{rel(path)}: invalid domain '{domain}' (allowed: {sorted(DOMAINS)})")
    parsed_dates: dict[str, datetime.date] = {}
    for key in ("date", "updated"):
        value = data.get(key)
        if value is None:
            continue
        if not DATE_RE.match(value):
            errors.append(f"{rel(path)}: '{key}' is not YYYY-MM-DD: {value!r}")
            continue
        try:
            parsed_dates[key] = datetime.date.fromisoformat(value)
        except ValueError:
            errors.append(f"{rel(path)}: '{key}' is not a valid date: {value!r}")
    if "date" in parsed_dates and "updated" in parsed_dates:
        if parsed_dates["updated"] < parsed_dates["date"]:
            errors.append(
                f"{rel(path)}: 'updated' {data['updated']} is before 'date' {data['date']}"
            )
    filename_date = FILENAME_DATE_RE.search(path.name)
    if filename_date and data.get("date") and filename_date.group(1) != data["date"]:
        errors.append(
            f"{rel(path)}: filename date {filename_date.group(1)} "
            f"!= frontmatter date {data['date']}"
        )
    if kind == "index" and path != README:
        errors.append(f"{rel(path)}: 'kind: index' is reserved for docs/README.md")
    if path == README and kind is not None and kind != "index":
        errors.append("docs/README.md: kind must be 'index'")
    in_archive = path.parent == DOCS / "archive"
    if in_archive:
        if kind is not None and kind != "archive":
            errors.append(f"{rel(path)}: files in docs/archive/ must have kind 'archive'")
        if status is not None and status != "superseded":
            errors.append(
                f"{rel(path)}: files in docs/archive/ must have status 'superseded'"
            )
    elif status == "superseded":
        errors.append(f"{rel(path)}: superseded docs must live in docs/archive/")
    if status == "superseded":
        for key in ("superseded_by", "archived_reason"):
            if not data.get(key):
                errors.append(f"{rel(path)}: superseded frontmatter missing '{key}'")
        target = data.get("superseded_by")
        if target and not resolves_superseded_by(path, target):
            errors.append(
                f"{rel(path)}: 'superseded_by' does not resolve to an existing doc: {target!r}"
            )
    return data


def check_headings(path: Path, text: str, status: str | None) -> None:
    body = FRONTMATTER_BLOCK_RE.sub("", text, count=1)
    in_fence = False
    previous_level = 0
    h1_count = 0
    for lineno, line in enumerate(body.splitlines(), start=1):
        stripped = line.lstrip()
        if stripped.startswith("```") or stripped.startswith("~~~"):
            in_fence = not in_fence
            continue
        if in_fence:
            continue
        if EMPTY_HEADING_RE.match(line):
            errors.append(f"{rel(path)}:{lineno}: empty heading")
            continue
        match = HEADING_RE.match(line)
        if not match:
            continue
        level = len(match.group(1))
        if previous_level and level > previous_level + 1:
            errors.append(
                f"{rel(path)}:{lineno}: heading level skipped "
                f"(h{previous_level} -> h{level})"
            )
        previous_level = level
        if level == 1:
            h1_count += 1
    if status in {"active", "draft"} and h1_count != 1:
        notes.append(
            f"{rel(path)}: has {h1_count} H1 heading(s), expected exactly 1 "
            "(grandfathered verbatim imports warn only)"
        )


def check_layout(docs_files: list[Path]) -> None:
    if not README.is_file():
        errors.append("docs/README.md is missing")
    for path in docs_files:
        parts = path.relative_to(DOCS).parts
        if path == README:
            continue
        if len(parts) == 2 and parts[0] in ALLOWED_DIRS:
            continue
        errors.append(
            f"{rel(path)}: docs files must be docs/README.md or "
            f"docs/{{{','.join(ALLOWED_DIRS)}}}/<name>.md"
        )
    sup = DOCS / "superpowers"
    if sup.exists():
        errors.append("docs/superpowers/ must not exist after the docs unification")


INLINE_CODE_RE = re.compile(r"`[^`\n]*`")


def strip_code(text: str) -> str:
    # Fenced blocks and single-line inline code spans are prose
    # examples, not navigable links (e.g. describing `[text](href)`
    # rewrite syntax). Real links live outside code spans.
    return INLINE_CODE_RE.sub("", FENCE_RE.sub("", text))


def resolve_link(source: Path, target: str) -> Path | None:
    """Return the repo path a local link points at, or None if it is external."""
    if target.startswith("#") or target.startswith("//"):
        return None
    if SCHEME_RE.match(target):
        # http:, https:, mailto:, and non-file internal schemes.
        return None
    bare = target.split("#", 1)[0]
    if not bare:
        return None
    if os.path.isabs(bare):
        candidate = Path(os.path.normpath(bare))
    else:
        candidate = Path(os.path.normpath(source.parent / bare))
    resolved = candidate.resolve()
    try:
        resolved.relative_to(REPO)
    except ValueError:
        # Local-environment reference that escapes the repository; not a repo file.
        notes.append(f"{rel(source)}: link outside repository skipped: {target}")
        return None
    return resolved


def check_links(path: Path, text: str) -> None:
    for match in LINK_RE.finditer(strip_code(text)):
        target = match.group(1)
        resolved = resolve_link(path, target)
        if resolved is not None and not resolved.exists():
            errors.append(f"{rel(path)}: broken link {target!r} -> {rel(resolved)}")


def check_specs_refs() -> None:
    specs = REPO / "specs"
    if not specs.exists():
        return
    for path in sorted(specs.rglob("*")):
        if path.suffix not in {".md", ".yaml", ".yml"} or not path.is_file():
            continue
        for target in sorted(set(SPEC_DOCS_RE.findall(read(path)))):
            if not (REPO / target).is_file():
                errors.append(f"{rel(path)}: references missing docs file {target!r}")


def check_readme_index(docs_files: list[Path]) -> None:
    if not README.is_file():
        return
    readme = read(README)
    for path in docs_files:
        parts = path.relative_to(DOCS).parts
        if len(parts) != 2 or parts[0] not in INDEXED_DIRS:
            continue
        token = path.relative_to(DOCS).as_posix()
        row_count = len(re.findall(rf"^\| `{re.escape(token)}`", readme, re.MULTILINE))
        if row_count > 1:
            errors.append(f"docs/README.md: duplicate index rows for {token}")
        elif row_count == 0 and token not in readme:
            errors.append(f"docs/README.md: does not index {token}")


def tracked_root_markdown() -> list[Path]:
    try:
        result = subprocess.run(
            ["git", "ls-files", "--", "*.md"],
            cwd=REPO,
            capture_output=True,
            text=True,
            timeout=30,
            check=False,
        )
    except Exception:
        result = None
    if result is not None and result.returncode == 0:
        return [
            REPO / name
            for name in result.stdout.splitlines()
            if name and "/" not in name
        ]
    return sorted(REPO.glob("*.md"))


def check_root_markdown() -> None:
    for path in tracked_root_markdown():
        # Repo-root contract files for agent self-development (plan
        # block E.3): README.md, PLAN.md and AGENTS.md live at root.
        if path.name in {"README.md", "PLAN.md", "AGENTS.md"}:
            continue
        errors.append(
            f"{rel(path)}: root markdown outside docs/ is not allowed "
            "(move it under docs/; gitignored *.local.md stays local)"
        )


def main() -> int:
    docs_files = sorted(DOCS.rglob("*.md")) if DOCS.exists() else []
    texts: dict[Path, str] = {}
    titles: dict[str, Path] = {}
    for path in docs_files:
        text = read(path)
        texts[path] = text
        data = check_frontmatter(path, text)
        title = data.get("title")
        if title:
            if title in titles:
                errors.append(
                    f"{rel(path)}: duplicate title {title!r} "
                    f"(also in {rel(titles[title])})"
                )
            else:
                titles[title] = path
        check_headings(path, text, data.get("status"))
        check_links(path, text)

    check_layout(docs_files)
    check_readme_index(docs_files)
    check_root_markdown()

    root_readme = REPO / "README.md"
    if root_readme.is_file():
        check_links(root_readme, read(root_readme))
    else:
        errors.append("README.md is missing")

    check_specs_refs()

    if notes:
        for note in notes:
            print(f"note: {note}")
    if errors:
        print(f"\n{len(errors)} error(s):")
        for error in errors:
            print(f"  - {error}")
        return 1
    print(
        f"docs lint OK: {len(docs_files)} docs, "
        f"frontmatter, links, specs references, and README index validated"
    )
    return 0


if __name__ == "__main__":
    sys.exit(main())
