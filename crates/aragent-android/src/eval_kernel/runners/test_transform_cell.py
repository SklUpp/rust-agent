"""Pure-Python cell tests for runner.py (Q4 magic removal).

Run: python3 test_transform_cell.py   (or under pytest)

Locks the post-removal contract:
- no magic translator/dispatch surface exists on the runner module;
- a `%magic` line is a plain Python SyntaxError (never translated);
- modulo expressions and magic-shaped text inside strings still
  compile exactly as written.
"""

import importlib.util
import os
import sys
from pathlib import Path

_HERE = Path(__file__).resolve().parent
_spec = importlib.util.spec_from_file_location("omp_runner", _HERE / "runner.py")
assert _spec is not None and _spec.loader is not None
runner = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(runner)
# Importing the runner repoints fd 1 at its capture pipe; restore the
# real stdout so test output stays visible.
os.dup2(runner._RAW_STDOUT.fileno(), sys.stdout.fileno())


def test_no_magic_translation_surface():
    for name in ("transform_cell", "__omp_magic", "__omp_magic_cell", "__omp_shell"):
        assert not hasattr(runner, name), f"runner must not expose {name}"


def test_magic_line_is_plain_syntax_error():
    try:
        runner._compile_source("%time x = 1")
    except SyntaxError:
        return
    raise AssertionError("%time line must surface as a plain Python SyntaxError")


def test_shell_escape_is_plain_syntax_error():
    try:
        runner._compile_source("!echo hi")
    except SyntaxError:
        return
    raise AssertionError("! line must surface as a plain Python SyntaxError")


def test_modulo_and_magic_shaped_strings_compile():
    body_code, expr_code, _ = runner._compile_source(
        "x = 10 % 3\ns = '%time not a magic'\nt = \"!not a shell escape\"\n"
    )
    assert body_code is not None


if __name__ == "__main__":
    test_no_magic_translation_surface()
    test_magic_line_is_plain_syntax_error()
    test_shell_escape_is_plain_syntax_error()
    test_modulo_and_magic_shaped_strings_compile()
    print("all pure-python cell tests passed")
