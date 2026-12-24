#!/usr/bin/env python3
"""Check that docs/contracts/*.md enumerates the engine's public surface.

Ground truth (from Rust source, declaration order preserved):

* protocol methods -- the string-literal match arms of
  ``AppHost::execute`` dispatch in
  ``crates/aragent-engine/src/engine.rs`` (``session.*``, ``turn.*``,
  ``queue.*``, ``approval.respond``, ``ask.respond``, ``models.list``);
* builtin tools -- the registration order of ``default_registry()`` in
  ``crates/aragent-engine/src/tools/mod.rs``, mapped from each
  ``Arc::new(XxxTool)`` to its wire name via that tool's
  ``impl Tool ... fn name()`` literal.

Documented names are extracted from ``docs/contracts/*.md`` mentions in
inline code spans (backticks) and in table rows.  Extraction judgment
calls (tuned against the current corpus, which contains no method/tool
enumeration at all):

* Methods: dotted ``namespace.name`` tokens in code spans or table
  rows.  File names (``cap.rs``, ``mcp.rs`` ...) and journal/live
  *event* types (``turn.started``, ``session.header``,
  ``approval.requested`` ...) are excluded -- they are not dispatch
  methods.  The namespace must be one of the dispatch namespaces, so a
  documented-but-absent method in a brand-new namespace is not caught;
  a ground-truth method in a new namespace still is (its namespace is
  derived from the dispatch itself).
* Tools (coverage): any code-span token or table first-cell token
  equal to a ground-truth tool name counts as documented (handles
  `` `read` ``, `` `read`/`glob` `` and slash lists in one span).
* Tools (documented-but-absent): only table first-cell single-token
  candidates are considered.  Bare code-span words are too ambiguous
  to declare stale tools (`` `exit` ``, `` `env` `` ...), whereas a
  first table cell is enumeration-shaped.

Usage:
    python3 scripts/enumerate-contracts.py           # print drift report
    python3 scripts/enumerate-contracts.py --check   # exit 1 on drift (CI)

Stdlib only.  This is a standalone script (not folded into
.github/scripts/check-docs.py) because check-docs.py validates corpus
layout/frontmatter/links over all of docs/, while this check is a
source-vs-contracts enumeration gate over two specific Rust sites;
keeping it next to scripts/gen-protocol-dto.py (same --check shape)
lets the two drift gates evolve independently.  docs-lint runs both.

Exit codes: 0 = report printed / no drift with --check; 1 = drift
with --check; 2 = ground-truth extraction failure.
"""

from __future__ import annotations

import argparse
import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
ENGINE_RS = ROOT / "crates" / "aragent-engine" / "src" / "engine.rs"
TOOLS_MOD_RS = ROOT / "crates" / "aragent-engine" / "src" / "tools" / "mod.rs"
TOOLS_DIR = TOOLS_MOD_RS.parent
CONTRACTS_DIR = ROOT / "docs" / "contracts"

ARM_RE = re.compile(
    r'^[ \t]*"((?:[a-z][a-z0-9_]*\.)+[a-z][a-z0-9_]*)"\s*=>', re.MULTILINE
)
MATCH_RE = re.compile(r"match\s+method\s*\{")
OTHER_ARM_RE = re.compile(r"^[ \t]*other\s*=>", re.MULTILINE)
REGISTRY_RE = re.compile(r"Arc::new\((\w+Tool)\)")
IMPL_TOOL_RE = re.compile(r"impl\s+(?:crate::ports::|crate::)?Tool\s+for\s+(\w+)")
FN_NAME_RE = re.compile(r'fn\s+name\(&self\)[^/{]*\{\s*"([^"]+)"', re.DOTALL)
SPAN_RE = re.compile(r"`([^`\n]+)`")
FENCE_RE = re.compile(r"```.*?```", re.DOTALL)
DOTTED_RE = re.compile(r"\b([a-z][a-z0-9_]*\.[a-z][a-z0-9_]*)\b")
TOKEN_RE = re.compile(r"[a-z][a-z0-9_]*")
SINGLE_TOKEN_RE = re.compile(r"^[a-z][a-z0-9_]*$")

# File-name suffixes that look dotted but are never protocol methods.
FILE_SUFFIXES = {
    "rs", "md", "py", "toml", "yml", "yaml", "json", "txt", "lock",
    "sh", "kts", "go", "kt", "env",
}
# Journal/live event types sharing the method namespaces.
EVENT_NAMES = {
    "approval.requested",
    "ask.requested",
    "protocol.error",
    "session.compacted",
    "session.header",
    "session.renamed",
    "session.rewound",
    "turn.finished",
    "turn.started",
}


class ExtractionError(Exception):
    pass


def ground_truth_methods() -> list[str]:
    text = ENGINE_RS.read_text(encoding="utf-8")
    match = MATCH_RE.search(text)
    if match is None:
        raise ExtractionError(f"no `match method` dispatch in {ENGINE_RS}")
    stop = OTHER_ARM_RE.search(text, match.end())
    if stop is None:
        raise ExtractionError("dispatch match has no `other =>` arm terminator")
    methods = ARM_RE.findall(text[match.start() : stop.start()])
    if not methods:
        raise ExtractionError("no string-literal arms found in dispatch match")
    return list(dict.fromkeys(methods))


