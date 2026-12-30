package dev.aragent.agent

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class ProcessDiagnosticsTest {

    @Test
    fun onlyFatalReasonsWithNonZeroStatusAreCrashes() {
        // LOW_MEMORY(3), CRASH(4), CRASH_NATIVE(5), ANR(6), EXCESSIVE_RESOURCE_USAGE(9)
        listOf(3, 4, 5, 6, 9).forEach { reason ->
            assertTrue("reason $reason", isCrashExit(reason, status = 9, description = ""))
        }
        // Not fatal / not a crash: UNKNOWN, EXIT_SELF, SIGNALED,
        // INITIALIZATION_FAILURE, PERMISSION_CHANGE, USER_REQUESTED,
        // USER_STOPPED, DEPENDENCY_DIED, OTHER(13), FREEZER, package changes.
        listOf(0, 1, 2, 7, 8, 10, 11, 12, 13, 14, 15, 16, 99).forEach { reason ->
            assertFalse("reason $reason", isCrashExit(reason, status = 9, description = ""))
        }
    }

    @Test
    fun zeroStatusAndSwipeUpCleanAreNotCrashes() {
        assertFalse(isCrashExit(reason = 4, status = 0, description = ""))
        assertFalse(isCrashExit(reason = 4, status = 9, description = "SwipeUpClean"))
        assertFalse(isCrashExit(reason = 6, status = 9, description = "stop pkg due to SwipeUpClean"))
    }

    @Test
    fun exitReasonNamesCoverThirteenAndAbove() {
        assertEquals("REASON_OTHER", exitReasonName(13))
        assertEquals("REASON_FREEZER", exitReasonName(14))
        assertEquals("REASON_PACKAGE_STATE_CHANGE", exitReasonName(15))
        assertEquals("REASON_PACKAGE_UPDATED", exitReasonName(16))
        assertEquals("REASON_99", exitReasonName(99))
    }
}
