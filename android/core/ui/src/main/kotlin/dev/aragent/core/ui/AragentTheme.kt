package dev.aragent.core.ui

import android.os.Build
import android.provider.Settings
import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Shapes
import androidx.compose.material3.Typography
import androidx.compose.material3.darkColorScheme
import androidx.compose.material3.dynamicDarkColorScheme
import androidx.compose.material3.dynamicLightColorScheme
import androidx.compose.material3.lightColorScheme
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.Immutable
import androidx.compose.runtime.remember
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.Font
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.LineHeightStyle
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.platform.LocalConfiguration

@Immutable
data class StatusColors(
    val success: Color,
    val successContainer: Color,
    val onSuccessContainer: Color,
    val warning: Color,
    val warningContainer: Color,
    val onWarningContainer: Color,
    val info: Color,
    val infoContainer: Color,
    val onInfoContainer: Color,
    val error: Color,
)

/**
 * Vertical-stripe palette for transcript blocks: thinking rail (active while
 * streaming / idle when settled), action-list rail (active / idle), diff-row
 * stripes, staged edit stripe and the error rail. Defaults mirror the
 * interactive prototype (`docs/Chat Containers Interactive Prototype.html`);
 * future settings can override them via [AragentTheme] or
 * `AgentChatScreen(stripeColors = …)` without touching semantic text/status
 * colours.
 */
@Immutable
data class AragentStripeColors(
    val thinkingActive: Color,
    val thinkingIdle: Color,
    val listActive: Color,
    val listIdle: Color,
    val diffAdded: Color,
    val diffRemoved: Color,
    val staged: Color,
    val errorRail: Color,
    val rail: Color,
)

/**
 * Roles the upstream agent UI carries beyond Material 3: bubble and tool-state
 * surfaces, markdown accents, diff gutters and the status line. Keeping them in
 * one immutable palette is what prevents per-screen `copy(alpha = …)` drift.
 */
@Immutable
data class AragentExtendedColors(
    val selectionBg: Color,
    val toolOutput: Color,
    val dim: Color,
    val muted: Color,
    val disabled: Color,
    val errSurface: Color,
    val thinkingText: Color,
    val mdHeading: Color,
    val mdLink: Color,
    val mdInlineCode: Color,
    val mdCodeBlock: Color,
    val mdCodeBlockBorder: Color,
    val mdQuoteBorder: Color,
    val diffAdded: Color,
    val diffRemoved: Color,
    val diffContext: Color,
    val statusLineBg: Color,
    val statusLineSep: Color,
    val statusLineModel: Color,
    val statusLinePath: Color,
    val statusLineGitClean: Color,
    val statusLineGitDirty: Color,
    val statusLineContext: Color,
    val statusLineSpend: Color,
)

@Suppress("MagicNumber")
private val DarkStatusColors = StatusColors(
    success = Color(0xFF89D281),
    successContainer = Color(0xFF16231A),
    onSuccessContainer = Color(0xFFB6F0AE),
    warning = Color(0xFFE4C00F),
    warningContainer = Color(0xFF2E2708),
    onWarningContainer = Color(0xFFFFE58A),
    info = Color(0xFF8AB4F8),
    infoContainer = Color(0xFF17263C),
    onInfoContainer = Color(0xFFC2DAFF),
    error = Color(0xFFFC3A4B),
)

@Suppress("MagicNumber")
private val LightStatusColors = StatusColors(
    success = Color(0xFF1B7F37),
    successContainer = Color(0xFFDCEFDC),
    onSuccessContainer = Color(0xFF123F12),
    warning = Color(0xFF8A5D00),
    warningContainer = Color(0xFFF7ECC8),
    onWarningContainer = Color(0xFF3A2A00),
    info = Color(0xFF34618C),
    infoContainer = Color(0xFFDCE8F6),
    onInfoContainer = Color(0xFF0C2A45),
    error = Color(0xFFCF222E),
)

