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

    private fun newTempDir(): File {
        val dir = kotlin.io.path.createTempDirectory("aragent-log-test").toFile()
        tempDir = dir
        return dir
    }
}
