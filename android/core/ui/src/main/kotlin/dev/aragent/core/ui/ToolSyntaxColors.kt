package dev.aragent.core.ui

import androidx.compose.material3.ColorScheme
import androidx.compose.runtime.Immutable
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.ui.graphics.Color

/**
 * Brightness ramp for tool-card syntax (OMP hierarchy): title/value/label
 * text brightest, punctuation and meta dim, output muted. Color carries
 * state only (success/error). Provided by [AragentTheme] through
 * [LocalToolSyntaxColors]; there is deliberately no hardcoded default —
 * reading the local without a provider is a programming error. Hosts may
 * override programmatically via `AragentTheme(toolSyntaxColors = …)`;
 * no user settings UI exists for this palette.
 */
@Immutable
data class ToolSyntaxColors(
    val title: Color,
    val value: Color,
    val dim: Color,
    val meta: Color,
    val output: Color,
    val label: Color,
    val gutter: Color,
    val success: Color,
    val error: Color,
) {
    companion object {
        /** Alpha of the plain-output (identifier) role (wave 1.2). */
        private const val OUTPUT_IDENTIFIER_ALPHA = 0.88f

        /** Derives the palette from the active Material scheme + status colors. */
        fun from(
            colorScheme: ColorScheme,
            statusColors: StatusColors,
            dimAlpha: Float = AragentAlpha.alpha60,
        ): ToolSyntaxColors {
            val dim = colorScheme.onSurfaceVariant.copy(alpha = dimAlpha)
            return ToolSyntaxColors(
                title = colorScheme.onSurface,
                value = colorScheme.onSurface,
                dim = dim,
                meta = dim,
                // Wave 1.2: plain output (identifiers) at 88% of the
                // onSurfaceVariant role, keeping the keyword/string/
                // number/comment hierarchy readable in both themes.
                output = colorScheme.onSurfaceVariant.copy(alpha = OUTPUT_IDENTIFIER_ALPHA),
                label = colorScheme.onSurface,
                gutter = dim,
                success = statusColors.success,
                error = colorScheme.error,
            )
        }
    }
}

/** Tool syntax palette for the current [AragentTheme]; no default value. */
val LocalToolSyntaxColors = staticCompositionLocalOf<ToolSyntaxColors> {
    error("ToolSyntaxColors not provided — use AragentTheme or provide LocalToolSyntaxColors")
}