// Graphite derives from the dark semantic palette; only the container tones
// are tuned to sit on the #0D0F14 canvas (semantic accents share the plan
// values: #89D281 / #E4C00F / #8AB4F8 / #FC3A4B).
@Suppress("MagicNumber")
private val GraphiteStatusColors = DarkStatusColors.copy(
    successContainer = Color(0xFF142118),
    warningContainer = Color(0xFF2A2408),
    infoContainer = Color(0xFF15233A),
)

@Suppress("MagicNumber")
private val DarkStripeColors = AragentStripeColors(
    thinkingActive = Color(0xFFF5F5F5),
    thinkingIdle = Color(0xFF3A3A3A),
    listActive = Color(0xFFF5F5F5),
    listIdle = Color(0xFF3A3A3A),
    diffAdded = Color(0xFF89D281),
    diffRemoved = Color(0xFFFC3A4B),
    staged = Color(0xFFE4C00F),
    errorRail = Color(0xFFFC3A4B),
    rail = Color(0xFF2E2E2E),
)

@Suppress("MagicNumber")
private val LightStripeColors = AragentStripeColors(
    thinkingActive = Color(0xFF0A0A0A),
    thinkingIdle = Color(0xFFC5C5C5),
    listActive = Color(0xFF0A0A0A),
    listIdle = Color(0xFFC5C5C5),
    diffAdded = Color(0xFF2E7D32),
    diffRemoved = Color(0xFFB3261E),
    staged = Color(0xFF8A6500),
    errorRail = Color(0xFFB3261E),
    rail = Color(0xFFC8C8C8),
)

@Suppress("MagicNumber")
private val GraphiteStripeColors = DarkStripeColors.copy(
    thinkingActive = Color(0xFFF2F2F2),
    thinkingIdle = Color(0xFF454545),
    listActive = Color(0xFFF2F2F2),
    listIdle = Color(0xFF454545),
    rail = Color(0xFF2A303D),
)

@Suppress("MagicNumber")
private val DarkExtended = AragentExtendedColors(
    selectionBg = Color(0xFF171717),
    toolOutput = Color(0xFFF5F5F5),
    dim = Color(0xFF737373),
    muted = Color(0xFF6E6E6E),
    disabled = Color(0xFF4A4A4A),
    errSurface = Color(0xFF1A0E10),
    thinkingText = Color(0xFFA3A3A3),
    // Package 9 (owner): chat markdown/statusLine monochrome — heading,
    // link, inline code and status accents share the primary text ramp.
    mdHeading = Color(0xFFF5F5F5),
    mdLink = Color(0xFFF5F5F5),
    mdInlineCode = Color(0xFFF5F5F5),
    mdCodeBlock = Color(0xFFF5F5F5),
    mdCodeBlockBorder = Color(0xFF2E2E2E),
    mdQuoteBorder = Color(0xFF2E2E2E),
    diffAdded = Color(0xFF89D281),
    diffRemoved = Color(0xFFFC3A4B),
    diffContext = Color(0xFF8A8A8A),
    statusLineBg = Color(0xFF121212),
    statusLineSep = Color(0xFF8A8A8A),
    statusLineModel = Color(0xFFF5F5F5),
    statusLinePath = Color(0xFFB3B3B3),
    statusLineGitClean = Color(0xFF89D281),
    statusLineGitDirty = Color(0xFFE4C00F),
    statusLineContext = Color(0xFFB3B3B3),
    statusLineSpend = Color(0xFFB3B3B3),
)

@Suppress("MagicNumber")
private val LightExtended = AragentExtendedColors(
    selectionBg = Color(0xFFDDE4EA),
    toolOutput = Color(0xFF0A0A0A),
    dim = Color(0xFF767676),
    muted = Color(0xFF767676),
    disabled = Color(0xFFB5B5B5),
    errSurface = Color(0xFFFDF0F1),
    thinkingText = Color(0xFF5A5F66),
    mdHeading = Color(0xFF0A0A0A),
    mdLink = Color(0xFF0A0A0A),
    mdInlineCode = Color(0xFF0A0A0A),
    mdCodeBlock = Color(0xFF0A0A0A),
    mdCodeBlockBorder = Color(0xFFB0B0B0),
    mdQuoteBorder = Color(0xFFB0B0B0),
    diffAdded = Color(0xFF3F6B3F),
    diffRemoved = Color(0xFF8C3B3B),
    diffContext = Color(0xFF5F6673),
    statusLineBg = Color(0xFFE0E0E0),
    statusLineSep = Color(0xFF808080),
    statusLineModel = Color(0xFF0A0A0A),
    statusLinePath = Color(0xFF4A5059),
    statusLineGitClean = Color(0xFF005F00),
    statusLineGitDirty = Color(0xFF9A5B00),
    statusLineContext = Color(0xFF4A5059),
    statusLineSpend = Color(0xFF4A5059),
)

