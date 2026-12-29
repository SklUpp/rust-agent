package dev.aragent.core.chatui

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

class ComposerTokenLogicTest {

    @Test
    fun slashQueryRules() {
        assertEquals("", slashQuery("/"))
        assertEquals("mo", slashQuery("/mo"))
        assertNull(slashQuery("/new session"))
        assertNull(slashQuery("hello"))
        assertNull(slashQuery(""))
        assertNull(slashQuery("/mo\n"))
    }

    @Test
    fun atTokenRules() {
        assertEquals(0 to "", atToken("@"))
        assertEquals(6 to "src/ma", atToken("hello @src/ma"))
        assertEquals(0 to "a.kt", atToken("@a.kt"))
        // email-like: @ not at a word boundary
        assertNull(atToken("user@example.com"))
        // token already closed by whitespace
        assertNull(atToken("hi @a.kt there"))
        assertNull(atToken("no mention"))
    }

    @Test
    fun replaceAtTokenReplacesTrailingTokenOnly() {
        assertEquals("hello @src/main.kt ", replaceAtToken("hello @src/ma", 6, "src/main.kt"))
        assertEquals("@a.kt ", replaceAtToken("@a", 0, "a.kt"))
    }
}
