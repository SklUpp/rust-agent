package dev.aragent.core.data

import dev.aragent.core.data.workspace.WorkspaceSafRepository.Companion.sanitizeEntryName
import dev.aragent.core.data.workspace.WorkspaceSafRepository.Companion.sanitizeName
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

class WorkspaceNameTest {

    @Test
    fun keepsPlainNames() {
        assertEquals("project", sanitizeName("project"))
        assertEquals("my notes 2", sanitizeName(" my notes 2 "))
    }

    @Test
    fun rejectsTraversalAndSeparators() {
        assertNull(sanitizeName(".."))
        assertNull(sanitizeName("."))
        assertNull(sanitizeName(".hidden"))
        assertNull(sanitizeName("../escape"))
        assertNull(sanitizeName("a/b"))
        assertNull(sanitizeName("a\\b"))
        assertNull(sanitizeName("a\u0000b"))
        assertNull(sanitizeName(""))
        assertNull(sanitizeName("   "))
    }

    @Test
    fun rejectsOverlongNames() {
        assertNull(sanitizeName("x".repeat(129)))
    }

    @Test
    fun entryNamesAllowDotfilesButRejectTraversal() {
        assertEquals(".gitignore", sanitizeEntryName(" .gitignore "))
        assertNull(sanitizeEntryName("."))
        assertNull(sanitizeEntryName(".."))
        assertNull(sanitizeEntryName("../escape"))
    }
}
