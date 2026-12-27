package dev.aragent.core.ui

import androidx.compose.runtime.Immutable
import androidx.compose.runtime.compositionLocalOf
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
    /** Icon glyph between [iconSm] and [iconMd] (was spacing-lg-as-size). */
    val iconSmMd: Dp = 16.dp,
    /** Default icon glyph size. */
    val iconMd: Dp = 18.dp,
    /** Large icon glyph (leading tool/status icons). */
    val iconLg: Dp = 24.dp,
    /** Icon glyph between [iconMd] and [iconLg]. */
    val iconMdLg: Dp = 22.dp,
    /** Icon glyph inside a 48dp IconButton (sheet/tool button glyphs). */
    val iconButton: Dp = 20.dp,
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
    /** Cap for scrollable expanded block bodies (code/output/thinking previews). */
    val blockMaxHeight: Dp = 300.dp,
    /** Width of transcript vertical stripe rails (thinking/list, §1.5). */
    val stripeRailWidth: Dp = 4.dp,
    /** Corner radius of the transcript stripe rails ([stripeRailWidth]). */
    val stripeRailCornerRadius: Dp = 2.dp,
    /** Width of the non-transcript pill stripe bar (see `LeftStripe`). */
    val stripePillWidth: Dp = 3.dp,
) {
    companion object {
        val Default = AragentDimens()
    }
}

/** Resolved spacing tokens for the current theme (see `LocalStatusColors`). */
val LocalAragentSpacingTokens = staticCompositionLocalOf { AragentSpacing.Default }

/** Resolved dimens tokens for the current theme. */
val LocalAragentDimensTokens = staticCompositionLocalOf { AragentDimens.Default }

/** Resolved cap for expanded scrollable block bodies; see [ScrollableBlockBody]. */
val LocalBlockMaxHeight = compositionLocalOf { AragentDimens.Default.blockMaxHeight }

/**
 * Legacy global accessors returning the default tokens; kept for legacy
 * modules outside the chat-ui/agent-app unification scope. They are plain
 * (non-composable) getters so legacy call sites keep compiling in any
 * context. New code reads `LocalAragentSpacingTokens.current` /
 * `LocalAragentDimensTokens.current` directly (theme-overridable).
 */
object AragentSpacingTokens {
    val hairline: Dp get() = AragentSpacing.Default.hairline
    val xxs: Dp get() = AragentSpacing.Default.xxs
    val xs: Dp get() = AragentSpacing.Default.xs
    val dense: Dp get() = AragentSpacing.Default.dense
    val sm: Dp get() = AragentSpacing.Default.sm
    val md: Dp get() = AragentSpacing.Default.md
    val lg: Dp get() = AragentSpacing.Default.lg
    val xl: Dp get() = AragentSpacing.Default.xl
    val xxl: Dp get() = AragentSpacing.Default.xxl
}

/** Legacy global accessor; see [AragentSpacingTokens]. */
object AragentDimensTokens {
    val touchTarget: Dp get() = AragentDimens.Default.touchTarget
    val iconSm: Dp get() = AragentDimens.Default.iconSm
    val iconSmMd: Dp get() = AragentDimens.Default.iconSmMd
    val iconMd: Dp get() = AragentDimens.Default.iconMd
    val iconMdLg: Dp get() = AragentDimens.Default.iconMdLg
    val iconLg: Dp get() = AragentDimens.Default.iconLg
    val iconButton: Dp get() = AragentDimens.Default.iconButton
    val thinkingMaxHeight: Dp get() = AragentDimens.Default.thinkingMaxHeight
    val row: Dp get() = AragentDimens.Default.row
    val chip: Dp get() = AragentDimens.Default.chip
    val rail: Dp get() = AragentDimens.Default.rail
    val readingWidth: Dp get() = AragentDimens.Default.readingWidth
    val mediumBreakpoint: Dp get() = AragentDimens.Default.mediumBreakpoint
    val expandedBreakpoint: Dp get() = AragentDimens.Default.expandedBreakpoint
    val blockMaxHeight: Dp get() = AragentDimens.Default.blockMaxHeight
    val stripeRailWidth: Dp get() = AragentDimens.Default.stripeRailWidth
    val stripeRailCornerRadius: Dp get() = AragentDimens.Default.stripeRailCornerRadius
    val stripePillWidth: Dp get() = AragentDimens.Default.stripePillWidth
}
