package dev.aragent.app

import org.junit.Assert.assertEquals
import org.junit.Test

class AragentErrorsTest {

    @Test
    fun prefersTheExceptionMessage() {
        assertEquals(
            "catalog unavailable",
            AragentErrors.message(IllegalStateException("catalog unavailable"), "fallback"),
        )
    }

    @Test
    fun skipsBlankMessagesForTheTypeName() {
        assertEquals(
            "IllegalStateException",
            AragentErrors.message(IllegalStateException("   "), "fallback"),
        )
    }

    @Test
    fun skipsNullMessagesForTheTypeName() {
        assertEquals(
            "IllegalStateException",
            AragentErrors.message(IllegalStateException(), "fallback"),
        )
    }

    @Test
    fun fallsBackWhenNoTypeNameExists() {
        val anonymous = object : RuntimeException() {}

        assertEquals("fallback", AragentErrors.message(anonymous, "fallback"))
    }
}
