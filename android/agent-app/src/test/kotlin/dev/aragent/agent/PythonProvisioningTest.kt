package dev.aragent.agent

import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class PythonProvisioningTest {

    @Test
    fun installedBundleAlwaysMarksDone() {
        assertTrue(
            PythonProvisioning.shouldMarkDone(
                hasInterpreter = true,
                bundle = PythonProvisioning.PythonBundleResult.INSTALLED,
            ),
        )
        assertTrue(
            PythonProvisioning.shouldMarkDone(
                hasInterpreter = false,
                bundle = PythonProvisioning.PythonBundleResult.INSTALLED,
            ),
        )
    }

    @Test
    fun absentBundleMarksDoneOnlyAsNoInterpreterNoOp() {
        assertTrue(
            PythonProvisioning.shouldMarkDone(
                hasInterpreter = false,
                bundle = PythonProvisioning.PythonBundleResult.ABSENT,
            ),
        )
        assertFalse(
            PythonProvisioning.shouldMarkDone(
                hasInterpreter = true,
                bundle = PythonProvisioning.PythonBundleResult.ABSENT,
            ),
        )
    }

    @Test
    fun failedExtractionNeverMarksDone() {
        assertFalse(
            PythonProvisioning.shouldMarkDone(
                hasInterpreter = true,
                bundle = PythonProvisioning.PythonBundleResult.FAILED,
            ),
        )
        assertFalse(
            PythonProvisioning.shouldMarkDone(
                hasInterpreter = false,
                bundle = PythonProvisioning.PythonBundleResult.FAILED,
            ),
        )
    }
}
