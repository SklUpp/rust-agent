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

    @Test
    fun parsesUpstreamRouterFormatWithoutFractionalSeconds() {
        val filesDir = kotlin.io.path.createTempDirectory("aragent-snapshot-upstream").toFile()
        try {
            val logsDir = File(filesDir, "logs").apply { mkdirs() }
            File(filesDir, "router/logs").mkdirs()
            // Upstream LogFormatter: [ts] [request-id] [level-padded] [file:line] msg
            File(filesDir, "router/logs/main.log").writeText(
                "[2026-12-23 20:14:04] [a1b2c3d4] [debug ] [manager.go:524] hello\n" +
                    "[2026-12-23 20:14:05] [--------] [warn  ] [x.go:1] careful\n",
            )

            val entries = LogSnapshotRepository(filesDir, logsDir)
                .recent(LogFilter(sources = setOf(LogSource.ROUTER)))

            assertEquals(2, entries.size)
            assertEquals("2026-12-23 20:14:05", entries[0].timestamp)
            assertEquals(LogLevel.WARN, entries[0].level)
            assertEquals("2026-12-23 20:14:04", entries[1].timestamp)
            assertEquals(LogLevel.DEBUG, entries[1].level)
        } finally {
            filesDir.deleteRecursively()
        }
    }

    @Test
    fun readsTimestampedLumberjackRotationsNewestFirst() {
        val filesDir = kotlin.io.path.createTempDirectory("aragent-snapshot-lumberjack").toFile()
        try {
            val logsDir = File(filesDir, "logs").apply { mkdirs() }
            val routerLogs = File(filesDir, "router/logs").apply { mkdirs() }
            val oldest = File(routerLogs, "main-2026-12-23T20-14-04.000.log")
                .apply { writeText("[2026-12-23 20:14:04] [--------] [info  ] [a.go:1] oldest\n") }
            val middle = File(routerLogs, "main-2026-12-23T21-00-00.000.log")
                .apply { writeText("[2026-12-23 21:00:00] [--------] [info  ] [a.go:1] middle\n") }
            val live = File(routerLogs, "main.log")
                .apply { writeText("[2026-12-23 22:00:00] [--------] [info  ] [a.go:1] live\n") }
            // mtime order must win over name order for the rotated segments.
            assertTrue(oldest.setLastModified(1_000L))
            assertTrue(middle.setLastModified(2_000L))
            assertTrue(live.setLastModified(3_000L))

            val lines = LogSnapshotRepository(filesDir, logsDir)
                .recentLines(LogFilter(sources = setOf(LogSource.ROUTER)))

            assertEquals(3, lines.size)
            assertTrue(lines[0].contains("live"))
            assertTrue(lines[1].contains("middle"))
            assertTrue(lines[2].contains("oldest"))
        } finally {
            filesDir.deleteRecursively()
        }
    }

    @Test
    fun linesWithoutTimestampKeepReverseFileOrder() {
        val filesDir = kotlin.io.path.createTempDirectory("aragent-snapshot-nots").toFile()
        try {
            val logsDir = File(filesDir, "logs").apply { mkdirs() }
            File(filesDir, "router/logs").mkdirs()
            File(filesDir, "router/logs/main.log").writeText("first\nsecond\nthird\n")

            val lines = LogSnapshotRepository(filesDir, logsDir)
                .recentLines(LogFilter(sources = setOf(LogSource.ROUTER)))

            assertEquals(listOf("third", "second", "first"), lines)
        } finally {
            filesDir.deleteRecursively()
        }
    }
}
