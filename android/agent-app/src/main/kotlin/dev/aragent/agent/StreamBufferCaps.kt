package dev.aragent.agent

/*
 * Streamed-buffer tail caps extracted from ChatStateReducer.kt
 * (detekt TooManyFunctions): pure helpers for tool partial-output
 * and arguments-preview accumulation. Semantics match the original
 * capTail concatenation, including the exact-cap boundary and the
 * lone-surrogate cut.
 */

/** First code unit of the UTF-16 low-surrogate range. */
private const val LOW_SURROGATE_MIN = 0xDC00

/** Last code unit of the UTF-16 low-surrogate range. */
private const val LOW_SURROGATE_MAX = 0xDFFF

private fun startsWithLowSurrogate(text: String): Boolean =
    text.isNotEmpty() && text[0].code in LOW_SURROGATE_MIN..LOW_SURROGATE_MAX

/** Tail-cap for streamed preview buffers: keeps at most [max]
 *  chars, dropping a leading lone surrogate left by the cut. */
internal fun capTail(text: String, max: Int): String {
    val result = if (text.length <= max) {
        text
    } else {
        val tail = text.takeLast(max)
        if (startsWithLowSurrogate(tail)) tail.substring(1) else tail
    }
    return result
}

/**
 * Appends without first materializing `current + addition` when the
 * combined length exceeds [max]: only the retained tail and the
 * overflowing suffix participate in slicing.
 */
internal fun capTailAppend(current: String, addition: String, max: Int): String {
    val result = if (addition.isEmpty() || current.length.toLong() + addition.length.toLong() > max) {
        if (addition.isEmpty()) {
            capTail(current, max)
        } else {
            val moved = if (addition.length >= max) {
                addition.takeLast(max)
            } else {
                val keep = max - addition.length
                current.takeLast(keep) + addition
            }
            if (startsWithLowSurrogate(moved)) moved.substring(1) else moved
        }
    } else {
        current + addition
    }
    return result
}

/** Three-way variant for seeded pending fragments. */
internal fun capTailAppend3(first: String, second: String, third: String, max: Int): String =
    capTailAppend(capTailAppend(first, second, max), third, max)
