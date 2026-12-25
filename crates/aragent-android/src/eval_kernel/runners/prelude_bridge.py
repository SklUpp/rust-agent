from __future__ import annotations

# Bridge-dependent helpers only (`_bridge_call`, `tool`, `completion`,
# `agent`, `_concurrency_limit`, `budget`): loaded by the eval kernel only
# when PI_TOOL_BRIDGE_URL is present and non-blank in the child env (see
# languages.rs). Endpoint-free helpers stay in prelude_core.py (see its
# header) so cold cells keep them without this file.
# Loaded after prelude_core.py into the same runner namespace, so these
# definitions rebind the core unavailable-fallbacks (`_bridge_call`,
# `tool`, `completion`, `agent`, `_concurrency_limit`, `budget`); core
# helpers that resolve those names at call time (read delegation,
# parallel/pipeline width) pick the bridge versions up automatically.
#
# The host tool bridge is not copied into the Android kernel (see
# eval_kernel/mod.rs): no loopback endpoint, token, or session exists
# for cells to call, so `_bridge_call` keeps raising the same
# "unavailable" error a missing endpoint raised, instead of parsing
# the HTTP client/proxy machinery on every boot. `_concurrency_limit`
# already falls back to unbounded on any bridge error, and
# `_Budget.__repr__` catches it, so those paths are unchanged.
if "__omp_prelude_bridge_loaded__" not in globals():
    __omp_prelude_bridge_loaded__ = True
    import math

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
        """Worker-pool ceiling from the host ``task.maxConcurrency`` setting.

        An eval fan-out runs as wide as a ``task`` batch would. Returns ``0`` for
        unbounded (run every item at once); falls back to ``0`` if the host
        bridge is unreachable.
        """
        try:
            snap = _bridge_call("__concurrency__", {}) or {}
            n = int(snap.get("limit") or 0)
        except Exception:
            return 0
        return n if n > 0 else 0
    class _Budget:
        """Live view of the host Goal Mode token budget via the host bridge."""

        @property
        def total(self):
            snap = _bridge_call("__budget__", {})
            return (snap or {}).get("total")

        @property
        def hard(self):
            snap = _bridge_call("__budget__", {})
            return bool((snap or {}).get("hard"))

        def spent(self):
            snap = _bridge_call("__budget__", {})
            return int((snap or {}).get("spent") or 0)

        def remaining(self):
            snap = _bridge_call("__budget__", {}) or {}
            total = snap.get("total")
            if total is None:
                return math.inf
            return max(0, total - int(snap.get("spent") or 0))

        def __repr__(self):
            try:
                snap = _bridge_call("__budget__", {}) or {}
                return f"<budget total={snap.get('total')} spent={snap.get('spent')}>"
            except Exception:
                return "<budget unavailable>"

    budget = _Budget()