// Graphite shares the dark text ramp; only the surfaces tied directly to the
// canvas and block striping move to the #0D0F14 ladder (#111318 blocks,
// #1E222B/#2A303D hairlines, #151E2E user landmark).
@Suppress("MagicNumber")
private val GraphiteExtended = DarkExtended.copy(
    muted = Color(0xFF737373),
    disabled = Color(0xFF525252),
    errSurface = Color(0xFF211316),
    selectionBg = Color(0xFF142236),
    mdCodeBlockBorder = Color(0xFF2A303D),
    mdQuoteBorder = Color(0xFF2A303D),
    statusLineBg = Color(0xFF0F1116),
)

val LocalStatusColors = staticCompositionLocalOf { DarkStatusColors }
val LocalAragentColors = staticCompositionLocalOf { DarkExtended }
val LocalAragentStripeColors = staticCompositionLocalOf { DarkStripeColors }

/**
 * System Reduce Motion flag (`Settings.Global.ANIMATOR_DURATION_SCALE == 0f`).
 * Public so `:core:chat-ui` surfaces share the same motion gate; any read
 * failure falls back to motion enabled (`false`).
 */
@Composable
fun rememberReduceMotion(): Boolean {
    val context = LocalContext.current
    return remember(context) {
        try {
            Settings.Global.getFloat(
                context.contentResolver,
                Settings.Global.ANIMATOR_DURATION_SCALE,
                1f,
            ) == 0f
        } catch (_: Exception) {
            false
        }
    }
}

/** Named alpha steps for token colours; replaces ad-hoc `copy(alpha = …)` literals. */
object AragentAlpha {
    const val alpha45 = 0.45f
    const val alpha50 = 0.5f
    const val alpha55 = 0.55f
    const val alpha60 = 0.6f
    const val alpha75 = 0.75f
}

/** Bundled Inter family (SIL OFL 1.1): regular, true italic and semibold. */
private val InterFontFamily = FontFamily(
    Font(R.font.inter_regular, FontWeight.Normal, FontStyle.Normal),
    Font(R.font.inter_italic, FontWeight.Normal, FontStyle.Italic),
    Font(R.font.inter_semibold, FontWeight.SemiBold, FontStyle.Normal),
)

/** Bundled JetBrains Mono family (SIL OFL 1.1): regular + medium. */
private val JetBrainsMonoFontFamily = FontFamily(
    Font(R.font.jetbrains_mono_regular, FontWeight.Normal, FontStyle.Normal),
    Font(R.font.jetbrains_mono_medium, FontWeight.Medium, FontStyle.Normal),
)

/** Monospace styles for terminal surfaces, tool output and code cells. */
object AragentMono {
    val body = TextStyle(
        fontFamily = JetBrainsMonoFontFamily,
        fontSize = 14.sp,
        lineHeight = 20.sp,
    )
    val label = TextStyle(
        fontFamily = JetBrainsMonoFontFamily,
        fontSize = 12.sp,
        lineHeight = 16.5.sp,
        fontWeight = FontWeight.Medium,
    )
    val title = TextStyle(
        fontFamily = JetBrainsMonoFontFamily,
        fontSize = 14.sp,
        lineHeight = 20.sp,
        fontWeight = FontWeight.SemiBold,
    )

