#!/usr/bin/env python3
"""Generate Kotlin DTOs for the agent-engine wire protocol.

Parses the ``*Params`` and ``*Result`` structs in
``crates/aragent-engine/src/protocol.rs`` (declaration order = output
order), plus nested structs and the tagged/unit enums they reference
from ``crates/aragent-engine/src/domain.rs`` (snapshots, timeline
items, live ``AgentEvent``s), and emits
``android/agent-app/src/main/kotlin/dev/aragent/agent/ProtocolDtos.kt``
as ``@Serializable`` data classes and sealed classes.

Methods with no params struct are intentionally absent (they are not
invented here): ``session.list`` and ``models.list`` ignore their params
in ``engine.rs`` dispatch, so there is nothing typed to generate for them.

Mapping: snake_case wire names become camelCase Kotlin properties
carrying ``@SerialName("<snake_case>")``; serde ``rename`` /
``rename_all`` are honoured. Domain type aliases (``TurnId`` etc.)
map to ``String``. Unknown/custom types that are not plain structs or
enumerated enums in ``domain.rs`` fall back to ``JsonElement``.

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

# Domain string aliases (`pub type TurnId = String` in domain.rs).
ALIASES = {
    "SessionId": "String",
    "EventId": "String",
    "TurnId": "String",
}

# Domain enums emitted as Kotlin enums/sealed classes when referenced
# (plus TimelineItem/AgentEvent, always emitted as event DTO roots).
ENUM_NAMES = {
    "ErrorCode",
    "TurnStatus",
    "MessageRole",
    "TimelineItem",
    "AgentEvent",
    "ApprovalTier",
    "RewindMode",
}
ENUM_ROOTS = ("TimelineItem", "AgentEvent")

# Hand-maintained Kotlin serializers for fields whose wire decoding must
# differ from the generated default. The timeline is decoded row by
# row so an unknown/future durable `kind` skips that row instead of
# failing the whole `session.open`/`session.fork` snapshot; the
# `SessionStatusResult` booleans decode strictly (unquoted JSON
# `true`/`false` only) so a quoted string boolean cannot confirm a
# stale-running signal.
FIELD_SERIALIZERS = {
    ("SessionSnapshot", "timeline"): "TimelineItemListSerializer",
    ("SessionStatusResult", "running"): "StrictWireBooleanSerializer",
    ("SessionStatusResult", "active"): "StrictWireBooleanSerializer",
    ("SessionStatusResult", "matched"): "StrictWireBooleanSerializer",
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


@dataclass
class Variant:
    name: str
    wire: str
    fields: list[Field] = field(default_factory=list)
    is_default: bool = False


@dataclass
class EnumDef:
    name: str
    rename_all: str | None = None
    tag: str | None = None
    variants: list[Variant] = field(default_factory=list)


def _split_top_level_commas(body: str) -> list[str]:
    parts: list[str] = []
    depth = 0
    cur = ""
    for ch in body:
        if ch in "<([":
            depth += 1
        elif ch in ">)]":
            depth -= 1
        if ch == "," and depth == 0:
            parts.append(cur.strip())
            cur = ""
        else:
            cur += ch
    if cur.strip():
        parts.append(cur.strip())
    return parts


def _parse_inline_fields(body: str) -> list[Field]:
    fields: list[Field] = []
    for piece in _split_top_level_commas(body):
        fm = re.match(r"(?:pub\s+)?(\w+)\s*:\s*(.+)$", piece)
        if fm:
            fields.append(Field(rust_name=fm.group(1), rust_type=fm.group(2).strip()))
    return fields


def parse_enums(text: str, names: set[str]) -> dict[str, EnumDef]:
    """Parse the whitelisted domain enums (unit and internally tagged)."""
    enums: dict[str, EnumDef] = {}
    lines = text.splitlines()
    pending_attrs: list[str] = []
    i = 0
    while i < len(lines):
        stripped = lines[i].strip()
        em = re.match(r"pub enum (\w+)\s*\{\s*$", stripped)
        if em and em.group(1) in names:
            attrs = " ".join(pending_attrs)
            rename_all_m = re.search(r'rename_all\s*=\s*"([^"]+)"', attrs)
            tag_m = re.search(r'tag\s*=\s*"([^"]+)"', attrs)
            ed = EnumDef(
                name=em.group(1),
                rename_all=rename_all_m.group(1) if rename_all_m else None,
                tag=tag_m.group(1) if tag_m else None,
            )
            pending_attrs = []
            variant_attrs: list[str] = []
            variant_default = False
            current: Variant | None = None
            field_attrs: list[str] = []
            i += 1
            while i < len(lines):
                s = lines[i].strip()
                if current is not None:
                    if s in ("},", "}"):
                        current = None
                        variant_attrs = []
                        variant_default = False
                    elif s.startswith("#[serde"):
                        field_attrs.append(s)
                    else:
                        fm = re.match(r"(?:pub\s+)?(\w+)\s*:\s*(.+?),?$", s)
                        if fm:
                            current.fields.append(
                                Field(
                                    rust_name=fm.group(1),
                                    rust_type=fm.group(2).rstrip(","),
                                    serde_attrs=" ".join(field_attrs),
                                )
                            )
                            field_attrs = []
                    i += 1
                    continue
                if s == "}":
                    break
                if s == "#[default]":
                    variant_default = True
                elif s.startswith("#[serde"):
                    variant_attrs.append(s)
                elif s.startswith("///") or s.startswith("//"):
                    pass
                else:
                    vm = re.match(r"(\w+)\s*\{", s)
                    um = re.match(r"(\w+),$", s)
                    if vm:
                        rename_m = re.search(r'rename\s*=\s*"([^"]+)"', " ".join(variant_attrs))
                        wire = rename_m.group(1) if rename_m else vm.group(1)
                        variant = Variant(name=vm.group(1), wire=wire, is_default=variant_default)
                        if s.rstrip().endswith("},") or s.rstrip().endswith("}"):
                            inner = s[s.index("{") + 1 : s.rindex("}")]
                            variant.fields = _parse_inline_fields(inner)
                        else:
                            current = variant
                        ed.variants.append(variant)
                        variant_attrs = []
                        variant_default = False
                    elif um:
                        rename_m = re.search(r'rename\s*=\s*"([^"]+)"', " ".join(variant_attrs))
                        wire = (
                            rename_m.group(1)
                            if rename_m
                            else rename_all_transform(ed.rename_all, um.group(1))
                        )
                        ed.variants.append(
                            Variant(name=um.group(1), wire=wire, is_default=variant_default)
                        )
                        variant_attrs = []
                        variant_default = False
                i += 1
            enums[ed.name] = ed
            pending_attrs = []
        elif stripped.startswith("#["):
            pending_attrs.append(stripped)
        elif stripped.startswith("///") or stripped.startswith("//"):
            pass
        elif stripped:
            pending_attrs = []
        i += 1
    return enums


def parse_structs(text: str) -> dict[str, Struct]:
    """Parse every top-level `pub struct Name { ... }` (insertion-ordered)."""
    structs: dict[str, Struct] = {}
    lines = text.splitlines()
    pending_attrs: list[str] = []
    i = 0
    while i < len(lines):
        line = lines[i]
        stripped = line.strip()
        em = re.match(r"pub struct (\w+)(?:<[^>]*>)?\s*\{\s*\}\s*$", stripped)
        if em:
            structs[em.group(1)] = Struct(
                name=em.group(1), fields=[], struct_attrs=" ".join(pending_attrs)
            )
            pending_attrs = []
            i += 1
            continue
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
    if case is None:
        return snake_name
    if case == "snake_case":
        # Enum variants arrive PascalCase (`Completed` -> `completed`);
        # struct fields arrive snake already (identity).
        return re.sub(r"(?<!^)(?=[A-Z])", "_", snake_name).lower()
    if case == "camelCase":
        return parts[0] + "".join(p[:1].upper() + p[1:] for p in parts[1:])
    if case == "PascalCase":
        return "".join(p[:1].upper() + p[1:] for p in parts)
    if case == "kebab-case":
        return "-".join(parts)
    if case == "SCREAMING_SNAKE_CASE":
        return re.sub(r"(?<!^)(?=[A-Z])", "_", snake_name).upper()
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
    enums: list[str] = field(default_factory=list)
    fallback: bool = False


def map_type(
    rust_type: str,
    known_structs: dict[str, Struct],
    seen: set[str],
    enum_names: frozenset[str] = frozenset(),
) -> Mapped:
    head, args = split_generic(rust_type)
    if head == "Option" and len(args) == 1:
        inner = map_type(args[0], known_structs, seen, enum_names)
        # `Option<Option<T>>` (session.status `turn_id`) collapses: the
        # wire distinguishes absent from null, Kotlin decoding does not.
        kt = inner.kotlin_type if inner.kotlin_type.endswith("?") else f"{inner.kotlin_type}?"
        return Mapped(kt, inner.nested, inner.enums, inner.fallback)
    if head in ("Vec", "HashSet") and len(args) == 1:
        inner = map_type(args[0], known_structs, seen, enum_names)
        return Mapped(f"List<{inner.kotlin_type}>", inner.nested, inner.enums, inner.fallback)
    if head in ("HashMap", "BTreeMap") and len(args) == 2:
        k = map_type(args[0], known_structs, seen, enum_names)
        v = map_type(args[1], known_structs, seen, enum_names)
        return Mapped(
            f"Map<{k.kotlin_type}, {v.kotlin_type}>",
            k.nested + v.nested,
            k.enums + v.enums,
            k.fallback or v.fallback,
        )
    if head in ("Box", "Arc", "Rc") and len(args) == 1:
        return map_type(args[0], known_structs, seen, enum_names)
    if head in ALIASES and not args:
        return Mapped(ALIASES[head])
    if head in enum_names and not args:
        return Mapped(head, enums=[head])
    if head in PRIMITIVES and not args:
        kt = PRIMITIVES[head]
        return Mapped(kt, fallback=(head == "Value"))
    if head in known_structs and not args:
        nested: list[str] = []
        enums: list[str] = []
        if head not in seen:
            seen.add(head)
            for f in known_structs[head].fields:
                sub = map_type(f.rust_type, known_structs, seen, enum_names)
                nested += sub.nested
                enums += sub.enums
        return Mapped(head, [head] + nested, enums)
    return Mapped("JsonElement", fallback=True)


def default_for(
    mapped: Mapped,
    has_serde_default: bool,
    enum_defs: dict[str, EnumDef],
) -> str | None:
    if mapped.kotlin_type.endswith("?"):
        return "null"
    if not has_serde_default:
        return None
    if mapped.kotlin_type.startswith("List<"):
        return "emptyList()"
    if mapped.kotlin_type.startswith("Map<"):
        return "emptyMap()"
    # A serde-defaulted unit enum takes its Rust `#[default]` variant.
    # No marked variant -> no Kotlin default, so drift stays visible in
    # --check instead of silently diverging from Rust.
    ed = enum_defs.get(mapped.kotlin_type)
    if ed is not None and not ed.tag and ed.variants:
        chosen = next((v for v in ed.variants if v.is_default), None)
        if chosen is None:
            return None
        return f"{mapped.kotlin_type}.{chosen.name}"
    return DEFAULTS.get(mapped.kotlin_type)


def render_fields(
    fields: list[Field],
    known_structs: dict[str, Struct],
    enum_names: frozenset[str],
    enum_defs: dict[str, EnumDef],
    owner: str,
    indent: str = "    ",
) -> tuple[list[str], bool]:
    uses_fallback = False
    rendered: list[str] = []
    seen: set[str] = {owner}
    for f in fields:
        mapped = map_type(f.rust_type, known_structs, seen, enum_names)
        uses_fallback = uses_fallback or mapped.fallback
        rename_m = re.search(r'rename\s*=\s*"([^"]+)"', f.serde_attrs)
        wire = rename_m.group(1) if rename_m else f.rust_name
        prop = camel_case(wire)
        has_default = "default" in f.serde_attrs
        default = default_for(mapped, has_default, enum_defs)
        for doc in f.docs:
            rendered.append(f"{indent}// {doc}")
        annotations: list[str] = []
        field_serializer = FIELD_SERIALIZERS.get((owner, f.rust_name))
        if field_serializer:
            annotations.append(f"@Serializable(with = {field_serializer}::class)")
        if prop != wire:
            annotations.append(f'@SerialName("{wire}")')
        ann = " ".join(annotations)
        if ann:
            ann += " "
        suffix = f" = {default}" if default is not None else ""
        rendered.append(
            f"{indent}{ann}val {kotlin_ident(prop)}: {mapped.kotlin_type}{suffix},"
        )
    if rendered:
        rendered[-1] = rendered[-1].rstrip(",")
    return rendered, uses_fallback


def render_struct(
    st: Struct,
    known_structs: dict[str, Struct],
    enum_names: frozenset[str],
    enum_defs: dict[str, EnumDef],
) -> tuple[str, bool]:
    rename_all_m = re.search(r'rename_all\s*=\s*"([^"]+)"', st.struct_attrs)
    rename_all = rename_all_m.group(1) if rename_all_m else None
    # Field wire names honour a struct-level rename_all; normalize the
    # parsed names to the transformed spelling before rendering.
    fields = [
        Field(
            rust_name=f.rust_name,
            rust_type=f.rust_type,
            serde_attrs=(
                f.serde_attrs
                if re.search(r'rename\s*=\s*"', f.serde_attrs)
                else f'{f.serde_attrs} rename = "{rename_all_transform(rename_all, f.rust_name)}"'
                if rename_all
                else f.serde_attrs
            ),
            docs=f.docs,
        )
        for f in st.fields
    ]
    if not fields:
        return "\n".join(["@Serializable", f"object {st.name}"]), False
    lines = ["@Serializable", f"data class {st.name}("]
    rendered, uses_fallback = render_fields(
        fields, known_structs, enum_names, enum_defs, st.name
    )
    lines += rendered
    lines.append(")")
    return "\n".join(lines), uses_fallback


def render_unit_enum(ed: EnumDef) -> str:
    lines = ["@Serializable", f"enum class {ed.name} {{"]
    entries: list[str] = []
    for v in ed.variants:
        if v.wire != v.name:
            entries.append(f'    @SerialName("{v.wire}")')
        entries.append(f"    {v.name},")
    if entries:
        entries[-1] = entries[-1].rstrip(",")
    lines += entries
    lines.append("}")
    return "\n".join(lines)


def render_tagged_enum(
    ed: EnumDef,
    known_structs: dict[str, Struct],
    enum_names: frozenset[str],
    enum_defs: dict[str, EnumDef],
) -> tuple[str, bool]:
    uses_fallback = False
    variant_blocks: list[str] = []
    for v in ed.variants:
        if not v.fields:
            variant_blocks.append(
                "\n".join(
                    [
                        "    @Serializable",
                        f'    @SerialName("{v.wire}")',
                        f"    object {v.name} : {ed.name}()",
                    ]
                )
            )
            continue
        lines = [
            "    @Serializable",
            f'    @SerialName("{v.wire}")',
            f"    data class {v.name}(",
        ]
        rendered, fb = render_fields(
            v.fields,
            known_structs,
            enum_names,
            enum_defs,
            f"{ed.name}.{v.name}",
            indent="        ",
        )
        uses_fallback = uses_fallback or fb
        lines += rendered
        lines.append(f"    ) : {ed.name}()")
        variant_blocks.append("\n".join(lines))
    lines = [
        "@Serializable",
        f'@JsonClassDiscriminator("{ed.tag}")',
        f"sealed class {ed.name} {{",
        "\n\n".join(variant_blocks),
        "}",
    ]
    return "\n".join(lines), uses_fallback


def generate() -> str:
    protocol = parse_structs(PROTOCOL_RS.read_text(encoding="utf-8"))
    domain_text = DOMAIN_RS.read_text(encoding="utf-8")
    domain = parse_structs(domain_text)
    params = [s for n, s in protocol.items() if n.endswith("Params")]
    results = [s for n, s in protocol.items() if n.endswith("Result")]
    if not params:
        raise SystemExit(f"error: no *Params structs found in {PROTOCOL_RS}")
    enum_defs = parse_enums(domain_text, ENUM_NAMES)
    enum_names: frozenset[str] = frozenset(enum_defs)

    # Nested protocol view structs (`mcp.*` roster views) are emitted
    # as roots too: they are referenced by `*Result` structs but live in
    # protocol.rs, which the domain-only nested discovery below would
    # otherwise degrade to JsonElement (the `SessionLimits` precedent
    # stays JsonElement until a client needs it as a typed DTO).
    view_roots = [
        s
        for n, s in protocol.items()
        if n.endswith("View") and n not in {p.name for p in params + results}
    ]
    # Discover nested domain structs and enums transitively, in
    # first-use order. Roots: params/results fields plus the
    # TimelineItem/AgentEvent event DTOs (always emitted).
    known: dict[str, Struct] = {s.name: s for s in params + results}
    known.update(domain)
    known.update({s.name: s for s in view_roots})
    nested_order: list[str] = []
    enum_order: list[str] = []
    seen_structs: set[str] = set()
    seen_enums: set[str] = set()
    worklist: list[list[Field]] = [st.fields for st in params + results + view_roots]
    for root in ENUM_ROOTS:
        if root in enum_defs and root not in seen_enums:
            seen_enums.add(root)
            enum_order.append(root)
            worklist.extend(v.fields for v in enum_defs[root].variants)
    idx = 0
    while idx < len(worklist):
        for f in worklist[idx]:
            m = map_type(f.rust_type, known, set(), enum_names)
            for n in m.nested:
                if n in domain and n not in seen_structs:
                    seen_structs.add(n)
                    nested_order.append(n)
                    worklist.append(domain[n].fields)
            for e in m.enums:
                if e not in seen_enums and e in enum_defs:
                    seen_enums.add(e)
                    enum_order.append(e)
                    if enum_defs[e].tag:
                        worklist.extend(v.fields for v in enum_defs[e].variants)
        idx += 1

    blocks: list[str] = []
    fallback_used = False
    tagged_used = False
    for name in nested_order:
        block, fb = render_struct(domain[name], known, enum_names, enum_defs)
        fallback_used = fallback_used or fb
        blocks.append(block)
    for name in enum_order:
        ed = enum_defs[name]
        if ed.tag:
            tagged_used = True
            block, fb = render_tagged_enum(ed, known, enum_names, enum_defs)
            fallback_used = fallback_used or fb
        else:
            block = render_unit_enum(ed)
        blocks.append(block)
    for st in params + results + view_roots:
        block, fb = render_struct(st, known, enum_names, enum_defs)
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
    if tagged_used:
        imports.append("import kotlinx.serialization.json.JsonClassDiscriminator")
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
