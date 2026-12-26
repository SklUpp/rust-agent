"""Parity tests for runner.transform_cell token gating (Wave A6/D2).

Run: python3 test_transform_cell.py   (or under pytest)

Locks two properties:
- magic-shaped text inside multiline strings/comments and modulo
  continuations is never rewritten (byte-identical output);
- genuine magics still transform, and rejected shell/file magics
  still raise at dispatch with the explicit bash-tool hint.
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

transform_cell = runner.transform_cell


def test_multiline_string_interiors_untouched():
    for source in [
        's = """\n%pip install x\n"""',
        "s = '''\n!ls -la\n'''",
        's = """\nx = !ls\n"""',
        's = r"""\n%%bash\nid\n"""',
        's = """\n%%writefile out.txt\nhello\n"""',
        'print("%pip install x")',
    ]:
        assert transform_cell(source) == source, source


def test_comment_interiors_untouched():
    source = "# %pip install x\n# !ls\nprint(1)"
    assert transform_cell(source) == source


def test_modulo_continuations_untouched():
    for source in [
        "x = (a\n% pip)",
        "x = a \\\n% b",
        "x = a % pip",
        'x = (\n "x"\n % y\n)',
        'x = (\n f"x"\n % y\n)',
        'x = (\n t"x"\n % y\n)',
        "x = (\n ...\n % y\n)",
    ]:
        assert transform_cell(source) == source, source


def test_genuine_magics_still_transform():
    assert transform_cell("%time x + 1") == '__omp_magic("time", "x + 1")'
    assert transform_cell("%who") == '__omp_magic("who", "")'
    assert transform_cell("!ls -la") == '__omp_shell("ls -la")'
    assert transform_cell("x = %time y") == 'x = __omp_magic("time", "y")'
    assert transform_cell("x = !ls") == 'x = __omp_shell("ls")'
    assert transform_cell("%%bash\nid") == '__omp_magic_cell("bash", "", "id")'
    assert (
        transform_cell("if True:\n    %time x")
        == 'if True:\n    __omp_magic("time", "x")'
    )
    # Bracket-internal physical-line magic: host policy cannot see it,
    # runner backstop transforms it (rejected ones raise with hint).
    assert (
        transform_cell("x = [\n%time y\n]")
        == 'x = [\n__omp_magic("time", "y")\n]'
    )


def test_magic_after_multiline_string_still_transforms():
    source = 's = """\ntext\n"""\n%time x'
    expected = 's = """\ntext\n"""\n__omp_magic("time", "x")'
    assert transform_cell(source) == expected


def test_rejected_magics_raise_with_bash_hint():
    for fn, args in [
        (runner.__omp_magic, ("pip", "",)),
        (runner.__omp_magic, ("run", "s.py")),
        (runner.__omp_magic, ("load", "s.py")),
        (runner.__omp_magic_cell, ("bash", "", "id")),
        (runner.__omp_magic_cell, ("writefile", "out.txt", "hello")),
        (runner.__omp_shell, ("ls",)),
    ]:
        try:
            fn(*args)
        except RuntimeError as exc:
            assert "bash tool" in str(exc), str(exc)
        else:
            raise AssertionError(f"{fn.__name__}{args} did not raise")


def test_harmless_magic_dispatch_still_works():
    assert isinstance(runner.__omp_magic("who", ""), list)


def test_denied_magics_table_pins_names_and_forms():
    # Single tabular rule (name -> form); keep in lockstep with
    # DENIED_EVAL_MAGICS in policy.rs.
    assert runner._DENIED_MAGICS == {
        "pip": "line",
        "run": "line",
        "load": "line",
        "bash": "cell",
        "writefile": "cell",
    }
    # The other form of a denied name is not in the deny tier: it
    # falls through to the not-found NameError, as before.
    for fn, args in [
        (runner.__omp_magic, ("bash", "")),
        (runner.__omp_magic, ("writefile", "")),
        (runner.__omp_magic_cell, ("pip", "", "body")),
        (runner.__omp_magic_cell, ("run", "", "body")),
        (runner.__omp_magic_cell, ("load", "", "body")),
    ]:
        try:
            fn(*args)
        except NameError as exc:
            assert "not found" in str(exc), str(exc)
        else:
            raise AssertionError(f"{fn.__name__}{args} did not raise NameError")


if __name__ == "__main__":
    tests = [v for k, v in sorted(globals().items()) if k.startswith("test_")]
    for test in tests:
        test()
    print(f"OK {len(tests)} transform_cell tests passed")
