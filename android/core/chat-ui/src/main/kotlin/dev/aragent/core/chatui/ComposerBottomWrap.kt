package dev.aragent.core.chatui

import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.ParagraphStyle
import androidx.compose.ui.text.TextLayoutResult
import androidx.compose.ui.text.TextMeasurer
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.input.OffsetMapping
import androidx.compose.ui.text.input.TransformedText
import androidx.compose.ui.text.input.VisualTransformation
import androidx.compose.ui.text.style.TextIndent
import androidx.compose.ui.unit.Constraints
import androidx.compose.ui.unit.TextUnit

private const val WRAP_SLACK = 8
private const val LINE_BOUNDARY_EPSILON = 0.001f

/** Geometry of the composer's overlaid bottom controls, in pixels/sp. */
internal data class ComposerWrapMetrics(
    val narrowWidthPx: Int,
    val minFieldHeightPx: Int,
    val maxFieldHeightPx: Int,
    val controlsHeightPx: Int,
    val leftIndent: TextUnit,
)

/**
 * Wraps the composer draft so only the lines intersecting the bottom
 * control strip stay between the attach/send buttons, while lines above
 * keep the full field width. The original draft is preserved; only
 * visual newlines and first-line paragraph indents are added.
 */
internal fun composerExpandedWrap(
    originalText: String,
    fullLayout: TextLayoutResult,
    textMeasurer: TextMeasurer,
    style: TextStyle,
    metrics: ComposerWrapMetrics,
): VisualTransformation {
    if (originalText.isEmpty() || metrics.narrowWidthPx <= 0 || fullLayout.lineCount <= 0) {
        return VisualTransformation.None
    }
    val firstNarrowLine = firstNarrowLineIndex(fullLayout, metrics)
    val suffixStart = if (firstNarrowLine < fullLayout.lineCount) {
        fullLayout.getLineStart(firstNarrowLine).coerceIn(0, originalText.length)
    } else {
        originalText.length
    }
    val result = if (firstNarrowLine < fullLayout.lineCount && suffixStart < originalText.length) {
        WrapBuilder(originalText, textMeasurer, style, metrics, suffixStart).build()
    } else {
        null
    }
    return result?.let { ComposerVisualTransformation(originalText, it) } ?: VisualTransformation.None
}

/** First full-width visual line that intersects the bottom control strip. */
private fun firstNarrowLineIndex(
    fullLayout: TextLayoutResult,
    metrics: ComposerWrapMetrics,
): Int {
    val lineHeight = (fullLayout.getLineBottom(0) - fullLayout.getLineTop(0)).coerceAtLeast(1f)
    val maxHeight = metrics.maxFieldHeightPx.coerceAtLeast(1)
    val minHeight = metrics.minFieldHeightPx.coerceIn(0, maxHeight)
    val viewportHeight = fullLayout.size.height.coerceIn(minHeight, maxHeight)
    val controlsTop = (viewportHeight - metrics.controlsHeightPx).coerceAtLeast(0)
    // Small epsilon keeps an exact line boundary (controlsTop == n*lineHeight)
    // from rounding down to the previous full-width line.
    return kotlin.math.floor(controlsTop / lineHeight + LINE_BOUNDARY_EPSILON)
        .toInt()
        .coerceAtLeast(0)
}

private class WrapResult(
    val text: AnnotatedString,
    val originalToTransformed: IntArray,
    val transformedToOriginal: IntArray,
)

