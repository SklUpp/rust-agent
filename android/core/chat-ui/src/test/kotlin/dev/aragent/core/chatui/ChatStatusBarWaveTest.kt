package dev.aragent.core.chatui

import org.junit.Assert.assertEquals
import org.junit.Test

class ChatStatusBarWaveTest {

    @Test
    fun collapsedDotsMergeToCenterWithDimmedCenterAlpha() {
        val dots = statusWaveDots(collapse = 1f, phase = 0f)

        assertEquals(3, dots.size)
        dots.forEach { dot ->
            assertEquals(0f, dot.xSteps, 0.0001f)
            assertEquals(1f, dot.scale, 0.0001f)
        }
        assertEquals(0f, dots[0].alpha, 0.0001f)
        assertEquals(0.45f, dots[1].alpha, 0.0001f)
        assertEquals(0f, dots[2].alpha, 0.0001f)
    }

    @Test
    fun expandedDotsRestAtStepOffsetsWithFullAlpha() {
        val dots = statusWaveDots(collapse = 0f, phase = 0f)

        assertEquals(-1f, dots[0].xSteps, 0.0001f)
        assertEquals(0f, dots[1].xSteps, 0.0001f)
        assertEquals(1f, dots[2].xSteps, 0.0001f)
        dots.forEach { dot -> assertEquals(1f, dot.alpha, 0.0001f) }
    }

    @Test
    fun midCollapseCenterDotLiftsToTriangleApex() {
        val dots = statusWaveDots(collapse = 0.5f, phase = 0f)

        // Center dot: wave term sin(0)=0, apex lift 2*sin(pi*0.5)=2 amplitudes up.
        assertEquals(-2f, dots[1].yAmplitude, 0.0001f)
        assertEquals(0.725f, dots[1].alpha, 0.0001f)
    }

    @Test
    fun collapseIsClampedToUnitRange() {
        assertEquals(
            statusWaveDots(collapse = 1f, phase = 0.3f),
            statusWaveDots(collapse = 2f, phase = 0.3f),
        )
        assertEquals(
            statusWaveDots(collapse = 0f, phase = 0.3f),
            statusWaveDots(collapse = -1f, phase = 0.3f),
        )
    }
}
