package dev.aragent.core.ui

import androidx.compose.runtime.Composable
import androidx.compose.runtime.Immutable
import androidx.compose.runtime.staticCompositionLocalOf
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
    val dense: Dp = 6.dp,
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
    /** Small icon glyph (inline placeholders, dense card icons). */
    val iconSm: Dp = 14.dp,
    /** Default icon glyph size. */
    val iconMd: Dp = 18.dp,
    /** Large icon glyph (leading tool/status icons). */
    val iconLg: Dp = 24.dp,
    /** Expanded thinking preview cap (was a file-local constant in chat-ui). */
    val thinkingMaxHeight: Dp = 280.dp,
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

/** Resolved spacing tokens for the current theme (see `LocalStatusColors`). */
val LocalAragentSpacingTokens = staticCompositionLocalOf { AragentSpacing.Default }

/** Resolved dimens tokens for the current theme. */
val LocalAragentDimensTokens = staticCompositionLocalOf { AragentDimens.Default }

/**
 * Legacy global accessor delegating to [LocalAragentSpacingTokens]; kept for
 * callers outside the chat-ui/agent-app unification scope. New code reads
 * `LocalAragentSpacingTokens.current` directly.
 */
object AragentSpacingTokens {
    val hairline: Dp @Composable get() = LocalAragentSpacingTokens.current.hairline
    val xxs: Dp @Composable get() = LocalAragentSpacingTokens.current.xxs
    val xs: Dp @Composable get() = LocalAragentSpacingTokens.current.xs
    val dense: Dp @Composable get() = LocalAragentSpacingTokens.current.dense
    val sm: Dp @Composable get() = LocalAragentSpacingTokens.current.sm
    val md: Dp @Composable get() = LocalAragentSpacingTokens.current.md
    val lg: Dp @Composable get() = LocalAragentSpacingTokens.current.lg
    val xl: Dp @Composable get() = LocalAragentSpacingTokens.current.xl
    val xxl: Dp @Composable get() = LocalAragentSpacingTokens.current.xxl
}

/** Legacy global accessor delegating to [LocalAragentDimensTokens]; see [AragentSpacingTokens]. */
object AragentDimensTokens {
    val touchTarget: Dp @Composable get() = LocalAragentDimensTokens.current.touchTarget
    val iconSm: Dp @Composable get() = LocalAragentDimensTokens.current.iconSm
    val iconMd: Dp @Composable get() = LocalAragentDimensTokens.current.iconMd
    val iconLg: Dp @Composable get() = LocalAragentDimensTokens.current.iconLg
    val thinkingMaxHeight: Dp @Composable get() = LocalAragentDimensTokens.current.thinkingMaxHeight
    val row: Dp @Composable get() = LocalAragentDimensTokens.current.row
    val chip: Dp @Composable get() = LocalAragentDimensTokens.current.chip
    val rail: Dp @Composable get() = LocalAragentDimensTokens.current.rail
    val readingWidth: Dp @Composable get() = LocalAragentDimensTokens.current.readingWidth
    val mediumBreakpoint: Dp @Composable get() = LocalAragentDimensTokens.current.mediumBreakpoint
    val expandedBreakpoint: Dp @Composable get() = LocalAragentDimensTokens.current.expandedBreakpoint
}
