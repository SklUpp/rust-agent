"""Wave 0 G1: _emit elides oversized frames instead of letting the host
drop the whole line (host cap = MAX_FRAME_BYTES in kernel.rs)."""

import io
import json
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))

import runner


def _capture(frame):
    buffer = io.StringIO()
    original = runner._RAW_STDOUT
    runner._RAW_STDOUT = buffer
    try:
        runner._emit(frame)
    finally:
        runner._RAW_STDOUT = original
    return buffer.getvalue()


def test_emit_elides_huge_image_data():
    frame = {
        "id": "run-1",
        "kind": "display",
        "bundle": {"outputs": [{"type": "image/png", "data": "x" * 9_000_000}]},
    }
    out = _capture(frame)
    assert len(out.encode("utf-8")) <= runner._FRAME_BYTE_CAP
    parsed = json.loads(out)
    assert parsed["bundle"]["outputs"][0]["data"] == "blob:elided"


def test_emit_falls_back_when_elision_is_not_enough():
    frame = {
        "id": "run-2",
        "kind": "display",
        "bundle": {"outputs": [{"type": "text/plain", "data": "y" * 500_000} for _ in range(32)]},
    }
    out = _capture(frame)
    assert len(out.encode("utf-8")) <= runner._FRAME_BYTE_CAP
    parsed = json.loads(out)
    assert parsed["id"] == "run-2"
    assert parsed["type"] == "stdout"
    assert "elided" in parsed["data"]


def test_emit_small_frame_unchanged():
    frame = {"id": "run-3", "kind": "stdout", "data": "hello\n"}
    parsed = json.loads(_capture(frame))
    assert parsed == frame
