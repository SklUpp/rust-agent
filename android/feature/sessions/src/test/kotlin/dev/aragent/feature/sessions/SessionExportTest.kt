package dev.aragent.feature.sessions

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertTrue
import org.junit.Test

class SessionExportTest {

    @Test
    fun archiveNameEncodesTimestampAndExtension() {
        assertEquals(
            "aragent-session-1700000000000.zip",
            sessionArchiveName(1_700_000_000_000L),
        )
    }

    @Test
    fun archiveNameIsASafeFileName() {
        val name = sessionArchiveName(42L)
        assertFalse(name.contains('/'))
        assertFalse(name.contains('\\'))
        assertTrue(name.endsWith(".zip"))
    }

    @Test
    fun differentTimestampsProduceDifferentNames() {
        assertNotEquals(sessionArchiveName(1L), sessionArchiveName(2L))
    }
}