    /** [body] with its (Normal) weight compensated for the system
     *  bold-font adjustment; the raw [body] style declares no weight and
     *  would otherwise render over-bold on Android 12+. */
    @Composable
    fun bodyStyle(): TextStyle = body.copy(
        fontWeight = normalizedFontWeight(FontWeight.Normal, systemFontWeightAdjustment()),
    )

    /** [label] with its Medium weight compensated (see [bodyStyle]). */
    @Composable
    fun labelStyle(): TextStyle = label.copy(
        fontWeight = normalizedFontWeight(FontWeight.Medium, systemFontWeightAdjustment()),
    )

    /** [title] with its SemiBold weight compensated (see [bodyStyle]). */
    @Composable
    fun titleStyle(): TextStyle = title.copy(
        fontWeight = normalizedFontWeight(FontWeight.SemiBold, systemFontWeightAdjustment()),
    )
}

/**
 * Tabular lining figures (feature `tnum`) for counters, timers and
 * metric rows: `MaterialTheme.typography.labelSmall.tnum` keeps every
 * metric of the base style and only swaps in equal-width digits, so
 * ticking values do not jitter. Sole definition of the literal.
 */
val TextStyle.tnum: TextStyle
    get() = copy(fontFeatureSettings = "tnum")

/**
 * Compensates a declared [base] weight for the system bold-font adjustment
 * (Android 12+ slider): the platform adds the adjustment to every requested
 * weight before face selection, so declaring `base - adjustment` renders the
 * intended face while keeping relative contrast between styles (e.g. at
 * adjustment 300, Normal(400) declares 100 and SemiBold(600) declares 300;
 * rendered, they are 400 vs 600 again instead of collapsing towards the
 * boldest available faces). Clamped to the 100..900 face range so extreme
 * adjustments stay inside the valid [FontWeight] range (1..1000) and never
 * invert the hierarchy. Adjustment 0 returns [base] unchanged.
 */
fun normalizedFontWeight(base: FontWeight, adjustment: Int): FontWeight {
    if (adjustment == 0) return base
    return FontWeight((base.weight - adjustment).coerceIn(100, 900))
}

/**
 * The user's system font-weight adjustment (0..300 typically), or 0 below
 * Android 12 / when the preference is undefined. `Density` exposes no public
 * `fontWeightAdjustment` property in Compose UI (verified against
 * androidx-main and the project's BOM 2026.12.00); the public source is
 * [android.content.res.Configuration.fontWeightAdjustment] (API 31+).
 */
@Composable
fun systemFontWeightAdjustment(): Int {
    if (Build.VERSION.SDK_INT < Build.VERSION_CODES.S) return 0
    val adjustment = LocalConfiguration.current.fontWeightAdjustment
    return if (adjustment == android.content.res.Configuration.FONT_WEIGHT_ADJUSTMENT_UNDEFINED) {
        0
    } else {
        adjustment
    }
}

/**
 * Per-line line-height measurement: with the Compose default `Fixed` mode
 * every line in a paragraph reuses the first line's font metrics, so a
 * wrapped line that picks up a taller span (inline monospace code, mixed
 * scripts, emoji) clips into the inter-line gap and line spacing jumps as
 * streaming reflows. `PerLine` measures each line independently; `Trim.None`
 * keeps first/last line padding stable. Available since Compose 1.13
 * (BOM 2026.12.00).
 */
private val StableLineHeightStyle = LineHeightStyle(
    alignment = LineHeightStyle.Alignment.Proportional,
    trim = LineHeightStyle.Trim.None,
    mode = LineHeightStyle.Mode.PerLine,
)

/** [Typography] with every style's weight passed through [normalizedFontWeight]
 *  and per-line line-height metrics applied. */
