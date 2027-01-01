#!/usr/bin/env python3
"""Check that docs/contracts/*.md enumerates the engine's public surface.

Ground truth (from Rust source, declaration order preserved):

* protocol methods -- the string-literal match arms of
  ``AppHost::execute`` dispatch in
  ``crates/aragent-engine/src/app_host.rs`` (``session.*``, ``turn.*``,
  ``queue.*``, ``approval.respond``, ``ask.respond``, ``models.list``);
* builtin tools -- the registration order of ``default_registry()`` in
  ``crates/aragent-engine/src/tools/mod.rs``, mapped from each
  ``Arc::new(XxxTool)`` to its wire name via that tool's
  ``impl Tool ... fn name()`` literal, followed by the explicit
  ``HOST_REGISTERED_TOOLS`` allow-list for tools the host constructs
  outside the stateless default registry (``task``).

Documented names are extracted from ``docs/contracts/*.md`` mentions in
inline code spans (backticks) and in table rows.  Extraction judgment
calls (tuned against the current corpus):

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
DISPATCH_RS = ROOT / "crates" / "aragent-engine" / "src" / "app_host.rs"
PROTOCOL_RS = ROOT / "crates" / "aragent-engine" / "src" / "protocol.rs"
TOOLS_MOD_RS = ROOT / "crates" / "aragent-engine" / "src" / "tools" / "mod.rs"
TOOLS_DIR = TOOLS_MOD_RS.parent
CONTRACTS_DIR = ROOT / "docs" / "contracts"

ARM_RE = re.compile(
    r'^[ \t]*"((?:[a-z][a-z0-9_]*\.)+[a-z][a-z0-9_]*)"\s*=>', re.MULTILINE
)
MATCH_RE = re.compile(r"match\s+method\s*\{")
OTHER_ARM_RE = re.compile(r"^[ \t]*other\s*=>", re.MULTILINE)
ARM_BODY_RE = re.compile(
    r'^[ \t]*"((?:[a-z][a-z0-9_]*\.)+[a-z][a-z0-9_]*)"\s*=>\s*(.+?)(?=^[ \t]*(?:"(?:[a-z][a-z0-9_]*\.)+[a-z][a-z0-9_]*"\s*=>|other\s*=>))',
    re.MULTILINE | re.DOTALL,
)
PARSE_PARAMS_RE = re.compile(r"parse_params::<(\w+)>|let\s+params:\s*(\w+)\s*=\s*parse_params\(")
STRUCT_RE = re.compile(
    r"(?:#\[derive\([^\n]*Deserialize[^\n]*\)\]\s*(?:#\[[^\n]+\]\s*)*)pub\s+struct\s+(\w+)\s*(?:\{\s*\}|\{(.*?)\n\})",
    re.DOTALL,
)
FIELD_RE = re.compile(r"^[ \t]*pub\s+([a-z_][a-z0-9_]*)\s*:\s*([^,\n]+)", re.MULTILINE)
SCHEMA_FN_RE = re.compile(r"fn\s+schema\(&self\)\s*->\s*Value\s*\{")
PROP_SECTION_RE = re.compile(r'"properties"\s*:\s*\{')
PROP_KEY_RE = re.compile(r'^[ \t]*"([a-zA-Z_][a-zA-Z0-9_]*)"\s*:\s*(?:\{|json!)', re.MULTILINE)
REQ_TOP_RE = re.compile(r'^\t\t\t"required"\s*:\s*\[([^\]]*)\]', re.MULTILINE)
REGISTRY_RE = re.compile(r"Arc::new\((\w+Tool)\)")
# Tools deliberately absent from `default_registry()` because they carry
# host state (spawner seam + semaphore) and are injected by AppHost.
HOST_REGISTERED_TOOLS = ["TaskTool"]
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
    text = DISPATCH_RS.read_text(encoding="utf-8")
    match = MATCH_RE.search(text)
    if match is None:
        raise ExtractionError(f"no `match method` dispatch in {DISPATCH_RS}")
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
    for struct in HOST_REGISTERED_TOOLS:
        wire = wire_names.get(struct)
        if wire is None:
            raise ExtractionError(f"no `impl Tool ... fn name()` for host-registered {struct}")
        tools.append(wire)
    return list(dict.fromkeys(tools))


def _brace_block(text: str, open_brace_idx: int) -> str:
    depth = 0
    in_str = False
    escape = False
    for i in range(open_brace_idx, len(text)):
        ch = text[i]
        if in_str:
            if escape:
                escape = False
            elif ch == "\\":
                escape = True
            elif ch == '"':
                in_str = False
            continue
        if ch == '"':
            in_str = True
        elif ch == "{":
            depth += 1
        elif ch == "}":
            depth -= 1
            if depth == 0:
                return text[open_brace_idx + 1 : i]
    raise ExtractionError("unterminated `{` block")


def ground_truth_method_schemas() -> dict[str, tuple[list[str], list[str]]]:
    """Map method -> (all_fields, required_fields) from app_host.rs + protocol.rs."""
    engine_text = DISPATCH_RS.read_text(encoding="utf-8")
    match = MATCH_RE.search(engine_text)
    stop = OTHER_ARM_RE.search(engine_text, match.end()) if match else None
    if match is None or stop is None:
        raise ExtractionError("dispatch match bounds missing")
    dispatch_slice = engine_text[match.start() : stop.end()]

    proto_text = PROTOCOL_RS.read_text(encoding="utf-8")
    structs: dict[str, tuple[list[str], list[str]]] = {}
    for sm in STRUCT_RE.finditer(proto_text):
        sname, body = sm.group(1), sm.group(2) or ""
        all_fields: list[str] = []
        req_fields: list[str] = []
        lines = body.splitlines()
        has_default = False
        for line in lines:
            stripped = line.strip()
            if stripped.startswith("#[serde(") and "default" in stripped:
                has_default = True
                continue
            if stripped.startswith("#[") or stripped.startswith("//") or not stripped:
                continue
            fm = FIELD_RE.match(line)
            if fm:
                fname, ftype = fm.group(1), fm.group(2).strip()
                all_fields.append(fname)
                if not has_default and not ftype.startswith("Option<"):
                    req_fields.append(fname)
            has_default = False
        structs[sname] = (all_fields, req_fields)

    out: dict[str, tuple[list[str], list[str]]] = {}
    for am in ARM_BODY_RE.finditer(dispatch_slice):
        method, body = am.group(1), am.group(2)
        pm = PARSE_PARAMS_RE.search(body)
        if pm is None:
            out[method] = ([], [])
        else:
            sname = pm.group(1) or pm.group(2)
            if sname not in structs:
                raise ExtractionError(f"missing Deserialize struct {sname} for {method}")
            out[method] = structs[sname]
    return out


def ground_truth_tool_schemas() -> dict[str, tuple[list[str], list[str]]]:
    """Map tool wire name -> (top-level property keys, required keys) from fn schema()."""
    out: dict[str, tuple[list[str], list[str]]] = {}
    for path in sorted(TOOLS_DIR.glob("*.rs")):
        if path == TOOLS_MOD_RS:
            continue
        text = path.read_text(encoding="utf-8")
        for impl in IMPL_TOOL_RE.finditer(text):
            name_m = FN_NAME_RE.search(text, impl.end())
            schema_m = SCHEMA_FN_RE.search(text, impl.end())
            if name_m is None or schema_m is None:
                continue
            wire = name_m.group(1)
            schema_body = _brace_block(text, schema_m.end() - 1)
            pm = PROP_SECTION_RE.search(schema_body)
            if pm is None:
                raise ExtractionError(f"no `properties` in schema() for tool {wire}")
            props_body = _brace_block(schema_body, pm.end() - 1)
            # Only top-level property keys (indentation 4 tabs in rustfmt).
            props = []
            for line in props_body.splitlines():
                km = PROP_KEY_RE.match(line)
                if km and line.startswith("\t\t\t\t\"") and not line.startswith("\t\t\t\t\t"):
                    props.append(km.group(1))
            req_m = REQ_TOP_RE.search(schema_body)
            req = re.findall(r'"([^"]+)"', req_m.group(1)) if req_m else []
            for r in req:
                if r not in props:
                    raise ExtractionError(
                        f"required key {r!r} missing from properties of tool {wire}"
                    )
            out[wire] = (props, req)
    return out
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
        method_schemas = ground_truth_method_schemas()
        tool_schemas = ground_truth_tool_schemas()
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
    schema_errors: list[str] = []
    for m in methods:
        if m not in method_schemas:
            schema_errors.append(f"method {m}: missing schema extraction")
        elif not method_schemas[m][0] and m not in {"session.list", "models.list", "mcp.list"}:
            schema_errors.append(f"method {m}: extracted 0 params fields")
    for t in tools:
        if t not in tool_schemas:
            schema_errors.append(f"tool {t}: missing schema() extraction")
        else:
            props, req = tool_schemas[t]
            if not props and t not in {"think"}:
                schema_errors.append(f"tool {t}: extracted 0 top-level properties")
    drift = (
        undocumented_methods
        + undocumented_tools
        + absent_methods
        + absent_tools
        + schema_errors
    )

    print(f"protocol methods (app_host.rs dispatch): {len(methods)}")
    print(f"builtin tools (default_registry order): {len(tools)}")
    print(f"method schemas verified: {len(method_schemas)}/{len(methods)}")
    print(f"tool schemas verified: {len(tool_schemas)}/{len(tools)}")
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
    section("schema invariant errors (methods/tools params & required fields)",
            schema_errors)

    if drift:
        print(f"result: DRIFT ({len(drift)} item(s))")
        return 1 if args.check else 0
    print("result: OK (no drift)")
    return 0

if __name__ == "__main__":
    sys.exit(main())
