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
