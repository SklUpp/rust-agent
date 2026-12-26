package dev.aragent.core.ui

import androidx.compose.ui.text.font.FontWeight
import org.junit.Assert.assertEquals
import org.junit.Assert.assertSame
import org.junit.Test

class FontWeightAdjustmentTest {

    @Test
    fun zeroAdjustmentLeavesWeightUnchanged() {
        assertSame(FontWeight.Normal, normalizedFontWeight(FontWeight.Normal, adjustment = 0))
        assertSame(FontWeight.SemiBold, normalizedFontWeight(FontWeight.SemiBold, adjustment = 0))
        assertSame(FontWeight.Bold, normalizedFontWeight(FontWeight.Bold, adjustment = 0))
    }

    @Test
    fun adjustment300SubtractsFromDeclaredWeight() {
        // Declared + platform adjustment lands back on the intended face:
        // Normal declares 100 (renders 400), SemiBold declares 300 (renders 600).
        assertEquals(FontWeight.W100, normalizedFontWeight(FontWeight.Normal, adjustment = 300))
        assertEquals(FontWeight.W300, normalizedFontWeight(FontWeight.SemiBold, adjustment = 300))
        assertEquals(FontWeight.W400, normalizedFontWeight(FontWeight.Bold, adjustment = 300))
    }

    @Test
    fun relativeContrastPreservedAfterAdjustment() {
        val normal = normalizedFontWeight(FontWeight.Normal, adjustment = 300).weight
        val semiBold = normalizedFontWeight(FontWeight.SemiBold, adjustment = 300).weight
        val bold = normalizedFontWeight(FontWeight.Bold, adjustment = 300).weight
        assertEquals(FontWeight.SemiBold.weight - FontWeight.Normal.weight, semiBold - normal)
        assertEquals(FontWeight.Bold.weight - FontWeight.SemiBold.weight, bold - semiBold)
    }

    @Test
    fun clampedAtFaceRangeFloorAndCeiling() {
        // Floor 100: Thin cannot go below the lightest face.
        assertEquals(FontWeight.W100, normalizedFontWeight(FontWeight.Thin, adjustment = 300))
        assertEquals(FontWeight.W100, normalizedFontWeight(FontWeight.Normal, adjustment = 1_000))
        // Ceiling 900 on negative adjustments (system lighter-font preference).
        assertEquals(FontWeight.W900, normalizedFontWeight(FontWeight.Black, adjustment = -300))
        assertEquals(FontWeight.W500, normalizedFontWeight(FontWeight.Normal, adjustment = -100))
    }
}
