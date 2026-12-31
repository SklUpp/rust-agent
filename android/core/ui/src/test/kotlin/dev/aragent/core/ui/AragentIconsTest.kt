package dev.aragent.core.ui

import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.graphics.vector.PathSegment
import androidx.compose.ui.graphics.vector.VectorGroup
import androidx.compose.ui.graphics.vector.VectorNode
import androidx.compose.ui.graphics.vector.VectorPath
import org.junit.Assert.assertTrue
import org.junit.Test

class AragentIconsTest {

    private fun groupChildren(group: VectorGroup): List<VectorNode> {
        val field = group.javaClass.getDeclaredField("children")
        field.isAccessible = true
        @Suppress("UNCHECKED_CAST")
        return field.get(group) as List<VectorNode>
    }

    private fun collectPoints(node: VectorNode, out: MutableList<Pair<Float, Float>>) {
        when (node) {
            is VectorPath -> node.pathData.forEach { segment ->
                when (segment) {
                    is PathSegment.MoveTo -> out += segment.x to segment.y
                    is PathSegment.LineTo -> out += segment.x to segment.y
                    is PathSegment.CurveTo -> {
                        out += segment.x1 to segment.y1
                        out += segment.x2 to segment.y2
                        out += segment.x3 to segment.y3
                    }
                    is PathSegment.QuadraticBezierTo -> {
                        out += segment.x1 to segment.y1
                        out += segment.x2 to segment.y2
                    }
                    is PathSegment.Close -> Unit
                    else -> Unit
                }
            }
            is VectorGroup -> groupChildren(node).forEach { collectPoints(it, out) }
            else -> Unit
        }
    }

    private fun pointsOf(icon: ImageVector): List<Pair<Float, Float>> =
        mutableListOf<Pair<Float, Float>>().also { collectPoints(icon.root, it) }

    @Test
    fun languageMeridianStaysInsideViewportAndRing() {
        // ATT-44 2.4: the meridian return curve had dy1 = +4.5f from the
        // bottom point (12, 21), putting its first control point at
        // y = 25.5 — outside the 24x24 viewport — and dragging the rendered
        // curve to y ≈ 21.7, past the ring bottom edge (21). With dy1
        // negated the meridian is a symmetric ellipse inside the ring.
        val points = pointsOf(AragentIcons.Outlined.Language)
        val outOfViewport = points.filter { (x, y) -> x !in 0f..24f || y !in 0f..24f }
        assertTrue("points outside 24x24 viewport: $outOfViewport", outOfViewport.isEmpty())
        val maxY = points.maxOf { it.second }
        assertTrue("maxY $maxY past ring bottom edge 21", maxY <= 21.01f)
    }

    @Test
    fun helpOutlineStaysInsideViewport() {
        // Re-verified for ATT-44 2.4 (Batch 0 finding said OK): hook and dot
        // control points all lie within the 24x24 viewport.
        val points = pointsOf(AragentIcons.Outlined.HelpOutline)
        val outOfViewport = points.filter { (x, y) -> x !in 0f..24f || y !in 0f..24f }
        assertTrue("points outside 24x24 viewport: $outOfViewport", outOfViewport.isEmpty())
    }
}
