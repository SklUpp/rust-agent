from __future__ import annotations

# Aragent core prelude helpers (loaded once into the runner namespace).
# Endpoint-free helpers only: there is no host tool bridge in this
# kernel, so no bridge stubs are defined — names that used to be
# bridge-backed simply do not exist, and scheme:// paths are rejected
# by `_resolve_omp_path` instead of being delegated.
if "__omp_prelude_loaded__" not in globals():
    __omp_prelude_loaded__ = True
    __omp_prelude_core_loaded__ = True
    from pathlib import Path
    import os, re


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

    MAX_POOL_WORKERS = 8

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

    def _resolve_omp_path(path: str | Path) -> Path:
        """Map a helper path to a real filesystem Path. Plain paths pass
        through unchanged; any `scheme://` path is rejected (there is no
        host bridge or injected scheme root in this kernel)."""
        if not isinstance(path, str):
            return Path(path)
        if _OMP_INTERNAL_URL_RE.match(path):
            raise ValueError(f"Protocol paths are not supported by this helper: {path}")
        return Path(path)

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



    class _AwaitableList(list):
        """Completed list result accepted by both sync and ``await`` syntax."""

        def __await__(self):
            yield from ()
            return self


    def _pool_map(items, fn):
        """Run ``fn`` over ``items`` through a thread pool sized to the
        input. Preserves input order, barriers until every task settles,
        and raises the lowest-index exception if any task failed. Each
        task runs inside a copy of the submitting thread's context so
        the ``_CURRENT_RID`` ContextVar propagates.
        """
        import concurrent.futures, contextvars

        items = list(items)
        if not items:
            return _AwaitableList()
        workers = min(max(1, len(items)), MAX_POOL_WORKERS)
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
        thunk raised.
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
        previous stage's result.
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