private class WrapBuilder(
    private val original: String,
    private val textMeasurer: TextMeasurer,
    private val style: TextStyle,
    private val metrics: ComposerWrapMetrics,
    private val suffixStart: Int,
) {
    private val output = StringBuilder(original.length + WRAP_SLACK)
    private val insertedBreaks = ArrayList<Int>()
    private val breakByTransformed = HashMap<Int, Int>()
    private val indentSpans = ArrayList<IntRange>()

    fun build(): WrapResult {
        output.append(original.substring(0, suffixStart))
        if (suffixStart > 0) insertBreak(suffixStart)
        appendSuffix()
        val paragraphStyle = ParagraphStyle(textIndent = TextIndent(firstLine = metrics.leftIndent))
        val annotated = buildAnnotatedString {
            append(output.toString())
            indentSpans.forEach { span ->
                val end = (span.last + 1).coerceAtMost(length)
                if (span.first < end) addStyle(paragraphStyle, span.first, end)
            }
        }
        val originalMap = buildOriginalMap()
        return WrapResult(annotated, originalMap, buildTransformedMap(originalMap))
    }

    private fun insertBreak(originalOffset: Int) {
        if (output.isNotEmpty() && output.last() != '\n') {
            breakByTransformed[output.length] = originalOffset
            insertedBreaks.add(originalOffset)
            output.append('\n')
        }
    }

    private fun appendSuffix() {
        var paragraphStart = suffixStart
        while (paragraphStart < original.length) {
            val newline = original.indexOf('\n', paragraphStart)
            val paragraphEnd = if (newline < 0) original.length else newline
            appendParagraph(original.substring(paragraphStart, paragraphEnd), paragraphStart)
            if (newline < 0) break
            output.append('\n')
            paragraphStart = newline + 1
        }
    }

    private fun appendParagraph(paragraph: String, absoluteStart: Int) {
        if (paragraph.isEmpty()) return
        val measured = textMeasurer.measure(
            text = AnnotatedString(paragraph),
            style = style,
            softWrap = true,
            constraints = Constraints(maxWidth = metrics.narrowWidthPx),
        )
        var lineStart = 0
        for (index in 0 until measured.lineCount) {
            val lineEnd = if (index == measured.lineCount - 1) {
                paragraph.length
            } else {
                measured.getLineStart(index + 1).coerceIn(lineStart, paragraph.length)
            }
            val piece = paragraph.substring(lineStart, lineEnd)
            if (piece.isNotEmpty()) {
                val spanStart = output.length
                output.append(piece)
                indentSpans.add(spanStart..(output.length - 1))
            }
            if (index < measured.lineCount - 1) {
                insertBreak(absoluteStart + lineEnd)
            }
            lineStart = lineEnd
        }
    }

    private fun buildOriginalMap(): IntArray {
        val breaks = insertedBreaks.sorted()
        val map = IntArray(original.length + 1)
        var breakIndex = 0
        for (offset in 0..original.length) {
            while (breakIndex < breaks.size && breaks[breakIndex] <= offset) breakIndex++
            map[offset] = offset + breakIndex
        }
        return map
    }

    private fun buildTransformedMap(originalToTransformed: IntArray): IntArray {
        val transformedLength = output.length
        val map = IntArray(transformedLength + 1)
        var originalIndex = 0
        for (transformedOffset in 0..transformedLength) {
            val insertedAt = breakByTransformed[transformedOffset]
            if (insertedAt != null) {
                map[transformedOffset] = insertedAt.coerceIn(0, original.length)
            } else {
                while (
                    originalIndex < original.length &&
                    originalToTransformed[originalIndex] < transformedOffset
                ) {
                    originalIndex++
                }
                map[transformedOffset] = when {
                    originalIndex <= original.length &&
                        originalToTransformed[originalIndex] == transformedOffset -> originalIndex
                    originalIndex > 0 -> originalIndex - 1
                    else -> 0
                }
            }
        }
        return map
    }
}

private class ComposerVisualTransformation(
    private val original: String,
    private val result: WrapResult,
) : VisualTransformation {
    private val mapping = object : OffsetMapping {
        override fun originalToTransformed(offset: Int): Int =
            result.originalToTransformed[offset.coerceIn(0, result.originalToTransformed.lastIndex)]

        override fun transformedToOriginal(offset: Int): Int =
            result.transformedToOriginal[offset.coerceIn(0, result.transformedToOriginal.lastIndex)]
    }

    override fun filter(text: AnnotatedString): TransformedText =
        if (text.text == original) {
            TransformedText(result.text, mapping)
        } else {
            TransformedText(text, OffsetMapping.Identity)
        }
}
