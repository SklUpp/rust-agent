from __future__ import annotations

# Aragent core prelude helpers (loaded once into the runner namespace).
# Bridge-dependent helpers live in prelude_bridge.py, loaded by the kernel
# only when PI_TOOL_BRIDGE_URL is present and non-blank in the child env.
# The compact unavailable-fallbacks below keep every helper name defined
# until then, so cold cells never hit NameError for bridge helpers.
# Helpers that need no bridge endpoint (display, local read/write/output,
# env, parallel/pipeline fan-out, log/phase status) are defined here once
# and are not redefined by the bridge file; their bridge branches resolve
# `_bridge_call`/`_concurrency_limit` through globals at call time, so a
# bridge-prelude load later in startup overrides them in place.
if "__omp_prelude_loaded__" not in globals():
    __omp_prelude_loaded__ = True
    __omp_prelude_core_loaded__ = True
    from pathlib import Path
    import os, json, math, re


    # __omp_display is injected by runner.py before the prelude executes; it
    # mirrors IPython's display() semantics with the same MIME bundle output.
    _omp_display = __omp_display  # type: ignore[name-defined]

    _PRESENTABLE_REPRS = (
        "_repr_mimebundle_",
        "_repr_html_",
        "_repr_json_",
        "_repr_markdown_",
        "_repr_png_",
        "_repr_jpeg_",
        "_repr_svg_",
        "_repr_latex_",
    )

    def display(value):
        """Render a value. Falls back to a JSON+text/plain bundle for plain dict/list/tuple."""
        if any(hasattr(value, attr) for attr in _PRESENTABLE_REPRS):
            _omp_display(value)
            return
        if isinstance(value, (dict, list, tuple)):
            try:
                bundle = {"application/json": value, "text/plain": repr(value)}
                _omp_display(bundle, raw=True)
                return
            except Exception:
                pass
        _omp_display(value)

    def _emit_status(op: str, **data):
        """Emit structured status event for TUI rendering."""
        _omp_display({"application/x-omp-status": {"op": op, **data}}, raw=True)

    def env(key: str | None = None, value: str | None = None):
        """Get/set environment variables."""
        if key is None:
            items = dict(sorted(os.environ.items()))
            _emit_status("env", count=len(items), keys=list(items.keys())[:20])
            return items
        if value is not None:
            os.environ[key] = value
            _emit_status("env", key=key, value=value, action="set")
            return value
        val = os.environ.get(key)
        _emit_status("env", key=key, value=val, action="get")
        return val

    _OMP_INTERNAL_URL_RE = re.compile(r"^([a-z][a-z0-9+.-]*)://(.*)$", re.IGNORECASE)

    def _should_delegate_read(path: str | Path) -> bool:
        return (
            isinstance(path, str)
            and _OMP_INTERNAL_URL_RE.match(path) is not None
            and not path.lower().startswith("local://")
        )

    def _read_line_selector(offset: int, limit: int | None) -> str | None:
        if offset < 0:
            return f"-{-offset}"
        if offset <= 1 and limit is None:
            return None
        start = max(1, offset)
        if limit is None:
            return f"{start}-"
        return f"{start}-{start + limit - 1}"

    def _ascii_digits(text: str) -> bool:
        return text != "" and text.isascii() and text.isdigit()

    def _split_read_selector(path: str) -> tuple[str, int, int | None] | None:
        """Split inline `path:<range>` (D3 baseline grammar, mirroring
        the engine read tool): `path:N`, `path:N-M`, `path:N-`, or
        `path:-N` (tail). Returns `(base, offset, limit)` or `None`
        when the suffix after the last `:` does not match the grammar
        exactly (colon-containing paths stay literal). Matching but
        invalid selectors (`:0`, `:5-3`) raise ValueError."""
        idx = path.rfind(":")
        if idx <= 0:
            return None
        base, suffix = path[:idx], path[idx + 1 :]
        if suffix.startswith("-"):
            tail = suffix[1:]
            if not _ascii_digits(tail):
                return None
            count = int(tail)
            if count == 0:
                raise ValueError("read selector is 1-based: 0 is invalid, use :1 for the first line")
            return base, -count, None
        if not suffix or suffix[0] not in "0123456789":
            return None
        if "-" not in suffix:
            if not _ascii_digits(suffix):
                return None
            start = int(suffix)
            if start == 0:
                raise ValueError("read selector is 1-based: 0 is invalid, use :1 for the first line")
            return base, start, 1
        start_s, end_s = suffix.split("-", 1)
        if not _ascii_digits(start_s):
            return None
        start = int(start_s)
        if start == 0:
            raise ValueError("read selector is 1-based: 0 is invalid, use :1 for the first line")
        if end_s == "":
            return base, start, None
        if not _ascii_digits(end_s):
            return None
        end = int(end_s)
        if end == 0:
            raise ValueError("read selector is 1-based: 0 is invalid, use :1 for the first line")
        if end < start:
            raise ValueError("read selector range end is before its start (1-based, e.g. :10-20)")
        return base, start, end - start + 1

    def _read_tool_text(path: str) -> str:
        result = _bridge_call("read", {"path": path})
        if isinstance(result, dict) and "text" in result:
            return result["text"]
        return result

    def _within_root(path: str, root: str) -> bool:
        return path == root or path.startswith(root if root.endswith(os.sep) else root + os.sep)

    def _check_contained_realpath(root_path: str, resolved: str, scheme: str, path: str) -> None:
        """Best-effort containment check for symlinked roots, parents and leaves.

        Matches the host's realpath containment contract: an internal symlink is
        followed, while a link that resolves outside the root is rejected —
        including a dangling leaf and a new file below a symlinked parent. A
        path check cannot survive a concurrent swap, so this is not race-proof
        containment; the host's descriptor-relative traversal remains
        authoritative for bridged work. Plain paths and arbitrary eval code are
        not sandboxed.
        """
        real_root = os.path.realpath(root_path)
        real_parent = os.path.realpath(os.path.dirname(resolved))
        if not _within_root(real_parent, real_root):
            raise ValueError(f"{scheme}:// path escapes its root: {path}")
        # `realpath` resolves dangling links lexically, so a missing target is
        # still checked against the root instead of silently skipping the guard.
        real_target = os.path.realpath(resolved)
        if not _within_root(real_target, real_root):
            raise ValueError(f"{scheme}:// path escapes its root: {path}")

    def _resolve_omp_path(path: str | Path) -> Path:
        """Map a helper path to a real filesystem Path.

        A `scheme://…` whose scheme has an injected on-disk root (e.g.
        `local://`, via PI_EVAL_LOCAL_ROOTS) is rewritten under that root so it
        lands where `read local://…` resolves — not a literal `local:/`
        directory under the cwd (which `Path("local://x")` collapses to). Plain
        paths pass through unchanged; any other `scheme://` is rejected."""
        if not isinstance(path, str):
            return Path(path)
        match = _OMP_INTERNAL_URL_RE.match(path)
        if not match:
            return Path(path)
        scheme = match.group(1).lower()
        try:
            roots = json.loads(os.environ.get("PI_EVAL_LOCAL_ROOTS") or "{}")
        except (ValueError, TypeError):
            roots = {}
        root = roots.get(scheme) if isinstance(roots, dict) else None
        if not root:
            raise ValueError(f"Protocol paths are not supported by this helper: {path}")
        # Host local:// components are literal (no percent decoding or
        # backslash normalization), so validate exactly what the host opens.
        relative = match.group(2)
        # Normalize and make absolute WITHOUT realpath'ing: the containment
        # check below resolves links against the canonical root.
        root_path = os.path.abspath(root)
        if relative == "":
            return Path(root_path)
        rel_path = Path(relative)
        if rel_path.is_absolute() or ".." in rel_path.parts:
            raise ValueError(f"Unsafe {scheme}:// path (absolute or traversal): {path}")
        resolved = os.path.abspath(os.path.join(root_path, relative))
        if resolved != root_path and not resolved.startswith(root_path + os.sep):
            raise ValueError(f"{scheme}:// path escapes its root: {path}")
        _check_contained_realpath(root_path, resolved, scheme, path)
        return Path(resolved)

    def read(path: str | Path, offset: int | None = None, limit: int | None = None) -> str:
        """Read file or read-tool URI contents. offset/limit are strict
        1-indexed lines: offset 1 is the first line, 0 is an error, a
        negative offset without limit reads the tail (last |offset|
        lines). An inline `path:10-20` selector is an accepted alias
        and cannot be combined with explicit offset/limit."""
        if offset is not None and (isinstance(offset, bool) or not isinstance(offset, int)):
            raise TypeError("read offset must be an integer")
        if limit is not None and (isinstance(limit, bool) or not isinstance(limit, int)):
            raise TypeError("read limit must be an integer")
        explicit_offset = offset is not None
        if isinstance(path, str):
            split = _split_read_selector(path)
            if split is not None:
                if offset is not None or limit is not None:
                    raise ValueError(
                        "inline line selector in path cannot be combined with offset/limit arguments"
                    )
                path, offset, limit = split
                explicit_offset = True
        if offset is None:
            offset = 1
        if offset == 0:
            raise ValueError(
                "read offset is 1-based: 0 is invalid, use offset 1 or selector :1 for the first line"
            )
        if offset < 0 and limit is not None:
            raise ValueError("negative read offset (tail) cannot be combined with limit")
        if limit is not None and limit < 1:
            raise ValueError("read limit must be at least 1")
        if _should_delegate_read(path):
            selector = _read_line_selector(offset, limit)
            tool_path = path if selector is None else f"{path}:{selector}"
            return _read_tool_text(tool_path)
        p = _resolve_omp_path(path)
        # Read bytes and decode explicitly: text mode would translate
        # '\r'/'\r\n' to '\n' (universal newlines), diverging from the
        # engine's byte-faithful '\n'-only line segmentation.
        data = p.read_bytes().decode("utf-8")
        # Segment on '\n' only, matching the engine's
        # split_inclusive('\n'): Python splitlines also breaks on
        # '\r', '\v', '\f' and unicode line boundaries.
        lines = re.findall(r"[^\n]*\n|[^\n]+", data)
        if (
            offset > 0
            and (explicit_offset or limit is not None)
            and offset - 1 >= len(lines)
        ):
            total = len(lines)
            if total == 0:
                data = f"Line {offset} is beyond end of file (0 lines total). The file is empty."
            else:
                data = (
                    f"Line {offset} is beyond end of file ({total} lines total). "
                    f"Use :1 to read from the start, or :{total} to read the last line."
                )
        elif offset < 0:
            if not lines:
                data = "Line 1 is beyond end of file (0 lines total). The file is empty."
            else:
                lines = lines[offset:]
                data = "".join(lines)
        elif offset > 1 or limit is not None:
            start = offset - 1
            end = start + limit if limit else len(lines)
            lines = lines[start:end]
            data = "".join(lines)
        preview = data[:500]
        _emit_status("read", path=str(p), chars=len(data), preview=preview)
        return data

    def write(path: str | Path, content: str) -> Path:
        """Write file contents (create parents)."""
        p = _resolve_omp_path(path)
        p.parent.mkdir(parents=True, exist_ok=True)
        p.write_text(content, encoding="utf-8")
        _emit_status("write", path=str(p), chars=len(content))
        return p

    def output(
        *ids: str,
        format: str = "raw",
        query: str | None = None,
        offset: int | None = None,
        limit: int | None = None,
    ) -> str | dict | list[dict]:
        """Read task/agent output by ID. Returns text or JSON depending on format.

        Args:
            *ids: Output IDs to read (e.g., 'scout_0', 'reviewer_1')
            format: 'raw' (default), 'json' (dict with metadata), 'stripped' (no ANSI)
            query: jq-like query for JSON outputs (e.g., '.endpoints[0].file')
            offset: Line number to start reading from (1-indexed)
            limit: Maximum number of lines to read

        Returns:
            Single ID: str (format='raw'/'stripped') or dict (format='json')
            Multiple IDs: list of dict with 'id' and 'content'/'data' keys

        Examples:
            output('scout_0')  # Read as raw text
            output('reviewer_0', format='json')  # Read with metadata
            output('scout_0', query='.files[0]')  # Extract JSON field
            output('scout_0', offset=10, limit=20)  # Lines 10-29
            output('scout_0', 'reviewer_1')  # Read multiple outputs
        """
        # Prefer PI_ARTIFACTS_DIR so subagents resolve through the parent's
        # shared artifacts dir; fall back to deriving from PI_SESSION_FILE
        # for legacy callers / top-level sessions where the two coincide.
        artifacts_dir = os.environ.get("PI_ARTIFACTS_DIR")
        if not artifacts_dir:
            session_file = os.environ.get("PI_SESSION_FILE")
            if not session_file:
                _emit_status("output", error="No session file available")
                raise RuntimeError("No session - output artifacts unavailable")
            artifacts_dir = session_file.rsplit(".", 1)[0]  # Strip .jsonl extension
        if not Path(artifacts_dir).exists():
            _emit_status(
                "output", error="Artifacts directory not found", path=artifacts_dir
            )
            raise RuntimeError(f"No artifacts directory found: {artifacts_dir}")

        if not ids:
            _emit_status("output", error="No IDs provided")
            raise ValueError("At least one output ID is required")

        if query and (offset is not None or limit is not None):
            _emit_status("output", error="query cannot be combined with offset/limit")
            raise ValueError("query cannot be combined with offset/limit")

        results: list[dict] = []
        not_found: list[str] = []

        for output_id in ids:
            output_path = Path(artifacts_dir) / f"{output_id}.md"
            if not output_path.exists():
                not_found.append(output_id)
                continue

            raw_content = output_path.read_text(encoding="utf-8")
            raw_lines = raw_content.splitlines()
            total_lines = len(raw_lines)

            selected_content = raw_content
            range_info: dict | None = None

            # Handle query
            if query:
                try:
                    json_value = json.loads(raw_content)
                except json.JSONDecodeError as e:
                    _emit_status("output", id=output_id, error=f"Not valid JSON: {e}")
                    raise ValueError(f"Output {output_id} is not valid JSON: {e}")

                # Apply jq-like query
                result_value = _apply_query(json_value, query)
                try:
                    selected_content = (
                        json.dumps(result_value, indent=2)
                        if result_value is not None
                        else "null"
                    )
                except (TypeError, ValueError):
                    selected_content = str(result_value)

            # Handle offset/limit
            elif offset is not None or limit is not None:
                start_line = max(1, offset or 1)
                if start_line > total_lines:
                    _emit_status(
                        "output",
                        id=output_id,
                        error=f"Offset {start_line} beyond end ({total_lines} lines)",
                    )
                    raise ValueError(
                        f"Offset {start_line} is beyond end of output ({total_lines} lines) for {output_id}"
                    )

                effective_limit = (
                    limit if limit is not None else total_lines - start_line + 1
                )
                end_line = min(total_lines, start_line + effective_limit - 1)
                selected_lines = raw_lines[start_line - 1 : end_line]
                selected_content = "\n".join(selected_lines)
                range_info = {
                    "start_line": start_line,
                    "end_line": end_line,
                    "total_lines": total_lines,
                }

            # Strip ANSI codes if requested
            if format == "stripped":
                import re

                selected_content = re.sub(r"\x1b\[[0-9;]*m", "", selected_content)

            # Build result
            if format == "json":
                result_data = {
                    "id": output_id,
                    "path": str(output_path),
                    "line_count": total_lines
                    if not query
                    else len(selected_content.splitlines()),
                    "char_count": len(raw_content)
                    if not query
                    else len(selected_content),
                    "content": selected_content,
                }
                if range_info:
                    result_data["range"] = range_info
                if query:
                    result_data["query"] = query
                results.append(result_data)
            else:
                results.append({"id": output_id, "content": selected_content})

        # Handle not found
        if not_found:
            available = sorted([f.stem for f in Path(artifacts_dir).glob("*.md")])
            error_msg = f"Output not found: {', '.join(not_found)}"
            if available:
                error_msg += f"\n\nAvailable outputs: {', '.join(available[:20])}"
                if len(available) > 20:
                    error_msg += f" (and {len(available) - 20} more)"
            _emit_status("output", not_found=not_found, available_count=len(available))
            raise FileNotFoundError(error_msg)

        # Return format
        if len(ids) == 1:
            if format == "json":
                _emit_status("output", id=ids[0], chars=results[0]["char_count"])
                return results[0]
            _emit_status("output", id=ids[0], chars=len(results[0]["content"]))
            return results[0]["content"]

        # Multiple IDs
        if format == "json":
            total_chars = sum(r["char_count"] for r in results)
            _emit_status("output", count=len(results), total_chars=total_chars)
            return results

        combined_output: list[dict] = []
        for r in results:
            combined_output.append({"id": r["id"], "content": r["content"]})
        total_chars = sum(len(r["content"]) for r in combined_output)
        _emit_status("output", count=len(combined_output), total_chars=total_chars)
        return combined_output

    def _apply_query(data: any, query: str) -> any:
        """Apply jq-like query to data. Supports .key, [index], and chaining."""
        if not query:
            return data

        query = query.strip()
        if query.startswith("."):
            query = query[1:]
        if not query:
            return data

        # Parse query into tokens
        tokens = []
        current_token = ""
        i = 0
        while i < len(query):
            ch = query[i]
            if ch == ".":
                if current_token:
                    tokens.append(("key", current_token))
                    current_token = ""
            elif ch == "[":
                if current_token:
                    tokens.append(("key", current_token))
                    current_token = ""
                # Find matching ]
                j = i + 1
                while j < len(query) and query[j] != "]":
                    j += 1
                bracket_content = query[i + 1 : j]
                if bracket_content.startswith('"') and bracket_content.endswith('"'):
                    tokens.append(("key", bracket_content[1:-1]))
                else:
                    tokens.append(("index", int(bracket_content)))
                i = j
            else:
                current_token += ch
            i += 1
        if current_token:
            tokens.append(("key", current_token))

        # Apply tokens
        current = data
        for token_type, value in tokens:
            if token_type == "index":
                if not isinstance(current, list) or value >= len(current):
                    return None
                current = current[value]
            elif token_type == "key":
                if not isinstance(current, dict) or value not in current:
                    return None
                current = current[value]

        return current

    # The host tool bridge is not copied into the Android kernel (see
    # eval_kernel/mod.rs): no loopback endpoint, token, or session exists
    # for cells to call. Keep the helper names raising the same
    # "unavailable" error the real bridge raised for a missing endpoint,
    # instead of parsing the HTTP client/proxy machinery on every boot.
    # `_concurrency_limit` already falls back to unbounded on any bridge
    # error, and `_Budget.__repr__` catches it, so those paths are
    # unchanged; `read()` scheme delegation via `_bridge_call` raises the
    # same RuntimeError as before.
    def _bridge_call(name: str, args: dict):
        raise RuntimeError("tool bridge is unavailable in this kernel")

    class _ToolProxy:
        """`tool.<name>(args)` placeholder: every call raises unavailable."""

        __slots__ = ()

        def __getattr__(self, name: str):
            if name.startswith("_"):
                raise AttributeError(name)

            def _call(*_args, **_kwargs):
                raise RuntimeError("tool bridge is unavailable in this kernel")

            return _call

        def __getitem__(self, name: str):
            return self.__getattr__(name)

        def __repr__(self) -> str:
            return "<tool proxy unavailable>"

    tool = _ToolProxy()

    def completion(*_args, **_kwargs):
        """Unavailable in this kernel (no host bridge); see `_bridge_call`."""
        raise RuntimeError("tool bridge is unavailable in this kernel")

    def agent(*_args, **_kwargs):
        """Unavailable in this kernel (no host bridge); see `_bridge_call`."""
        raise RuntimeError("tool bridge is unavailable in this kernel")

    def _concurrency_limit():
        """Fallback until `prelude_bridge.py` loads: unbounded (0).

        Observable-identical to the bridge version while `_bridge_call`
        only raises: its try/except falls back to 0. The bridge file
        rebinds this name when PI_TOOL_BRIDGE_URL is present.
        """
        return 0

    class _AwaitableList(list):
        """Completed list result accepted by both sync and ``await`` syntax."""

        def __await__(self):
            yield from ()
            return self


    def _pool_map(items, fn):
        """Run ``fn`` over ``items`` through a bounded thread pool.

        Preserves input order, barriers until every task settles, and raises the
        lowest-index exception if any task failed. Each task runs inside a copy
        of the submitting thread's context so the ``_CURRENT_RID`` ContextVar
        propagates and bridge calls (agent(), tool.*, etc.) keep working. The
        pool width tracks ``task.maxConcurrency`` (0 = run every item at once).
        """
        import concurrent.futures, contextvars

        items = list(items)
        if not items:
            return _AwaitableList()
        limit = _concurrency_limit()
        workers = min(limit, len(items)) if limit > 0 else len(items)
        results = _AwaitableList(None for _ in items)
        errors = {}
        with concurrent.futures.ThreadPoolExecutor(max_workers=workers) as pool:
            futures = {}
            for i, item in enumerate(items):
                ctx = contextvars.copy_context()
                futures[pool.submit(ctx.run, fn, item)] = i
            for fut in concurrent.futures.as_completed(futures):
                i = futures[fut]
                try:
                    results[i] = fut.result()
                except BaseException as exc:  # noqa: BLE001 - propagate to caller
                    errors[i] = exc
        if errors:
            raise errors[min(errors)]
        return results

    def parallel(thunks):
        """Run zero-arg callables through a bounded pool, preserving input order.

        Barriers until all finish; re-raises the lowest-index exception if any
        thunk raised. Pool width tracks the task tool's ``task.maxConcurrency``.
        """
        thunks = list(thunks)
        for t in thunks:
            if not callable(t):
                raise TypeError("parallel() expects an iterable of zero-arg callables")
        return _pool_map(thunks, lambda t: t())

    def pipeline(items, *stages):
        """Map items left-to-right through one-arg stage callables.

        Every item clears stage N before any item enters stage N+1 (barrier per
        stage). Stage 1 receives the original item; later stages receive the
        previous stage's result. Pool width tracks ``task.maxConcurrency``.
        """
        current = _AwaitableList(items)
        for stage in stages:
            if not callable(stage):
                raise TypeError("pipeline() stages must be callables")
            current = _pool_map(current, stage)
        return current

    def log(message):
        """Emit a status ``log`` event for TUI rendering."""
        _emit_status("log", message=str(message))
        return None

    def phase(title):
        """Record the current readable phase and emit a status ``phase`` event."""
        globals()["__omp_current_phase__"] = str(title)
        _emit_status("phase", title=str(title))
        return None

    class _Budget:
        """Fallback until `prelude_bridge.py` loads: every access raises.

        Observable-identical to the bridge version while `_bridge_call`
        only raises (its `__repr__` already catches that error). The
        bridge file rebinds `budget` when PI_TOOL_BRIDGE_URL is present.
        """

        def _unavailable(self):
            raise RuntimeError("tool bridge is unavailable in this kernel")

        @property
        def total(self):
            return self._unavailable()

        @property
        def hard(self):
            return self._unavailable()

        def spent(self):
            return self._unavailable()

        def remaining(self):
            return self._unavailable()

        def __repr__(self) -> str:
            return "<budget unavailable>"

    budget = _Budget()
