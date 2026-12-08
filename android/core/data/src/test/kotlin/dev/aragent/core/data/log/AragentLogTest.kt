package dev.aragent.core.data.log

import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class AragentLogTest {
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
        AragentLog.i(AragentLog.TAG_REPO, clean)
        AragentLog.e(AragentLog.TAG_APP, "synthetic failure", IllegalStateException("boom"))
    }
}
