package dev.aragent.core.diagnostics

import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertTrue
import org.junit.Test
import java.io.File
import kotlin.coroutines.Continuation
import kotlin.coroutines.EmptyCoroutineContext
import kotlin.coroutines.startCoroutine

class DiagLogTest {
    private val filesDir = File(System.getProperty("java.io.tmpdir")!!, "diag-log-test-${System.nanoTime()}")

    @After
    fun tearDown() {
        filesDir.deleteRecursively()
    }

    @Test
    fun logsNdjsonRedactsFlushesRingAndDumpsCrash() {
        filesDir.mkdirs()
        val root = filesDir.absolutePath
        DiagLog.init(filesDir, DiagProc.UI, isDebugBuild = false)
        DiagLog.setVerboseUntil(0L)
        assertEquals(0L, DiagLog.verboseUntil())

        logSampleRecords(root)
        runSuspend { DiagLog.flush() }

        val current = File(filesDir, "logs/current/ui.jsonl")
        assertTrue(current.isFile)
        assertLogLines(current, root)

        // Ring entries already flushed on ERROR must not be written twice.
        runSuspend { DiagLog.flush() }
        assertEquals(3, current.readLines().size)
        assertTrue(DiagLog.dropped >= 0L)

        assertCrashDump()
        assertFlightDump()
    }

    private fun logSampleRecords(root: String) {
        DiagLog.i(
            "scroll.state",
            "jump",
            "visible",
            mapOf("offset" to 42, "token" to "supersecret", "path" to "$root/data"),
        )
        DiagLog.d("jank", "frame", "debug-only-secret sk-1234567890abcdef")
        DiagLog.e(
            "srv.router",
            "failed",
            "Authorization: Bearer topsecret",
            mapOf("attempt" to 2, "ok" to false),
            IllegalStateException("boom token=leakme"),
        )
    }

    private fun assertLogLines(current: File, root: String) {
        val lines = current.readLines()
        assertEquals(3, lines.size)
        val info = lines[0]
        assertTrue(info.contains("\"lvl\":\"I\""))
        assertTrue(info.contains("\"proc\":\"ui\""))
        assertTrue(info.contains("\"mod\":\"scroll.state\""))
        assertTrue(info.contains("\"sid\":\"\",\"tid\":\"\",\"cid\":\"\""))
        assertTrue(info.contains("\"ev\":\"jump\""))
        assertTrue(info.contains("\"offset\":42"))
        assertTrue(info.contains("\"token\":\"<redacted>\""))
        assertFalse(info.contains("supersecret"))
        assertTrue(info.contains("\"path\":\"<app>/data\""))
        assertFalse(info.contains(root))

        val debug = lines[1]
        assertTrue(debug.contains("\"lvl\":\"D\""))
        assertTrue(debug.contains("sk-<redacted>"))
        assertFalse(debug.contains("1234567890abcdef"))

        val error = lines[2]
        assertTrue(error.contains("\"lvl\":\"E\""))
        assertFalse(error.contains("topsecret"))
        assertFalse(error.contains("leakme"))
        assertTrue(error.contains("Bearer <redacted>"))
        assertTrue(error.contains("\"stack\":"))
    }

    private fun assertCrashDump() {
        val crashFile = DiagLog.crashDump(IllegalStateException("crash token=crashsecret"))
        assertNotNull(crashFile)
        val crash = crashFile!!
        assertTrue(crash.name.startsWith("crash-"))
        assertTrue(crash.name.endsWith("-ui.json"))
        val crashText = crash.readText()
        assertFalse(crashText.contains("crashsecret"))
        assertTrue(crashText.contains("\"proc\":\"ui\""))
        assertTrue(crashText.contains("\"flight\":["))
    }

    private fun assertFlightDump() {
        val dumpFile = File(filesDir, "flight.jsonl")
        val count = DiagLog.dumpFlightRecorderTo(dumpFile)
        assertEquals(3, count)
        assertEquals(3, dumpFile.readLines().size)
    }

    private fun runSuspend(block: suspend () -> Unit) {
        var failure: Throwable? = null
        block.startCoroutine(object : Continuation<Unit> {
            override val context = EmptyCoroutineContext

            override fun resumeWith(result: Result<Unit>) {
                result.exceptionOrNull()?.let { failure = it }
            }
        })
        failure?.let { throw it }
    }
}