private fun Typography.withNormalizedFontWeights(adjustment: Int): Typography {
    fun TextStyle.normalized() = copy(
        fontWeight = normalizedFontWeight(fontWeight ?: FontWeight.Normal, adjustment),
        lineHeightStyle = StableLineHeightStyle,
    )
    // Ordinary prose always declares Normal weight (user QA: prose
    // must not render bold/heavy); only the line-height fix applies.
    // Headings/labels keep the adjustment compensation above.
    fun TextStyle.prose() = copy(
        fontWeight = FontWeight.Normal,
        lineHeightStyle = StableLineHeightStyle,
    )
    return Typography(
        displayLarge = displayLarge.normalized(),
        displayMedium = displayMedium.normalized(),
        displaySmall = displaySmall.normalized(),
        headlineLarge = headlineLarge.normalized(),
        headlineMedium = headlineMedium.normalized(),
        headlineSmall = headlineSmall.normalized(),
        titleLarge = titleLarge.normalized(),
        titleMedium = titleMedium.normalized(),
        titleSmall = titleSmall.normalized(),
        bodyLarge = bodyLarge.prose(),
        bodyMedium = bodyMedium.prose(),
        bodySmall = bodySmall.prose(),
        labelLarge = labelLarge.normalized(),
        labelMedium = labelMedium.normalized(),
        labelSmall = labelSmall.normalized(),
    )
}

/**
 * Static brand schemes reproduce the upstream agent palette; "dynamic" opts into
 * wallpaper colours on Android 12+ instead of replacing the brand by default.
 */
@Suppress("MagicNumber")
private val BrandDarkColors = darkColorScheme(
    // AMOLED canvas (#000000) over the mockup tonal ladder (L0..L4):
    // L1 #0E0E11 -> surfaceContainerLowest, L2 #17171C -> surfaceContainerLow,
    // L2+ surfaceContainer, L3 #212128 -> surfaceContainerHigh (content
    // blocks), L4 #2C2C36 -> surfaceContainerHighest (sheets/composer).
    // Hairlines come from white-alpha dividers in the mockup; opaque
    // equivalents are outlineVariant #24242E (content) / outline #343442
    // (interactive). Primary/secondary/tertiary are neutral blue/slate
    // (no Material default lavender).
    primary = Color(0xFF8AB4F8),
    onPrimary = Color(0xFF061325),
    primaryContainer = Color(0xFF233B5C),
    onPrimaryContainer = Color(0xFFD3E3FD),
    secondary = Color(0xFFA8B3C4),
    onSecondary = Color(0xFF1B2532),
    secondaryContainer = Color(0xFF2A303D),
    onSecondaryContainer = Color(0xFFDCE1EA),
    tertiary = Color(0xFF9AA8BA),
    onTertiary = Color(0xFF15202E),
    tertiaryContainer = Color(0xFF2E3A47),
    onTertiaryContainer = Color(0xFFDCE6F0),
    error = Color(0xFFFC3A4B),
    onError = Color(0xFF2B0508),
    errorContainer = Color(0xFF5C141A),
    onErrorContainer = Color(0xFFFFDAD8),
    background = Color(0xFF000000),
    onBackground = Color(0xFFF5F5F5),
    surface = Color(0xFF000000),
    onSurface = Color(0xFFF5F5F5),
    surfaceVariant = Color(0xFF17171C),
    onSurfaceVariant = Color(0xFFA3A3A3),
    surfaceContainerLowest = Color(0xFF0E0E11),
    surfaceContainerLow = Color(0xFF17171C),
    surfaceContainer = Color(0xFF17171C),
    surfaceContainerHigh = Color(0xFF212128),
    surfaceContainerHighest = Color(0xFF2C2C36),
    outline = Color(0xFF343442),
    outlineVariant = Color(0xFF24242E),
    inverseSurface = Color(0xFFF2F2F2),
    inverseOnSurface = Color(0xFF0B0B0B),
    inversePrimary = Color(0xFF28518A),
    scrim = Color(0xFF000000),
)

