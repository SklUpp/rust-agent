package dev.aragent.feature.projects

internal enum class ProjectsPaneLayout { Single, ListDetail, ListDetailAndExtra }

/** Material list-detail: one pane below medium, two panes at medium, three at expanded. */
internal fun projectsPaneLayout(
    widthDp: Float,
    mediumBreakpointDp: Float,
    expandedBreakpointDp: Float,
): ProjectsPaneLayout = when {
    widthDp < mediumBreakpointDp -> ProjectsPaneLayout.Single
    widthDp < expandedBreakpointDp -> ProjectsPaneLayout.ListDetail
    else -> ProjectsPaneLayout.ListDetailAndExtra
}
