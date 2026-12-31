package dev.aragent.agent

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class ProcessDiagnosticsTest {

    @Test
    fun allowlistedFatalReasonsAreCrashesRegardlessOfStatus() {
        // LOW_MEMORY(3), CRASH(4), CRASH_NATIVE(5), ANR(6),
        // EXCESSIVE_RESOURCE_USAGE(9), FREEZER(14),
        // MEMORY_LIMITER(17), ANOMALY(18).
        listOf(3, 4, 5, 6, 9, 14, 17, 18).forEach { reason ->
            assertTrue("reason $reason status 0", isCrashExit(reason, status = 0, description = ""))
            assertTrue("reason $reason status 9", isCrashExit(reason, status = 9, description = ""))
        }
    }

    @Test
    fun signaledIsCrashOnlyForSigkill() {
        assertTrue(isCrashExit(reason = 2, status = 9, description = ""))
        assertFalse(isCrashExit(reason = 2, status = 0, description = ""))
        assertFalse(isCrashExit(reason = 2, status = 15, description = ""))
    }

    @Test
    fun otherIsCrashOnlyForMemoryLimiterDescription() {
        assertTrue(isCrashExit(reason = 13, status = 0, description = "killed by MemoryLimiter"))
        assertTrue(isCrashExit(reason = 13, status = 9, description = "memorylimiter fallback"))
        assertFalse(isCrashExit(reason = 13, status = 0, description = ""))
        assertFalse(isCrashExit(reason = 13, status = 9, description = "unrelated"))
    }

    @Test
    fun userStopsAndSwipeUpCleanAreNotCrashes() {
        // USER_REQUESTED(10), USER_STOPPED(11) stay exempt.
        listOf(10, 11).forEach { reason ->
            assertFalse("reason $reason", isCrashExit(reason, status = 9, description = ""))
        }
        assertFalse(isCrashExit(reason = 4, status = 0, description = "SwipeUpClean"))
        assertFalse(isCrashExit(reason = 4, status = 9, description = "SwipeUpClean"))
        assertFalse(isCrashExit(reason = 6, status = 9, description = "stop pkg due to SwipeUpClean"))
        assertFalse(isCrashExit(reason = 13, status = 9, description = "MemoryLimiter SwipeUpClean"))
        assertFalse(isCrashExit(reason = 2, status = 9, description = "swipeupclean"))
    }

    @Test
    fun nonFatalReasonsRemainNonCrashes() {
        // UNKNOWN, EXIT_SELF, INITIALIZATION_FAILURE, PERMISSION_CHANGE,
        // DEPENDENCY_DIED, package changes and unknown values.
        listOf(0, 1, 7, 8, 12, 15, 16, 99).forEach { reason ->
            assertFalse("reason $reason", isCrashExit(reason, status = 9, description = ""))
        }
    }

    @Test
    fun dumpFileNamesIncludePid() {
        assertEquals("exit-1700000000000-4242.json", exitFileName(1_700_000_000_000L, 4242))
        assertEquals("anr-1700000000000-4242-ui.txt", anrDumpFileName(1_700_000_000_000L, 4242))
    }

    @Test
    fun parseExitRecordReadsNamespacedFieldsFromRealJson() {
        val text = """
            {
              "ts": 1700000000000,
              "pid": 4242,
              "reason": 4,
              "status": 0,
              "description": "quoted \"reason\":99 inside\nnext line"
            }
        """.trimIndent()
        val record = parseExitRecord(text)
        assertEquals(1_700_000_000_000L, record?.ts)
        assertEquals(4242L, record?.pid)
        assertEquals(4, record?.reason)
        assertEquals(0, record?.status)
        assertEquals("quoted \"reason\":99 inside\nnext line", record?.description)
    }

    @Test
    fun parseExitRecordAcceptsMissingOptionalFields() {
        val record = parseExitRecord("""{"ts":10,"pid":7}""")
        assertEquals(10L, record?.ts)
        assertEquals(7L, record?.pid)
        assertEquals(null, record?.reason)
        assertEquals(null, record?.status)
        assertEquals("", record?.description)
    }

    @Test
    fun parseExitRecordRejectsMalformedOrNonObjectJson() {
        assertEquals(null, parseExitRecord(""))
        assertEquals(null, parseExitRecord("not json"))
        assertEquals(null, parseExitRecord("[1,2]"))
        assertEquals(null, parseExitRecord("""{"ts":}"""))
    }

    @Test
    fun stallTrackerPausesInBackgroundAndResetsOnForeground() {
        val tracker = MainStallTracker()
        // Fresh process with no started activity stays paused.
        assertEquals(null, tracker.stalledMs(100_000L))

        tracker.onForeground(1_000L)
        assertEquals(null, tracker.stalledMs(2_000L))

        // Background/frozen: elapsedRealtime jumps ~10s on unfreeze, no stall.
        tracker.onBackground()
        assertEquals(null, tracker.stalledMs(20_000L))
        assertEquals(null, tracker.stalledMs(40_000L))

        // Foreground return re-bases the pong clock, so the frozen jump is gone.
        tracker.onForeground(40_000L)
        assertEquals(null, tracker.stalledMs(42_000L))
        assertEquals(3_000L, tracker.stalledMs(43_000L))
        // Reported once until the main thread answers.
        assertEquals(null, tracker.stalledMs(45_000L))

        tracker.onPong(45_000L)
        assertEquals(null, tracker.stalledMs(46_000L))
        assertEquals(3_000L, tracker.stalledMs(48_000L))
    }

    @Test
    fun stallTrackerClearsReportedOnRecovery() {
        val tracker = MainStallTracker()
        tracker.onForeground(0L)
        assertEquals(3_000L, tracker.stalledMs(3_000L))
        tracker.onPong(3_100L)
        assertEquals(null, tracker.stalledMs(4_000L))
        assertEquals(3_000L, tracker.stalledMs(6_100L))
    }

    @Test
    fun exitReasonNamesCoverThirteenAndAbove() {
        assertEquals("REASON_OTHER", exitReasonName(13))
        assertEquals("REASON_FREEZER", exitReasonName(14))
        assertEquals("REASON_PACKAGE_STATE_CHANGE", exitReasonName(15))
        assertEquals("REASON_PACKAGE_UPDATED", exitReasonName(16))
        assertEquals("REASON_MEMORY_LIMITER", exitReasonName(17))
        assertEquals("REASON_ANOMALY", exitReasonName(18))
        assertEquals("REASON_99", exitReasonName(99))
    }
}
