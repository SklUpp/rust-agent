package dev.aragent.agent

import dev.aragent.core.chatui.ToolRun
import dev.aragent.core.chatui.isBenignSkip
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Assert.assertEquals
import org.junit.Test

class ChatModelsTest {
    private fun failed(
        errorCode: String = "",
        output: String = "",
        args: String = "",
    ): ToolRun = ToolRun(
        id = "c1",
        name = "bash",
        args = args,
        output = output,
        running = false,
        isError = true,
        errorCode = errorCode,
    )

    @Test
    fun cancelledCodesAreBenign() {
        assertTrue(failed(errorCode = "Cancelled").isBenignSkip())
        assertTrue(failed(errorCode = "cancelled").isBenignSkip())
        assertTrue(failed(errorCode = "Aborted").isBenignSkip())
    }

    @Test
    fun hardCodesAreNotBenign() {
        val hard = listOf(
            "Denied",
            "CommandFailed",
            "Timeout",
            "InvalidRequest",
            "NotFound",
            "Conflict",
            "Network",
            "AuthRejected",
            "RateLimited",
            "Unavailable",
            "Protocol",
            "Internal",
            "Corrupt",
            "UnsupportedCapability",
            "MaxSteps",
        )
        for (code in hard) {
            assertFalse("code=$code", failed(errorCode = code).isBenignSkip())
        }
    }

    @Test
    fun unknownCodeIsNotBenignEvenWithInterruptText() {
        assertFalse(
            failed(errorCode = "Mystery", output = "interrupted by steering").isBenignSkip(),
        )
    }

    @Test
    fun blankCodeFallsBackToText() {
        assertTrue(failed(output = "interrupted: c1").isBenignSkip())
        assertFalse(failed(output = "interrupted but failed with exception").isBenignSkip())
        assertFalse(failed(output = "boom").isBenignSkip())
    }

    @Test
    fun successfulToolIsNeverBenignSkip() {
        val ok = ToolRun(
            id = "c2",
            name = "read",
            args = "",
            running = false,
            isError = false,
            errorCode = "Cancelled",
        )
        assertFalse(ok.isBenignSkip())
    }

    @Test
    fun naturalModelCompareSortsNumbersNaturally() {
        val input = listOf("model-10", "Model-2", "model-1", "alpha", "model-02")
        assertEquals(
            listOf("alpha", "model-1", "Model-2", "model-02", "model-10"),
            input.sortedWith { a, b -> naturalModelCompare(a, b) },
        )
    }
}
