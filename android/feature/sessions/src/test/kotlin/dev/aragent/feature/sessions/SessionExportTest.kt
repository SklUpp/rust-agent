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

    @Test
    fun exportIsClearedOnlyForItsOwnSession() {
        assertTrue(exportDependsOnSession("/sessions/a.jsonl", "/sessions/a.jsonl"))
        assertFalse(exportDependsOnSession("/sessions/b.jsonl", "/sessions/a.jsonl"))
        assertFalse(exportDependsOnSession(null, "/sessions/a.jsonl"))
    }

    @Test
    fun sessionChangesAndLateResponsesInvalidateTheExport() {
        assertTrue(exportBelongsToAnotherSession("/sessions/a.jsonl", "/sessions/b.jsonl"))
        assertFalse(exportBelongsToAnotherSession("/sessions/a.jsonl", "/sessions/a.jsonl"))
        assertFalse(exportBelongsToAnotherSession(null, "/sessions/b.jsonl"))

        assertFalse(exportResponseStillOwned("/sessions/b.jsonl", "/sessions/a.jsonl"))
        assertTrue(exportResponseStillOwned("/sessions/a.jsonl", "/sessions/a.jsonl"))
        assertTrue(exportResponseStillOwned(null, null))
    }
}
