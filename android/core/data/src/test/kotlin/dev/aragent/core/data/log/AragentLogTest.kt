package dev.aragent.core.data.log

import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import java.io.File

class AragentLogTest {

    private var tempDir: File? = null

    @After
    fun cleanup() {
        AragentLog.clearLog()
        tempDir?.deleteRecursively()
    }

    @Test
    fun redactsTokensAndJsonSecretsWithoutCrashingOnJvm() {
        val raw = """Bearer secret-jwt sk-abc123456789 {"apiKey":"my-key","managementSecret":"mgmt-123"}"""
        val clean = AragentLog.redact(raw)

        assertFalse(clean.contains("secret-jwt"))
        assertFalse(clean.contains("sk-abc123456789"))
        assertFalse(clean.contains("my-key"))
        assertFalse(clean.contains("mgmt-123"))
        assertTrue(clean.contains("<redacted>"))

        // Must be safe under host JVM unit tests where android.util.Log is unmocked.
        AragentLog.init(newTempDir())
        AragentLog.i(AragentLog.TAG_REPO, clean)
        AragentLog.e(AragentLog.TAG_APP, "synthetic failure", IllegalStateException("boom"))
    }

    @Test
    fun keepsBoundedRedactedRingAndAppendsToAppLog() {
        val dir = newTempDir()
        AragentLog.init(dir)

        AragentLog.i("TestTag", "Bearer secret-token first")
        AragentLog.w("TestTag", "second line")

        val ring = AragentLog.recentLines()
        assertEquals(2, ring.size)
        assertTrue(ring[0].contains("[INFO] [TestTag]"))
        assertFalse(ring[0].contains("secret-token"))
        assertTrue(ring[1].contains("[WARN] [TestTag] second line"))

        val file = File(dir, "app.log")
        assertTrue(file.isFile)
        val text = file.readText()
        assertTrue(text.contains("[INFO] [TestTag]"))
        assertTrue(text.contains("[WARN] [TestTag] second line"))
        assertFalse(text.contains("secret-token"))

        AragentLog.clearLog()
        assertTrue(AragentLog.recentLines().isEmpty())
        assertFalse(file.exists())
    }

    @Test
    fun rotatesOversizedAppLogOnInitAndWrite() {
        val dir = newTempDir()
        val appLog = File(dir, "app.log")
        appLog.writeBytes(ByteArray(1024 * 1024 + 1))

        AragentLog.init(dir)
        assertTrue(File(dir, "app.log.1").exists())
        assertFalse(appLog.exists())

        AragentLog.i("TestTag", "after rotation")
        assertTrue(appLog.isFile)
        assertTrue(appLog.readText().contains("after rotation"))
    }

    @Test
    fun ringBufferKeepsOnlyMostRecentThousandLines() {
        val dir = newTempDir()
        AragentLog.init(dir)

        repeat(1_200) { AragentLog.i("Ring", "line $it") }

        val lines = AragentLog.recentLines()
        assertEquals(1_000, lines.size)
        assertTrue(lines.first().contains("line 200"))
        assertTrue(lines.last().contains("line 1199"))
        val recent = AragentLog.recentLines(10)
        assertEquals(10, recent.size)
        assertTrue(recent.first().contains("line 1190"))
    }

    @Test
    fun aggregatesAndFiltersAppAgentAndRouterMainLogs() {
        val filesDir = newTempDir()
        val logsDir = File(filesDir, "logs")
        AragentLog.init(logsDir)
        AragentLog.i("AppTag", "local app line")

        File(logsDir, "aragent.log").appendText(
            "[2999-01-01 00:00:00.000] [ERROR] [AragentJni] agent failure\n",
        )
        val routerLogs = File(filesDir, "router/logs").apply { mkdirs() }
        File(routerLogs, "main.log").appendText("router booted without level\n")

        val repository = LogSnapshotRepository(filesDir, logsDir)
        val all = repository.recent()
        assertEquals(3, all.size)
        assertEquals(LogSource.AGENT, all[0].source)
        assertEquals(LogLevel.ERROR, all[0].level)
        assertEquals(LogSource.ROUTER, all.last().source)

        assertEquals(setOf(LogSource.APP, LogSource.AGENT, LogSource.ROUTER), all.map { it.source }.toSet())

        val errors = repository.recent(LogFilter(levels = setOf(LogLevel.ERROR)))
        assertEquals(1, errors.size)
        assertEquals(LogSource.AGENT, errors.single().source)

        val agentOnly = repository.recent(LogFilter(sources = setOf(LogSource.AGENT)))
        assertEquals(1, agentOnly.size)
        assertTrue(agentOnly.single().line.contains("agent failure"))

        val searched = repository.recent(LogFilter(search = "router booted"))
        assertEquals(1, searched.size)
        assertEquals(LogSource.ROUTER, searched.single().source)
    }

    private fun newTempDir(): File {
        val dir = kotlin.io.path.createTempDirectory("aragent-log-test").toFile()
        tempDir = dir
        return dir
    }
}