// Graphite dark mode (mockup L0..L4): same brand/accent roles as AMOLED;
// canvas #0D0F12, L1 #15171C, L2 #1E2128, L3 #282C35, L4 #343945.
@Suppress("MagicNumber")
private val GraphiteColors = BrandDarkColors.copy(
    background = Color(0xFF0D0F12),
    onBackground = Color(0xFFF2F2F2),
    surface = Color(0xFF0D0F12),
    onSurface = Color(0xFFF2F2F2),
    surfaceVariant = Color(0xFF1E2128),
    onSurfaceVariant = Color(0xFFA6A6A6),
    surfaceContainerLowest = Color(0xFF15171C),
    surfaceContainerLow = Color(0xFF1E2128),
    surfaceContainer = Color(0xFF1E222B),
    surfaceContainerHigh = Color(0xFF282C35),
    surfaceContainerHighest = Color(0xFF343945),
    outline = Color(0xFF454E5E),
    outlineVariant = Color(0xFF303642),
)

// Light scheme (mockup inversion of AMOLED): L1 #F2F2F2, L2 #E8E8E8,
// L3 #DEDEDE, L4 #D3D3D3; primary deepened from dark #8AB4F8 for white
// contrast (mockup grays stay neutral, accent role is the dark primary).
@Suppress("MagicNumber")
private val BrandLightColors = lightColorScheme(
    primary = Color(0xFF3F6262),
    onPrimary = Color(0xFFFFFFFF),
    primaryContainer = Color(0xFFCFE6E2),
    onPrimaryContainer = Color(0xFF0E2B2B),
    secondary = Color(0xFF34618C),
    onSecondary = Color(0xFFFFFFFF),
    secondaryContainer = Color(0xFFDCE8F6),
    onSecondaryContainer = Color(0xFF0C2A45),
    tertiary = Color(0xFF6B4D86),
    onTertiary = Color(0xFFFFFFFF),
    tertiaryContainer = Color(0xFFEDE0F7),
    onTertiaryContainer = Color(0xFF2E1240),
    error = Color(0xFFAA5555),
    onError = Color(0xFFFFFFFF),
    errorContainer = Color(0xFFF7E6E6),
    onErrorContainer = Color(0xFF411010),
    background = Color(0xFFFFFFFF),
    onBackground = Color(0xFF0A0A0A),
    surface = Color(0xFFFFFFFF),
    onSurface = Color(0xFF0A0A0A),
    surfaceVariant = Color(0xFFE8E8E8),
    onSurfaceVariant = Color(0xFF5C5C5C),
    surfaceContainerLowest = Color(0xFFF2F2F2),
    surfaceContainerLow = Color(0xFFE8E8E8),
    surfaceContainer = Color(0xFFF5F5F5),
    surfaceContainerHigh = Color(0xFFDEDEDE),
    surfaceContainerHighest = Color(0xFFD3D3D3),
    outline = Color(0xFFABABAB),
    outlineVariant = Color(0xFFC9C9C9),
    inverseSurface = Color(0xFF2A2D33),
    inverseOnSurface = Color(0xFFF2F2F2),
    inversePrimary = Color(0xFF9ECFC8),
)

private val AragentTypography = Typography(
    titleLarge = TextStyle(
        fontFamily = InterFontFamily,
        fontSize = 22.sp,
        lineHeight = 29.sp,
        fontWeight = FontWeight.SemiBold,
        letterSpacing = (-0.2).sp,
    ),
    titleMedium = TextStyle(
        fontFamily = InterFontFamily,
        fontSize = 18.sp,
        lineHeight = 25.sp,
        fontWeight = FontWeight.SemiBold,
    ),
    titleSmall = TextStyle(
        fontFamily = InterFontFamily,
        fontSize = 16.sp,
        lineHeight = 22.sp,
        fontWeight = FontWeight.SemiBold,
    ),
    bodyLarge = TextStyle(
        fontFamily = InterFontFamily,
        fontSize = 17.sp,
        lineHeight = 24.sp,
        fontWeight = FontWeight.Normal,
    ),
    bodyMedium = TextStyle(
        fontFamily = InterFontFamily,
        fontSize = 16.sp,
        lineHeight = 22.sp,
        fontWeight = FontWeight.Normal,
    ),
    bodySmall = TextStyle(
        fontFamily = InterFontFamily,
        fontSize = 14.sp,
        lineHeight = 19.sp,
        fontWeight = FontWeight.Normal,
    ),
    labelLarge = TextStyle(
        fontFamily = InterFontFamily,
        fontSize = 15.sp,
        lineHeight = 20.sp,
        fontWeight = FontWeight.Medium,
    ),
    labelMedium = TextStyle(
        fontFamily = InterFontFamily,
        fontSize = 14.sp,
        lineHeight = 18.sp,
        fontWeight = FontWeight.Medium,
    ),
    labelSmall = TextStyle(
        fontFamily = InterFontFamily,
        fontSize = 13.sp,
        lineHeight = 17.sp,
        fontWeight = FontWeight.Medium,
    ),
)

