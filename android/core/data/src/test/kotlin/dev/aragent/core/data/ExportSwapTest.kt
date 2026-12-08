package dev.aragent.core.data

import dev.aragent.core.data.workspace.ExportSwap
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class ExportSwapTest {

    @Test
    fun stagingFailureRestoresOriginal() {
        var restored = false
        var tempInstalled = false

        val failure = ExportSwap.run(
            hasExisting = true,
            name = "preview.txt",
            stagingName = ".preview.txt.bak-1",
            renameExisting = { false },
            renameTemp = {
                tempInstalled = true
                false
            },
            restoreExisting = {
                restored = true
                true
            },
        )

        assertEquals("could not stage export", failure)
        assertTrue(restored)
        assertTrue(tempInstalled == false)
    }

    @Test
    fun installFailureSurfacesPreservedBackupWhenRestoreFails() {
        val failure = ExportSwap.run(
            hasExisting = true,
            name = "preview.txt",
            stagingName = ".preview.txt.bak-1",
            renameExisting = { true },
            renameTemp = { false },
            restoreExisting = { false },
        )

        assertEquals(
            "could not install export; existing copy preserved as .preview.txt.bak-1",
            failure,
        )
    }

    @Test
    fun successfulSwapHasNoError() {
        assertNull(
            ExportSwap.run(
                hasExisting = true,
                name = "preview.txt",
                stagingName = ".preview.txt.bak-1",
                renameExisting = { true },
                renameTemp = { true },
                restoreExisting = { true },
            ),
        )
    }
}