def tool_wire_names() -> dict[str, str]:
    """Map tool struct name -> wire name from `impl Tool ... fn name()`."""
    names: dict[str, str] = {}
    for path in sorted(TOOLS_DIR.glob("*.rs")):
        if path == TOOLS_MOD_RS:
            continue
        text = path.read_text(encoding="utf-8")
        for impl in IMPL_TOOL_RE.finditer(text):
            name_match = FN_NAME_RE.search(text, impl.end())
            if name_match is None:
                continue
            struct, wire = impl.group(1), name_match.group(1)
            if struct in names and names[struct] != wire:
                raise ExtractionError(
                    f"conflicting wire names for {struct}: "
                    f"{names[struct]!r} vs {wire!r} in {path}"
                )
            names[struct] = wire
    return names


def ground_truth_tools() -> list[str]:
    text = TOOLS_MOD_RS.read_text(encoding="utf-8")
    registry = REGISTRY_RE.search(text)
    # Registration order is the Arc::new(...) sequence inside
    # default_registry(); scope to that function body.
    fn_start = text.find("pub fn default_registry()")
    if fn_start < 0:
        raise ExtractionError("default_registry() not found in tools/mod.rs")
    body_end = text.find("\n}\n", fn_start)
    if body_end < 0:
        raise ExtractionError("default_registry() body not terminated")
    structs = REGISTRY_RE.findall(text[fn_start:body_end])
    if not structs:
        raise ExtractionError("no Arc::new(*Tool) entries in default_registry()")
    wire_names = tool_wire_names()
    tools: list[str] = []
    for struct in structs:
        wire = wire_names.get(struct)
        if wire is None:
            raise ExtractionError(f"no `impl Tool ... fn name()` for {struct}")
        tools.append(wire)
    return list(dict.fromkeys(tools))


def documented_names(
    methods: list[str], tools: list[str]
) -> tuple[set[str], set[str], set[str]]:
    """Return (documented methods, documented tools, absent-tool candidates)."""
    namespaces = {m.split(".", 1)[0] for m in methods}
    tool_set = set(tools)
    doc_methods: set[str] = set()
    doc_tools: set[str] = set()
    absent_tool_candidates: set[str] = set()

    for path in sorted(CONTRACTS_DIR.glob("*.md")):
        text = path.read_text(encoding="utf-8")
        span_text = FENCE_RE.sub("", text)

        def note_method(token: str) -> None:
            namespace, _, suffix = token.partition(".")
            if suffix in FILE_SUFFIXES or token in EVENT_NAMES:
                return
            if namespace in namespaces:
                doc_methods.add(token)

        for span in SPAN_RE.findall(span_text):
            for token in DOTTED_RE.findall(span):
                note_method(token)
            for token in TOKEN_RE.findall(span):
                if token in tool_set:
                    doc_tools.add(token)

        in_fence = False
        for line in text.splitlines():
            if line.strip().startswith("```"):
                in_fence = not in_fence
                continue
            if in_fence or not line.strip().startswith("|"):
                continue
            for token in DOTTED_RE.findall(line):
                note_method(token)
            cells = line.split("|")
            if len(cells) > 2:
                first = cells[1].strip().strip("*").strip("`").strip()
                if first and SINGLE_TOKEN_RE.match(first):
                    absent_tool_candidates.add(first)
                    if first in tool_set:
                        doc_tools.add(first)
    return doc_methods, doc_tools, absent_tool_candidates


def main(argv: list[str] | None = None) -> int:
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument(
        "--check",
        action="store_true",
        help="exit 1 on enumeration drift (CI)",
    )
    args = ap.parse_args(argv)

    try:
        methods = ground_truth_methods()
        tools = ground_truth_tools()
    except ExtractionError as error:
        print(f"error: {error}", file=sys.stderr)
        return 2

    doc_files = sorted(CONTRACTS_DIR.glob("*.md"))
    if not doc_files:
        print(f"error: no contract docs under {CONTRACTS_DIR}", file=sys.stderr)
        return 2
    doc_methods, doc_tools, tool_candidates = documented_names(methods, tools)

    undocumented_methods = [m for m in methods if m not in doc_methods]
    undocumented_tools = [t for t in tools if t not in doc_tools]
    absent_methods = sorted(doc_methods - set(methods))
    absent_tools = sorted(tool_candidates - set(tools))
    drift = undocumented_methods + undocumented_tools + absent_methods + absent_tools

    print(f"protocol methods (engine.rs dispatch): {len(methods)}")
    print(f"builtin tools (default_registry order): {len(tools)}")
    print(
        "contract docs scanned: "
        + ", ".join(p.relative_to(ROOT).as_posix() for p in doc_files)
    )
    print(f"documented methods: {len(doc_methods & set(methods))}/{len(methods)}")
    print(f"documented tools: {len(doc_tools & set(tools))}/{len(tools)}")

    def section(title: str, names: list[str]) -> None:
        print(f"{title}: {len(names)}")
        for name in names:
            print(f"  {name}")

    section("undocumented methods (in dispatch, absent from docs/contracts/)",
            undocumented_methods)
    section("undocumented tools (in default_registry(), absent from docs/contracts/)",
            undocumented_tools)
    section("documented-but-absent methods (in docs/contracts/, not in dispatch)",
            absent_methods)
    section("documented-but-absent tools (table first-cell, not in registry)",
            absent_tools)

    if drift:
        print(f"result: DRIFT ({len(drift)} name(s))")
        return 1 if args.check else 0
    print("result: OK (no drift)")
    return 0


if __name__ == "__main__":
    sys.exit(main())