private val AragentShapes = Shapes(
    extraSmall = RoundedCornerShape(6.dp),
    small = RoundedCornerShape(14.dp),
    medium = RoundedCornerShape(14.dp),
    large = RoundedCornerShape(20.dp),
    extraLarge = RoundedCornerShape(28.dp),
)

/**
 * Theme modes: `system`, `light`, `dark` (AMOLED) and `graphite` (dark
 * #0D0F14 canvas) use the brand palettes; `dynamic` uses wallpaper colours on
 * Android 12+ and falls back to the brand scheme elsewhere.
 *
 * [toolSyntaxColors] optionally overrides the tool-card syntax palette
 * (see [ToolSyntaxColors]); `null` derives it from the active scheme.
 *
 * Token system (single provider below): this function is the only place
 * that installs the `Local*Tokens`/`Local*Colors` composition locals —
 * [LocalStatusColors], [LocalAragentColors], [LocalAragentStripeColors],
 * [LocalToolSyntaxColors], `LocalAragentSpacingTokens` and
 * `LocalAragentDimensTokens`. Active UI
 * (core/chat-ui, agent-app, router-ui) reads those locals; the plain
 * `AragentSpacingTokens`/`AragentDimensTokens` objects remain only as
 * frozen `:app`/legacy-feature compatibility getters (see Tokens.kt).
 */
@Composable
fun AragentTheme(
    themeMode: String = "system",
    toolSyntaxColors: ToolSyntaxColors? = null,
    stripeColors: AragentStripeColors? = null,
    content: @Composable () -> Unit,
) {
    val graphite = themeMode == "graphite"
    val dark = when (themeMode) {
        "dark", "graphite" -> true
        "light" -> false
        else -> isSystemInDarkTheme()
    }
    val context = LocalContext.current
    val colors = when {
        graphite -> GraphiteColors
        themeMode == "dynamic" && Build.VERSION.SDK_INT >= 31 && dark ->
            dynamicDarkColorScheme(context)
        themeMode == "dynamic" && Build.VERSION.SDK_INT >= 31 ->
            dynamicLightColorScheme(context)
        dark -> BrandDarkColors
        else -> BrandLightColors
    }
    val statusColors = when {
        graphite -> GraphiteStatusColors
        dark -> DarkStatusColors
        else -> LightStatusColors
    }
    val extended = when {
        graphite -> GraphiteExtended
        dark -> DarkExtended
        else -> LightExtended
    }
    val providedStripeColors = stripeColors ?: when {
        graphite -> GraphiteStripeColors
        dark -> DarkStripeColors
        else -> LightStripeColors
    }
    val providedToolSyntaxColors = toolSyntaxColors ?: ToolSyntaxColors.from(colors, statusColors)
    // System bold-font (Android 12+) must not flatten the type scale: theme
    // styles declare adjustment-compensated weights so the platform-added
    // adjustment lands them back on their intended faces (0 = unchanged).
    val typography = AragentTypography.withNormalizedFontWeights(systemFontWeightAdjustment())
    CompositionLocalProvider(
        LocalStatusColors provides statusColors,
        LocalAragentColors provides extended,
        LocalAragentStripeColors provides providedStripeColors,
        LocalToolSyntaxColors provides providedToolSyntaxColors,
        LocalAragentSpacingTokens provides AragentSpacing.Default,
        LocalAragentDimensTokens provides AragentDimens.Default,
    ) {
        MaterialTheme(
            colorScheme = colors,
            typography = typography,
            shapes = AragentShapes,
            content = content,
        )
    }
}
