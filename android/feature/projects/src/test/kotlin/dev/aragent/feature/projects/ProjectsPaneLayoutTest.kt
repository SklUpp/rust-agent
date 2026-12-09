package dev.aragent.feature.projects

import org.junit.Assert.assertEquals
import org.junit.Test

class ProjectsPaneLayoutTest {

    @Test
    fun compactWidthKeepsSinglePane() {
        assertEquals(ProjectsPaneLayout.Single, projectsPaneLayout(320f, 600f, 840f))
        assertEquals(ProjectsPaneLayout.Single, projectsPaneLayout(599.9f, 600f, 840f))
    }

    @Test
    fun mediumWidthShowsListAndDetail() {
        assertEquals(ProjectsPaneLayout.ListDetail, projectsPaneLayout(600f, 600f, 840f))
        assertEquals(ProjectsPaneLayout.ListDetail, projectsPaneLayout(839.9f, 600f, 840f))
    }

    @Test
    fun expandedWidthAddsPreviewPane() {
        assertEquals(ProjectsPaneLayout.ListDetailAndExtra, projectsPaneLayout(840f, 600f, 840f))
        assertEquals(ProjectsPaneLayout.ListDetailAndExtra, projectsPaneLayout(1280f, 600f, 840f))
    }
}
