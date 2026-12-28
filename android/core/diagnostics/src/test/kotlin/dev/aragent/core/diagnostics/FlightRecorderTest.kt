package dev.aragent.core.diagnostics

import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

class FlightRecorderTest {
    @Test
    fun ringKeepsNewest256Records() {
        val recorder = FlightRecorder()
        repeat(300) { recorder.add("line-$it") }
        assertEquals(256, recorder.size())

        val snapshot = recorder.snapshot()
        assertEquals(256, snapshot.size)
        assertEquals("line-44", snapshot.first())
        assertEquals("line-299", snapshot.last())

        val lastHundred = recorder.snapshot(100)
        assertEquals(100, lastHundred.size)
        assertEquals("line-200", lastHundred.first())
        assertEquals("line-299", lastHundred.last())
        assertTrue(recorder.snapshot(0).isEmpty())
    }

    @Test
    fun flushEmitsOnlyUnflushedEntriesOnce() {
        val recorder = FlightRecorder()
        val debug = recorder.add("debug-1")
        val info = recorder.add("info-1")
        recorder.markFlushed(info)
        val debug2 = recorder.add("debug-2")

        assertEquals(listOf("debug-1", "debug-2"), recorder.drainUnflushed())
        assertTrue(recorder.drainUnflushed().isEmpty())
        recorder.markFlushed(debug)
        assertTrue(recorder.drainUnflushed().isEmpty())
        assertTrue(debug.flushed)
        assertTrue(info.flushed)
        assertTrue(debug2.flushed)
        assertEquals(3, recorder.size())
    }

    @Test
    fun evictedEntryFlushDoesNotThrowOrReturnRetainedLines() {
        val recorder = FlightRecorder(capacity = 2)
        val old = recorder.add("a")
        recorder.add("b")
        recorder.add("c")
        recorder.markFlushed(old)
        assertEquals(listOf("b", "c"), recorder.snapshot())
        assertEquals(listOf("b", "c"), recorder.drainUnflushed())
    }
}
