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

    /** Current point + collected absolute points across a path. */
    private class PointSink(val out: MutableList<Pair<Float, Float>>) {
        var curX = 0f
        var curY = 0f

        fun point(x: Float, y: Float) {
            curX = x
            curY = y
            out += x to y
        }

        fun relative(dx: Float, dy: Float) = point(curX + dx, curY + dy)

        fun control(x: Float, y: Float) {
            out += x to y
        }
    }

    /** Absolute `PathNode` kinds: true when handled. */
    private fun applyAbsolute(segment: PathNode, sink: PointSink): Boolean {
        when (segment) {
            is PathNode.MoveTo -> sink.point(segment.x, segment.y)
            is PathNode.LineTo -> sink.point(segment.x, segment.y)
            is PathNode.HorizontalTo -> sink.point(segment.x, sink.curY)
            is PathNode.VerticalTo -> sink.point(sink.curX, segment.y)
            is PathNode.CurveTo -> {
                sink.control(segment.x1, segment.y1)
                sink.control(segment.x2, segment.y2)
                sink.point(segment.x3, segment.y3)
            }
            is PathNode.QuadTo -> {
                sink.control(segment.x1, segment.y1)
                sink.point(segment.x2, segment.y2)
            }
            is PathNode.Close -> Unit
            else -> return false
        }
        return true
    }

    /** `Relative*` `PathNode` kinds: true when handled. */
    private fun applyRelative(segment: PathNode, sink: PointSink): Boolean {
        when (segment) {
            is PathNode.RelativeMoveTo -> sink.relative(segment.dx, segment.dy)
            is PathNode.RelativeLineTo -> sink.relative(segment.dx, segment.dy)
            is PathNode.RelativeHorizontalTo -> sink.point(sink.curX + segment.dx, sink.curY)
            is PathNode.RelativeVerticalTo -> sink.point(sink.curX, sink.curY + segment.dy)
            is PathNode.RelativeCurveTo -> {
                sink.control(sink.curX + segment.dx1, sink.curY + segment.dy1)
                sink.control(sink.curX + segment.dx2, sink.curY + segment.dy2)
                sink.relative(segment.dx3, segment.dy3)
            }
            is PathNode.RelativeQuadTo -> {
                sink.control(sink.curX + segment.dx1, sink.curY + segment.dy1)
                sink.relative(segment.dx2, segment.dy2)
            }
            else -> return false
        }
        return true
    }

    /** Collects every absolute point a path touches, tracking the current
     *  point across `Relative*` nodes so `curveToRelative` control points
     *  and endpoints are checked in viewport coordinates. */
    private fun collectPoints(node: VectorNode, out: MutableList<Pair<Float, Float>>) {
        when (node) {
            is VectorPath -> {
                val sink = PointSink(out)
                for (segment in node.pathData) {
                    if (!applyAbsolute(segment, sink)) {
                        applyRelative(segment, sink)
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
