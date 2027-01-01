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
        var startX = 0f
        var startY = 0f
        private var lastCtrlX = 0f
        private var lastCtrlY = 0f
        private var hasLastCtrl = false

        fun point(x: Float, y: Float) {
            curX = x
            curY = y
            out += x to y
            hasLastCtrl = false
        }

        fun movePoint(x: Float, y: Float) {
            point(x, y)
            startX = curX
            startY = curY
        }

        fun relative(dx: Float, dy: Float) = point(curX + dx, curY + dy)

        fun control(x: Float, y: Float) {
            out += x to y
            lastCtrlX = x
            lastCtrlY = y
            hasLastCtrl = true
        }

        /** Reflective-curve first control: mirror of the previous
         *  segment's second control about the current point. */
        fun reflectedControl(): Pair<Float, Float> =
            if (hasLastCtrl) (2 * curX - lastCtrlX) to (2 * curY - lastCtrlY) else curX to curY
    }

    /** Absolute `PathNode` kinds: true when handled. */
    private fun applyAbsolute(segment: PathNode, sink: PointSink): Boolean {
        when (segment) {
            is PathNode.MoveTo -> sink.movePoint(segment.x, segment.y)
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
            is PathNode.ReflectiveCurveTo -> {
                // Node pairs are (second control, endpoint); the first
                // control is the reflection of the previous one.
                val reflected = sink.reflectedControl()
                sink.control(reflected.first, reflected.second)
                sink.control(segment.x1, segment.y1)
                sink.point(segment.x2, segment.y2)
            }
            is PathNode.ArcTo -> sink.point(segment.arcStartX, segment.arcStartY)
            is PathNode.Close -> sink.point(sink.startX, sink.startY)
            else -> return false
        }
        return true
    }

    /** `Relative*` `PathNode` kinds: true when handled. */
    private fun applyRelative(segment: PathNode, sink: PointSink): Boolean {
        when (segment) {
            is PathNode.RelativeMoveTo -> {
                sink.relative(segment.dx, segment.dy)
                sink.startX = sink.curX
                sink.startY = sink.curY
            }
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
            is PathNode.RelativeReflectiveCurveTo -> {
                val reflected = sink.reflectedControl()
                sink.control(reflected.first, reflected.second)
                sink.control(sink.curX + segment.dx1, sink.curY + segment.dy1)
                sink.relative(segment.dx2, segment.dy2)
            }
            is PathNode.RelativeReflectiveQuadTo -> {
                val reflected = sink.reflectedControl()
                sink.control(reflected.first, reflected.second)
                sink.relative(segment.dx, segment.dy)
            }
            is PathNode.RelativeArcTo -> sink.relative(segment.arcStartDx, segment.arcStartDy)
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
                    if (!applyAbsolute(segment, sink) && !applyRelative(segment, sink)) {
                        throw AssertionError("Unhandled PathNode ${segment.javaClass.simpleName}")
                    }
                }
            }
            is VectorGroup -> groupChildren(node).forEach { collectPoints(it, out) }
            else -> Unit
        }
    }

    private fun pointsOf(icon: ImageVector): List<Pair<Float, Float>> =
        mutableListOf<Pair<Float, Float>>().also { collectPoints(icon.root, it) }

    private fun singletonInstance(cls: Class<*>): Any? {
        val field = cls.declaredFields.firstOrNull { it.name == "INSTANCE" } ?: return null
        field.isAccessible = true
        return field.get(null)
    }

    /** Reflectively walks nested [AragentIcons] objects collecting
     *  every `ImageVector` getter (lazy properties compile to
     *  getters, not fields), so new glyphs are covered automatically. */
    private fun collectIcons(
        target: Any?,
        prefix: String,
        out: MutableList<Pair<String, ImageVector>>,
        visited: MutableSet<Class<*>> = mutableSetOf(),
    ) {
        val cls = target!!.javaClass
        if (!visited.add(cls)) return
        for (method in cls.declaredMethods) {
            if (method.name.startsWith("get") &&
                method.parameterCount == 0 &&
                method.returnType == ImageVector::class.java
            ) {
                method.isAccessible = true
                @Suppress("UNCHECKED_CAST")
                out += (prefix + method.name.removePrefix("get")) to
                    (method.invoke(target) as ImageVector)
            }
        }
        for (field in cls.declaredFields) {
            if (field.name == "INSTANCE" || field.type == cls) continue
            if (field.type.name.startsWith(ARAGENT_ICONS_PREFIX) && field.type !in visited) {
                val nested = singletonInstance(field.type)
                if (nested != null) {
                    collectIcons(nested, prefix + field.type.simpleName + ".", out, visited)
                }
            }
        }
    }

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

    @Test
    fun wrapTextDrawsWrappedLineAndLeftArrowhead() {
        val points = pointsOf(AragentIcons.Outlined.WrapText).toSet()
        assertTrue(
            "top line must span 3..21 at y=6",
            (21f to 6f) in points,
        )
        assertTrue(
            "wrapped line returns to x=14 at y=18",
            (14f to 18f) in points,
        )
        assertTrue(
            "arrowhead tip must point left at (14,18)",
            (16f to 16f) in points && (14f to 18f) in points && (16f to 20f) in points,
        )
        assertTrue(
            "bottom line ends at x=10 y=18",
            (10f to 18f) in points,
        )
    }

    @Test
    fun allIconsStayInsideViewport() {
        // Every vertex (endpoints and Bezier control points, including
        // reflective-curve reflections and arc endpoints) of every
        // glyph must lie in the 24x24 viewport. The count floor makes
        // a silently missed nested group fail instead of passing empty.
        val icons = mutableListOf<Pair<String, ImageVector>>()
        collectIcons(AragentIcons, "", icons)
        assertTrue(
            "expected at least $EXPECTED_MIN_ICON_COUNT icons, found ${icons.size}",
            icons.size >= EXPECTED_MIN_ICON_COUNT,
        )
        val failures = mutableListOf<String>()
        for ((name, icon) in icons) {
            if (icon.viewportWidth != VIEWPORT_SIZE || icon.viewportHeight != VIEWPORT_SIZE) {
                failures += "$name viewport ${icon.viewportWidth}x${icon.viewportHeight}"
            }
            val points = pointsOf(icon)
            if (points.isEmpty()) {
                failures += "$name has no path points"
                continue
            }
            val outOfViewport =
                points.filter { (x, y) -> x !in 0f..VIEWPORT_SIZE || y !in 0f..VIEWPORT_SIZE }
            if (outOfViewport.isNotEmpty()) {
                failures += "$name points outside viewport: $outOfViewport"
            }
        }
        assertTrue(failures.joinToString("\n"), failures.isEmpty())
    }
}

/** Qualified prefix of [AragentIcons] nested-object class names. */
private const val ARAGENT_ICONS_PREFIX = "dev.aragent.core.ui.AragentIcons"

/** Viewport edge (in viewport units) every [AragentIcons] glyph uses. */
private const val VIEWPORT_SIZE = 24f

/** Icon count in `AragentIcons.kt` at audit time; raise when adding
 *  glyphs so a missed nested group cannot pass unnoticed. */
private const val EXPECTED_MIN_ICON_COUNT = 80
