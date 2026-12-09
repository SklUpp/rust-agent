package dev.aragent.core.data.log

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import java.io.File

class LogSnapshotRepositoryTest {

    @Test
    fun mergesSourcesFiltersByLevelAndSearchAndExportsOldestFirst() {
        val filesDir = kotlin.io.path.createTempDirectory("aragent-snapshot-test").toFile()
        try {
            val logsDir = File(filesDir, "logs").apply { mkdirs() }
            File(logsDir, "app.log").writeText(
                "[2026-12-09 10:00:00.000] [INFO] [AragentApp] newest app line\n",
            )
            File(logsDir, "native.log").writeText(
                "[2026-12-09 09:00:00.000] [WARN] [AragentSvc] older native warning\n",
            )
            File(filesDir, "router/logs").mkdirs()
            File(filesDir, "router/logs/main.log").writeText("router started without level\n")

            val repo = LogSnapshotRepository(filesDir, logsDir)

            val all = repo.recent(LogFilter(limit = 10))
            assertEquals(3, all.size)
            assertEquals(LogSource.APP, all[0].source)
            assertEquals(LogLevel.INFO, all[0].level)
            assertEquals(LogSource.NATIVE, all[1].source)
            assertEquals(LogLevel.WARN, all[1].level)
            assertEquals(LogSource.ROUTER, all[2].source)
            assertNull(all[2].level)

            val warnings = repo.recent(LogFilter(levels = setOf(LogLevel.WARN)))
            assertEquals(1, warnings.size)
            assertEquals(LogSource.NATIVE, warnings.single().source)

            val searched = repo.recent(LogFilter(search = "router started"))
            assertEquals(1, searched.size)
            assertEquals(LogSource.ROUTER, searched.single().source)

            val nativeOnly = repo.recent(LogFilter(sources = setOf(LogSource.NATIVE)))
            assertEquals(setOf(LogSource.NATIVE), nativeOnly.map { it.source }.toSet())

            val export = repo.exportText()
            assertTrue(export.indexOf("older native") < export.indexOf("newest app"))

            repo.clear()
            assertTrue(repo.recent().isEmpty())
            assertEquals(0L, File(logsDir, "app.log").length())
        } finally {
            filesDir.deleteRecursively()
        }
    }

    @Test
    fun includesRotatedSegmentBeforeLiveFile() {
        val filesDir = kotlin.io.path.createTempDirectory("aragent-snapshot-rotate").toFile()
        try {
            val logsDir = File(filesDir, "logs").apply { mkdirs() }
            File(logsDir, "app.log.1").writeText("[2026-12-09 08:00:00.000] [INFO] [A] rotated\n")
            File(logsDir, "app.log").writeText("[2026-12-09 09:00:00.000] [INFO] [A] live\n")

            val lines = LogSnapshotRepository(filesDir, logsDir).recentLines()

            assertEquals(2, lines.size)
            assertTrue(lines[0].contains("live"))
            assertTrue(lines[1].contains("rotated"))
        } finally {
            filesDir.deleteRecursively()
        }
    }
}
