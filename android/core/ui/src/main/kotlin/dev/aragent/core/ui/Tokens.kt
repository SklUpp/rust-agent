package dev.aragent.core.ui

import androidx.compose.runtime.Immutable
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp

/**
 * Shared spacing scale: a 4 dp grid with 2 dp for icon/text optical pairs.
 * Screens must compose these values instead of literal dp so density and
 * large-screen tuning stay in one place.
 */
@Immutable
data class AragentSpacing(
    val hairline: Dp = 1.dp,
    val xxs: Dp = 2.dp,
    val xs: Dp = 4.dp,
    val sm: Dp = 8.dp,
    val md: Dp = 12.dp,
    val lg: Dp = 16.dp,
    val xl: Dp = 24.dp,
    val xxl: Dp = 32.dp,
) {
    companion object {
        val Default = AragentSpacing()
    }
}

/**
 * Sizing tokens for the recurring chat/agent density decisions.
 */
@Immutable
data class AragentDimens(
    /** Material minimum touch target; every interactive leaf must reach it. */
    val touchTarget: Dp = 48.dp,
    /** Comfortable row height for settings/list entries. */
    val row: Dp = 56.dp,
    /** Compact chip height that still keeps a 48 dp touch area around it. */
    val chip: Dp = 32.dp,
    /** Width of the navigation rail once the shell becomes two-pane. */
    val rail: Dp = 84.dp,
    /** Preferred reading width for transcripts on expanded screens. */
    val readingWidth: Dp = 760.dp,
    /** Pane scaffold threshold matching Material's compact/medium split. */
    val mediumBreakpoint: Dp = 600.dp,
    val expandedBreakpoint: Dp = 840.dp,
) {
    companion object {
        val Default = AragentDimens()
    }
}

/** Resolved design tokens for the current theme. */
val AragentSpacingTokens: AragentSpacing
    get() = AragentSpacing.Default

val AragentDimensTokens: AragentDimens
    get() = AragentDimens.Default
