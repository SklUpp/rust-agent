package dev.aragent.core.data

import dev.aragent.core.data.workspace.WorkspaceCopy
import dev.aragent.core.data.workspace.WorkspaceTransaction
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertThrows
import org.junit.Assert.assertTrue
import org.junit.Test
import java.io.ByteArrayInputStream
import java.io.ByteArrayOutputStream
import java.io.File
import java.nio.file.Files

class WorkspaceCopyTest {

    @Test
    fun unknownLengthStreamAbortsMidCopy() {
        val input = object : java.io.InputStream() {
            private var remaining = 64 * 1024
            override fun read(): Int {
                if (remaining <= 0) return -1
                remaining -= 1
                return 0x41
            }
        }
        val output = ByteArrayOutputStream()
        val budget = WorkspaceCopy.Budget(maxBytes = 1024)

        assertThrows(IllegalStateException::class.java) {
            WorkspaceCopy.copy(input, output, budget)
        }
        assertTrue(budget.copied > 1024)
        assertTrue(output.size() <= 2048)
    }

    @Test
    fun failedImportPreservesExistingWorkspace() {
        val root = Files.createTempDirectory("workspaces").toFile()
        val existing = File(root, "demo").apply { mkdirs() }
        File(existing, "keep.txt").writeText("keep me")

        val transaction = WorkspaceTransaction(root, "demo")
        File(transaction.start(), "partial.txt").writeText("partial")
        transaction.abort()

        assertEquals("keep me", File(existing, "keep.txt").readText())
        assertFalse(transaction.temp.exists())
        assertTrue(transaction.destination.exists())
    }

    @Test
    fun successfulImportSwapsInNewWorkspace() {
        val root = Files.createTempDirectory("workspaces").toFile()
        val existing = File(root, "demo").apply { mkdirs() }
        File(existing, "old.txt").writeText("old")

        val transaction = WorkspaceTransaction(root, "demo")
        File(transaction.start(), "new.txt").writeText("new")
        transaction.commit()

        assertEquals("new", File(existing, "new.txt").readText())
        assertFalse(File(existing, "old.txt").exists())
        assertFalse(transaction.temp.exists())
    }

    @Test
    fun failedRestorePreservesBackupPath() {
        val root = Files.createTempDirectory("workspaces").toFile()
        val existing = File(root, "demo").apply { mkdirs() }
        File(existing, "keep.txt").writeText("keep me")
        val transaction = WorkspaceTransaction(root, "demo") { from, to ->
            when {
                to.name == "demo" && from.name.startsWith(".import-") -> false
                to.name == "demo" && from.name.startsWith(".backup-") -> false
                else -> from.renameTo(to)
            }
        }
        File(transaction.start(), "new.txt").writeText("new")

        val failure = assertThrows(IllegalStateException::class.java) {
            transaction.commit()
        }
        val backup = root.listFiles().orEmpty().single { it.name.startsWith(".backup-demo-") }

        assertTrue(failure.message.orEmpty().contains(backup.absolutePath))
        assertEquals("keep me", File(backup, "keep.txt").readText())
        assertFalse(transaction.destination.exists())
        transaction.abort()
    }

    @Test
    fun interruptedSwapRestoresNewestBackup() {
        val root = Files.createTempDirectory("workspaces").toFile()
        val older = File(root, ".backup-demo-${java.util.UUID.randomUUID()}").apply { mkdirs() }
        val newer = File(root, ".backup-demo-${java.util.UUID.randomUUID()}").apply { mkdirs() }
        File(older, "old.txt").writeText("old")
        File(newer, "new.txt").writeText("new")
        older.setLastModified(1_000L)
        newer.setLastModified(2_000L)

        assertTrue(WorkspaceTransaction.recoverInterruptedSwap(File(root, "demo")))

        val destination = File(root, "demo")
        assertEquals("new", File(destination, "new.txt").readText())
        assertTrue(newer.exists() == false)
        assertTrue(older.exists())
    }

    @Test
    fun successfulCopyHonorsBudget() {
        val output = ByteArrayOutputStream()
        val budget = WorkspaceCopy.Budget(maxBytes = 1024)

        WorkspaceCopy.copy(ByteArrayInputStream(ByteArray(400)), output, budget)

        assertEquals(400L, budget.copied)
        assertEquals(400, output.size())
    }
}
