#!/usr/bin/env python3
"""Generate Kotlin DTOs for the agent-engine wire protocol.

Parses the ``*Params`` structs in ``crates/aragent-engine/src/protocol.rs``
(declaration order = output order) plus any plain nested structs they
reference by name from ``crates/aragent-engine/src/domain.rs``
(currently ``Attachment`` and ``AskAnswer``), and emits
``android/agent-app/src/main/kotlin/dev/aragent/agent/ProtocolDtos.kt``
as ``@Serializable`` data classes.

Methods with no params struct are intentionally absent (they are not
invented here): ``session.list`` and ``models.list`` ignore their params
in ``engine.rs`` dispatch, so there is nothing typed to generate for them.

Mapping: snake_case wire names become camelCase Kotlin properties
carrying ``@SerialName("<snake_case>")``; serde ``rename`` /
``rename_all`` are honoured. Unknown/custom types that are not plain
structs in ``domain.rs`` fall back to ``JsonElement``.

Usage:
    python3 scripts/gen-protocol-dto.py           # (re)write the DTO file
    python3 scripts/gen-protocol-dto.py --check   # exit 1 on drift (CI)

Stdlib only. Deterministic: same input -> byte-identical output.
"""

from __future__ import annotations

import argparse
import difflib
import re
import sys
from dataclasses import dataclass, field
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
PROTOCOL_RS = ROOT / "crates" / "aragent-engine" / "src" / "protocol.rs"
DOMAIN_RS = ROOT / "crates" / "aragent-engine" / "src" / "domain.rs"
OUTPUT = (
    ROOT
    / "android"
    / "agent-app"
    / "src"
    / "main"
    / "kotlin"
    / "dev"
    / "aragent"
    / "agent"
    / "ProtocolDtos.kt"
)

PRIMITIVES = {
    "String": "String",
    "str": "String",
    "bool": "Boolean",
    "u8": "Int",
    "u16": "Int",
    "u32": "Int",
    "i8": "Int",
    "i16": "Int",
    "i32": "Int",
    "u64": "Long",
    "usize": "Long",
    "i64": "Long",
    "i128": "Long",
    "u128": "Long",
    "f32": "Double",
    "f64": "Double",
    "Value": "JsonElement",
}

DEFAULTS = {
    "String": '""',
    "Boolean": "false",
    "Int": "0",
    "Long": "0L",
    "Double": "0.0",
    "JsonElement": "JsonNull",
}

KOTLIN_KEYWORDS = {
    "as", "break", "class", "continue", "do", "else", "false", "for",
    "fun", "if", "in", "interface", "is", "null", "object", "package",
    "return", "super", "this", "throw", "true", "try", "typealias",
    "typeof", "val", "var", "when", "while", "data", "sealed", "crossinline",
    "noinline", "tailrec", "operator", "infix", "external", "suspend",
    "actual", "expect", "annotation", "companion", "enum", "inline",
    "inner", "lateinit", "open", "private", "protected", "public", "internal",
    "final", "abstract", "override", "value", "by", "catch", "finally",
    "get", "set", "constructor", "init", "where", "field", "property",
    "receiver", "param", "setparam", "file", "delegate",
}


@dataclass
class Field:
    rust_name: str
    rust_type: str
    serde_attrs: str = ""
    docs: list[str] = field(default_factory=list)


@dataclass
class Struct:
    name: str
    fields: list[Field]
    struct_attrs: str = ""


def parse_structs(text: str) -> dict[str, Struct]:
    """Parse every top-level `pub struct Name { ... }` (insertion-ordered)."""
    structs: dict[str, Struct] = {}
    lines = text.splitlines()
    pending_attrs: list[str] = []
    i = 0
    while i < len(lines):
        line = lines[i]
        stripped = line.strip()
        m = re.match(r"pub struct (\w+)(?:<[^>]*>)?\s*\{\s*$", stripped)
        if m:
            name = m.group(1)
            struct_attrs = " ".join(pending_attrs)
            fields: list[Field] = []
            pending_field_attrs: list[str] = []
            pending_docs: list[str] = []
            i += 1
            while i < len(lines) and lines[i].strip() != "}":
                s = lines[i].strip()
                if s.startswith("#[serde"):
                    pending_field_attrs.append(s)
                elif s.startswith("///"):
                    pending_docs.append(s[3:].strip())
                else:
                    fm = re.match(r"pub(?:\(crate\))?\s+(\w+)\s*:\s*(.+?),?$", s)
                    if fm:
                        fields.append(
                            Field(
                                rust_name=fm.group(1),
                                rust_type=fm.group(2).rstrip(","),
                                serde_attrs=" ".join(pending_field_attrs),
                                docs=pending_docs,
                            )
                        )
                        pending_field_attrs = []
                        pending_docs = []
                i += 1
            structs[name] = Struct(name=name, fields=fields, struct_attrs=struct_attrs)
            pending_attrs = []
        elif stripped.startswith("#["):
            pending_attrs.append(stripped)
        elif stripped.startswith("///") or stripped.startswith("//"):
            pass  # doc comment above a struct; not emitted
        elif stripped:
            pending_attrs = []
        i += 1
    return structs


