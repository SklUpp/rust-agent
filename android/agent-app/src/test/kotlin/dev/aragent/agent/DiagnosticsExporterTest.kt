package dev.aragent.agent

import java.io.File
import java.nio.file.Files
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class DiagnosticsExporterTest {

    @Test
    fun mergeTimelineSortsByTsThenMonoAndSkipsMalformed() {
        val dir = Files.createTempDirectory("diag-merge-test").toFile()
        try {
            val a = File(dir, "ui.jsonl").apply {
                writeText(
                    listOf(
                        """{"ts":2000,"mono":5,"ev":"late-a"}""",
                        """not json at all""",
                        """{"ts":"oops","mono":1,"ev":"bad-ts"}""",
                        """{"ts":1000,"mono":9,"ev":"early-a"}""",
                        "",
                    ).joinToString("\n"),
                )
            }
            val b = File(dir, "server.jsonl").apply {
                writeText(
                    listOf(
                        """{"ts":2000,"mono":1,"ev":"late-b-early-mono"}""",
                        """{"mono":3,"ev":"missing-ts"}""",
                        """{"ts":1000,"mono":2,"ev":"early-b"}""",
                        """{"ts":1500,"ev":"no-mono-defaults-zero"}""",
                    ).joinToString("\n"),
                )
            }
            val out = StringBuilder()
            mergeTimeline(listOf(a, b), out)
            assertEquals(
                listOf(
                    """{"ts":1000,"mono":2,"ev":"early-b"}""",
                    """{"ts":1000,"mono":9,"ev":"early-a"}""",
                    """{"ts":1500,"ev":"no-mono-defaults-zero"}""",
                    """{"ts":2000,"mono":1,"ev":"late-b-early-mono"}""",
                    """{"ts":2000,"mono":5,"ev":"late-a"}""",
                ).joinToString("\n") + "\n",
                out.toString(),
            )
            val merged = out.toString()
            assertFalse(merged.contains("bad-ts"))
            assertFalse(merged.contains("missing-ts"))
            assertTrue(merged.contains("early-a"))
        } finally {
            dir.deleteRecursively()
        }
    }

    @Test
    fun clearLogStorageDeletesRouterLogsUnderFilesDir() {
        // Parity with DiagnosticsZipWriter: router logs live at
        // File(filesDir, "router/logs"), NOT under logs/.
        val filesDir = Files.createTempDirectory("diag-clear-router").toFile()
        try {
            val routerLogs = File(filesDir, "router/logs").apply { mkdirs() }
            File(routerLogs, "main.log.1").writeText("router one")
            File(routerLogs, "main.log.2").writeText("router two")
            File(File(routerLogs, "nested").apply { mkdirs() }, "deep.log").writeText("deep")

            DiagnosticsExporter.clearLogStorage(filesDir)

            assertFalse(File(routerLogs, "main.log.1").exists())
            assertFalse(File(routerLogs, "main.log.2").exists())
            assertFalse(File(routerLogs, "nested/deep.log").exists())
            assertTrue(routerLogs.isDirectory)
        } finally {
            filesDir.deleteRecursively()
        }
    }

    @Test
    fun clearLogStorageClearsLogsSubdirsAndLeavesDecoyRouterPath() {
        val filesDir = Files.createTempDirectory("diag-clear-logs").toFile()
        try {
            listOf("current", "archive", "exports", "crashes").forEach { sub ->
                val dir = File(filesDir, "logs/$sub").apply { mkdirs() }
                File(dir, "entry.log").writeText("x")
            }
            // Decoy at the old wrong path (logs/router/logs): clearLogs
            // must NOT delete it — it is not the real router log dir.
            val decoy = File(filesDir, "logs/router/logs").apply { mkdirs() }
            File(decoy, "decoy.log").writeText("decoy")

            DiagnosticsExporter.clearLogStorage(filesDir)

            listOf("current", "archive", "exports", "crashes").forEach { sub ->
                assertFalse(File(filesDir, "logs/$sub/entry.log").exists())
            }
            assertTrue(File(decoy, "decoy.log").exists())
        } finally {
            filesDir.deleteRecursively()
        }
    }

    @Test
    fun mergeTimelineSkipsMissingFilesAndEmptyInputs() {
        val dir = Files.createTempDirectory("diag-merge-missing").toFile()
        try {
            val out = StringBuilder()
            mergeTimeline(listOf(File(dir, "missing.jsonl")), out)
            assertEquals("", out.toString())
        } finally {
            dir.deleteRecursively()
        }
    }
}
