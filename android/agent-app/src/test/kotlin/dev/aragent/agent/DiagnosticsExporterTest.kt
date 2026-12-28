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
