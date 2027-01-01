package dev.aragent.agent

import java.io.File
import java.nio.file.Files
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class AgentServiceStagingGcTest {

    @Test
    fun pruneStaleStagedFilesDeletesOnlyOldFiles() {
        val dir = Files.createTempDirectory("staging-gc").toFile()
        try {
            val now = 100L * 24 * 60 * 60 * 1000
            val old = File(dir, "old.bin").apply { writeBytes(byteArrayOf(1)) }
            val fresh = File(dir, "fresh.bin").apply { writeBytes(byteArrayOf(2)) }
            val subdir = File(dir, "nested").apply { mkdirs() }
            assertTrue(old.setLastModified(now - STAGED_ATTACHMENTS_MAX_AGE_MS - 1))
            assertTrue(fresh.setLastModified(now))
            assertTrue(subdir.setLastModified(now - STAGED_ATTACHMENTS_MAX_AGE_MS - 1))

            val deleted = pruneStaleStagedFiles(dir, now, STAGED_ATTACHMENTS_MAX_AGE_MS)

            assertEquals(1, deleted)
            assertFalse(old.exists())
            assertTrue(fresh.exists())
            assertTrue(subdir.exists())
        } finally {
            dir.deleteRecursively()
        }
    }

    @Test
    fun pruneStaleStagedFilesKeepsFilesWithUnknownZeroMtime() {
        val dir = Files.createTempDirectory("staging-gc-zero").toFile()
        try {
            val now = 100L * 24 * 60 * 60 * 1000
            val unknownMtime = File(dir, "unknown.bin").apply { writeBytes(byteArrayOf(1)) }
            assertTrue(unknownMtime.setLastModified(0L))
            assertEquals(0L, unknownMtime.lastModified())

            val deleted = pruneStaleStagedFiles(dir, now, STAGED_ATTACHMENTS_MAX_AGE_MS)

            assertEquals(0, deleted)
            assertTrue(unknownMtime.exists())
        } finally {
            dir.deleteRecursively()
        }
    }

    @Test
    fun pruneStaleStagedFilesMissingDirIsNoOp() {
        val missing = File("definitely-missing-staging-dir-xyz")
        assertEquals(0, pruneStaleStagedFiles(missing, System.currentTimeMillis(), 1_000L))
    }
}
