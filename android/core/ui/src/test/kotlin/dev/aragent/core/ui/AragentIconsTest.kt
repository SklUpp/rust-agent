package dev.aragent.core.ui

import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.graphics.vector.PathNode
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

    /** Collects every absolute point a path touches, tracking the current
     *  point across `Relative*` nodes so `curveToRelative` control points
     *  and endpoints are checked in viewport coordinates. */
    private fun collectPoints(node: VectorNode, out: MutableList<Pair<Float, Float>>) {
        when (node) {
            is VectorPath -> {
                var curX = 0f
                var curY = 0f
                node.pathData.forEach { segment ->
                    when (segment) {
                        is PathNode.MoveTo -> {
                            curX = segment.x
                            curY = segment.y
                            out += curX to curY
                        }
                        is PathNode.RelativeMoveTo -> {
                            curX += segment.dx
                            curY += segment.dy
                            out += curX to curY
                        }
                        is PathNode.LineTo -> {
                            curX = segment.x
                            curY = segment.y
                            out += curX to curY
                        }
                        is PathNode.RelativeLineTo -> {
                            curX += segment.dx
                            curY += segment.dy
                            out += curX to curY
                        }
                        is PathNode.HorizontalTo -> {
                            curX = segment.x
                            out += curX to curY
                        }
                        is PathNode.VerticalTo -> {
                            curY = segment.y
                            out += curX to curY
                        }
                        is PathNode.RelativeHorizontalTo -> {
                            curX += segment.dx
                            out += curX to curY
                        }
                        is PathNode.RelativeVerticalTo -> {
                            curY += segment.dy
                            out += curX to curY
                        }
                        is PathNode.CurveTo -> {
                            out += segment.x1 to segment.y1
                            out += segment.x2 to segment.y2
                            curX = segment.x3
                            curY = segment.y3
                            out += curX to curY
                        }
                        is PathNode.RelativeCurveTo -> {
                            out += (curX + segment.dx1) to (curY + segment.dy1)
                            out += (curX + segment.dx2) to (curY + segment.dy2)
                            curX += segment.dx3
                            curY += segment.dy3
                            out += curX to curY
                        }
                        is PathNode.QuadTo -> {
                            out += segment.x1 to segment.y1
                            curX = segment.x2
                            curY = segment.y2
                            out += curX to curY
                        }
                        is PathNode.RelativeQuadTo -> {
                            out += (curX + segment.dx1) to (curY + segment.dy1)
                            curX += segment.dx2
                            curY += segment.dy2
                            out += curX to curY
                        }
                        is PathNode.Close -> Unit
                        else -> Unit
                    }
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
        // The meridian's control points must actually be collected (the
        // relative curve branches above): the return curve's first
        // control point sits at (7.5, 16.5).
        assertTrue(
            "meridian control points missing: $points",
            points.any { (x, y) -> kotlin.math.abs(x - 7.5f) < 0.01f && kotlin.math.abs(y - 16.5f) < 0.01f },
        )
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