def rename_all_transform(case: str | None, snake_name: str) -> str:
    parts = snake_name.split("_")
    if case is None or case == "snake_case":
        return snake_name
    if case == "camelCase":
        return parts[0] + "".join(p.capitalize() for p in parts[1:])
    if case == "PascalCase":
        return "".join(p.capitalize() for p in parts)
    if case == "kebab-case":
        return "-".join(parts)
    if case == "SCREAMING_SNAKE_CASE":
        return snake_name.upper()
    return snake_name


def camel_case(wire_name: str) -> str:
    parts = wire_name.split("_")
    return parts[0] + "".join(p.capitalize() for p in parts[1:])


def kotlin_ident(name: str) -> str:
    return f"`{name}`" if name in KOTLIN_KEYWORDS else name


def split_generic(rust_type: str) -> tuple[str, list[str]]:
    """`Vec<Option<String>>` -> ('Vec', ['Option<String>'])."""
    m = re.match(r"^([\w:]+)(?:<(.+)>)?$", rust_type.strip())
    if not m:
        return rust_type.strip(), []
    head = m.group(1).split("::")[-1]
    inner = m.group(2)
    if inner is None:
        return head, []
    args: list[str] = []
    depth = 0
    cur = ""
    for ch in inner:
        if ch == "<":
            depth += 1
        elif ch == ">":
            depth -= 1
        if ch == "," and depth == 0:
            args.append(cur.strip())
            cur = ""
        else:
            cur += ch
    if cur.strip():
        args.append(cur.strip())
    return head, args


@dataclass
class Mapped:
    kotlin_type: str
    nested: list[str] = field(default_factory=list)
    fallback: bool = False


def map_type(
    rust_type: str,
    known_structs: dict[str, Struct],
    seen: set[str],
) -> Mapped:
    head, args = split_generic(rust_type)
    if head == "Option" and len(args) == 1:
        inner = map_type(args[0], known_structs, seen)
        return Mapped(f"{inner.kotlin_type}?", inner.nested, inner.fallback)
    if head in ("Vec", "HashSet") and len(args) == 1:
        inner = map_type(args[0], known_structs, seen)
        return Mapped(f"List<{inner.kotlin_type}>", inner.nested, inner.fallback)
    if head in ("HashMap", "BTreeMap") and len(args) == 2:
        k = map_type(args[0], known_structs, seen)
        v = map_type(args[1], known_structs, seen)
        return Mapped(
            f"Map<{k.kotlin_type}, {v.kotlin_type}>",
            k.nested + v.nested,
            k.fallback or v.fallback,
        )
    if head in ("Box", "Arc", "Rc") and len(args) == 1:
        return map_type(args[0], known_structs, seen)
    if head in PRIMITIVES and not args:
        kt = PRIMITIVES[head]
        return Mapped(kt, fallback=(head == "Value"))
    if head in known_structs and not args:
        nested: list[str] = []
        if head not in seen:
            seen.add(head)
            for f in known_structs[head].fields:
                nested += map_type(f.rust_type, known_structs, seen).nested
        return Mapped(head, [head] + nested)
    return Mapped("JsonElement", fallback=True)


def default_for(mapped: Mapped, has_serde_default: bool) -> str | None:
    if mapped.kotlin_type.endswith("?"):
        return "null"
    if not has_serde_default:
        return None
    if mapped.kotlin_type.startswith("List<"):
        return "emptyList()"
    if mapped.kotlin_type.startswith("Map<"):
        return "emptyMap()"
    return DEFAULTS.get(mapped.kotlin_type)


