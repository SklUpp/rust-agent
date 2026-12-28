package dev.aragent.core.diagnostics

import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import java.io.File
import java.util.zip.GZIPInputStream

class NdjsonWriterTest {
    private lateinit var logsDir: File

    @Before
    fun setUp() {
        logsDir = File(System.getProperty("java.io.tmpdir")!!, "diag-writer-${System.nanoTime()}")
        logsDir.mkdirs()
    }

    @After
    fun tearDown() {
        logsDir.deleteRecursively()
    }

    @Test
    fun rotatesAtCapAndGzipsArchives() {
        val writer = NdjsonWriter(
            logsDir = logsDir,
            proc = DiagProc.UI,
            procCapBytes = 100,
            batchSize = 16,
            flushIntervalMs = 5,
        )
        val firstBatch = (1..3).map { """{"msg":"line-$it-payload"}""" }
        for (line in firstBatch) writer.submit(line)
        writer.flushBlocking(2_000)
        val current = File(logsDir, "current/ui.jsonl")
        val archive1 = File(logsDir, "archive/ui.1.jsonl.gz")
        assertTrue(current.isFile)
        assertFalse(archive1.exists())

        val fourth = """{"msg":"line-4-payload"}"""
        writer.submit(fourth)
        writer.flushBlocking(2_000)
        assertTrue(archive1.isFile)
        val archived = readGzip(archive1)
        for (line in firstBatch + fourth) {
            assertTrue(archived.contains(line))
        }
        assertFalse(current.exists())

        val after = """{"msg":"after-rotation"}"""
        writer.submit(after)
        writer.flushBlocking(2_000)
        assertTrue(current.isFile)
        assertEquals(after + "\n", current.readText())
    }

    @Test
    fun keepsAtMostFourArchivesPerStream() {
        val writer = NdjsonWriter(
            logsDir = logsDir,
            proc = DiagProc.SERVER_KT,
            procCapBytes = 20,
            maxArchivesPerStream = 4,
            batchSize = 16,
            flushIntervalMs = 5,
        )
        for (i in 1..6) {
            writer.submit("""{"msg":"i-$i-xxxxxxxxxxxx"}""")
            writer.flushBlocking(2_000)
        }
        val archiveDir = File(logsDir, "archive")
        val names = archiveDir.listFiles()!!
            .filter { it.name.endsWith(".jsonl.gz") }
            .map { it.name }
            .sorted()
        assertEquals(
            listOf(
                "server-kt.3.jsonl.gz",
                "server-kt.4.jsonl.gz",
                "server-kt.5.jsonl.gz",
                "server-kt.6.jsonl.gz",
            ),
            names,
        )
        assertTrue(readGzip(File(archiveDir, "server-kt.6.jsonl.gz")).contains("i-6"))
    }

    @Test
    fun pruneQuotaDeletesOldestArchivesAndIgnoresCrashesAndCurrent() {
        val archiveDir = File(logsDir, "archive").apply { mkdirs() }
        val currentDir = File(logsDir, "current").apply { mkdirs() }
        val crashesDir = File(logsDir, "crashes").apply { mkdirs() }
        val archive1 = File(archiveDir, "ui.1.jsonl.gz").apply {
            writeBytes(ByteArray(100) { 'a'.code.toByte() })
            setLastModified(1_000L)
        }
        val archive2 = File(archiveDir, "ui.2.jsonl.gz").apply {
            writeBytes(ByteArray(100) { 'b'.code.toByte() })
            setLastModified(2_000L)
        }
        val archive3 = File(archiveDir, "ui.3.jsonl.gz").apply {
            writeBytes(ByteArray(100) { 'c'.code.toByte() })
            setLastModified(3_000L)
        }
        val current = File(currentDir, "ui.jsonl").apply { writeText("z".repeat(100), Charsets.UTF_8) }
        val crash = File(crashesDir, "crash-1-ui.json").apply { writeBytes(ByteArray(500)) }

        val writer = NdjsonWriter(
            logsDir = logsDir,
            proc = DiagProc.UI,
            totalQuotaBytes = 320,
            maxArchivesPerStream = 4,
        )
        // Counted footprint is 100 (current) + 300 (archives) = 400; crashes are
        // excluded from the quota. Deleting the oldest archive leaves 300 <= 320.
        writer.pruneQuota()
        assertFalse(archive1.exists())
        assertTrue(archive2.exists())
        assertTrue(archive3.exists())
        assertTrue(current.exists())
        assertTrue(crash.exists())
    }

    @Test
    fun rotationTriggersQuotaPrune() {
        val archiveDir = File(logsDir, "archive").apply { mkdirs() }
        File(archiveDir, "ui.1.jsonl.gz").apply {
            writeBytes(ByteArray(100) { 'a'.code.toByte() })
            setLastModified(1_000L)
        }
        File(archiveDir, "ui.2.jsonl.gz").apply {
            writeBytes(ByteArray(100) { 'b'.code.toByte() })
            setLastModified(2_000L)
        }
        val writer = NdjsonWriter(
            logsDir = logsDir,
            proc = DiagProc.UI,
            procCapBytes = 20,
            totalQuotaBytes = 200,
            maxArchivesPerStream = 4,
            batchSize = 16,
            flushIntervalMs = 5,
        )
        writer.submit("""{"msg":"fresh-rotation-payload"}""")
        writer.flushBlocking(2_000)
        assertFalse(File(archiveDir, "ui.1.jsonl.gz").exists())
        assertTrue(File(archiveDir, "ui.2.jsonl.gz").exists())
        assertTrue(File(archiveDir, "ui.3.jsonl.gz").isFile)
    }

    @Test
    fun writeCrashKeepsConfiguredNumberOfFiles() {
        val writer = NdjsonWriter(
            logsDir = logsDir,
            proc = DiagProc.UI,
            maxCrashFiles = 3,
        )
        for (i in 1..5) {
            val file = writer.writeCrash("crash-${1000 + i}-ui.json", """{"i":$i}""")
            assertTrue(file != null)
            assertEquals("""{"i":$i}""", file!!.readText())
        }
        val names = File(logsDir, "crashes").listFiles()!!.map { it.name }.sorted()
        assertEquals(
            listOf("crash-1003-ui.json", "crash-1004-ui.json", "crash-1005-ui.json"),
            names,
        )
    }

    private fun readGzip(file: File): String = GZIPInputStream(file.inputStream()).use { input ->
        input.readBytes().toString(Charsets.UTF_8)
    }
}