def render_struct(
    st: Struct,
    known_structs: dict[str, Struct],
) -> tuple[str, bool]:
    rename_all_m = re.search(r'rename_all\s*=\s*"([^"]+)"', st.struct_attrs)
    rename_all = rename_all_m.group(1) if rename_all_m else None
    uses_fallback = False
    lines = ["@Serializable", f"data class {st.name}("]
    rendered_fields: list[str] = []
    seen: set[str] = {st.name}
    for f in st.fields:
        mapped = map_type(f.rust_type, known_structs, seen)
        uses_fallback = uses_fallback or mapped.fallback
        rename_m = re.search(r'rename\s*=\s*"([^"]+)"', f.serde_attrs)
        wire = rename_m.group(1) if rename_m else rename_all_transform(rename_all, f.rust_name)
        prop = camel_case(wire)
        has_default = "default" in f.serde_attrs
        default = default_for(mapped, has_default)
        for doc in f.docs:
            rendered_fields.append(f"    // {doc}")
        ann = f'@SerialName("{wire}") ' if prop != wire else ""
        suffix = f" = {default}" if default is not None else ""
        rendered_fields.append(
            f"    {ann}val {kotlin_ident(prop)}: {mapped.kotlin_type}{suffix},"
        )
    if rendered_fields:
        lines += rendered_fields[:-1] + [rendered_fields[-1].rstrip(",")]
    lines.append(")")
    return "\n".join(lines), uses_fallback


def generate() -> str:
    protocol = parse_structs(PROTOCOL_RS.read_text(encoding="utf-8"))
    domain = parse_structs(DOMAIN_RS.read_text(encoding="utf-8"))
    params = [s for n, s in protocol.items() if n.endswith("Params")]
    if not params:
        raise SystemExit(f"error: no *Params structs found in {PROTOCOL_RS}")

    # Discover nested domain structs transitively, in first-use order.
    known: dict[str, Struct] = {s.name: s for s in params}
    known.update(domain)
    nested_order: list[str] = []
    seen: set[str] = set()
    fallback_used = False
    for st in params:
        for f in st.fields:
            m = map_type(f.rust_type, known, set(seen) | {st.name})
            fallback_used = fallback_used or m.fallback
            for n in m.nested:
                if n not in seen and n in domain:
                    seen.add(n)
                    nested_order.append(n)

    blocks: list[str] = []
    for name in nested_order:
        block, fb = render_struct(domain[name], known)
        fallback_used = fallback_used or fb
        blocks.append(block)
    for st in params:
        block, fb = render_struct(st, known)
        fallback_used = fallback_used or fb
        blocks.append(block)

    imports = [
        "import kotlinx.serialization.SerialName",
        "import kotlinx.serialization.Serializable",
    ]
    if fallback_used:
        imports += [
            "import kotlinx.serialization.json.JsonElement",
            "import kotlinx.serialization.json.JsonNull",
        ]
    header = "\n".join(
        [
            "// GENERATED by scripts/gen-protocol-dto.py — do not edit by hand.",
            "// Source: crates/aragent-engine/src/protocol.rs "
            "(+ nested types in crates/aragent-engine/src/domain.rs).",
            "// Regenerate: python3 scripts/gen-protocol-dto.py",
            "// Check drift:  python3 scripts/gen-protocol-dto.py --check",
            "",
            "package dev.aragent.agent",
            "",
            *imports,
        ]
    )
    return header + "\n\n" + "\n\n".join(blocks) + "\n"


def main(argv: list[str] | None = None) -> int:
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument(
        "--check",
        action="store_true",
        help="compare generated output with the committed file; exit 1 on drift",
    )
    args = ap.parse_args(argv)
    generated = generate()
    if args.check:
        if not OUTPUT.exists():
            print(
                f"error: {OUTPUT.relative_to(ROOT)} is missing; "
                "run: python3 scripts/gen-protocol-dto.py",
                file=sys.stderr,
            )
            return 1
        committed = OUTPUT.read_text(encoding="utf-8")
        if committed == generated:
            print(f"OK: {OUTPUT.relative_to(ROOT)} is up to date")
            return 0
        diff = difflib.unified_diff(
            committed.splitlines(keepends=True),
            generated.splitlines(keepends=True),
            fromfile=f"a/{OUTPUT.relative_to(ROOT)}",
            tofile=f"b/{OUTPUT.relative_to(ROOT)} (regenerated)",
        )
        print("error: generated protocol DTOs are out of date:", file=sys.stderr)
        print("".join(diff), file=sys.stderr)
        print(
            "hint: run `python3 scripts/gen-protocol-dto.py` and commit the result",
            file=sys.stderr,
        )
        return 1
    OUTPUT.parent.mkdir(parents=True, exist_ok=True)
    OUTPUT.write_text(generated, encoding="utf-8")
    print(f"wrote {OUTPUT.relative_to(ROOT)}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
