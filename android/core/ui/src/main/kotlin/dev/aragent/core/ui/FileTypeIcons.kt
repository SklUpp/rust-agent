package dev.aragent.core.ui

import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.graphics.vector.PathBuilder
import androidx.compose.ui.graphics.vector.path
import androidx.compose.ui.unit.dp

/** Side of the 24x24 icon viewport in dp and viewport units. */
private const val VIEWPORT_DIMENSION = 24f

/** Multiplier that centers a span on the viewport center. */
private const val HALF = 0.5f

/** Center of the 24x24 viewport on both axes. */
private const val CENTER = 12f

/** Left edge of the sheet in viewport units. */
private const val SHEET_LEFT = 5f

/** Top edge of the sheet in viewport units. */
private const val SHEET_TOP = 3f

/** Right edge of the sheet in viewport units. */
private const val SHEET_RIGHT = 19f

/** Bottom edge of the sheet in viewport units. */
private const val SHEET_BOTTOM = 21f

/** X where the top edge meets the folded-corner diagonal. */
private const val FOLD_START_X = 15f

/** Y where the right edge meets the folded-corner diagonal. */
private const val FOLD_END_Y = 7f

/** Brightness factor applied to the body color for the folded corner. */
private const val FOLD_DARKEN = 0.72f

/** Left edge of the band near the sheet bottom. */
private const val BAND_LEFT = 7f

/** Right edge of the band near the sheet bottom. */
private const val BAND_RIGHT = 17f

/** Top edge of the band near the sheet bottom. */
private const val BAND_TOP = 18f

/** Bottom edge of the band near the sheet bottom. */
private const val BAND_BOTTOM = 19.5f

/** Opacity of the bottom band so glyphs stay dominant. */
private const val BAND_ALPHA = 0.4f

/** Columns in every pixel glyph. */
private const val PIXEL_COLS = 3

/** Blank columns between adjacent pixel glyphs. */
private const val CHAR_GAP_CELLS = 1

/** Columns spanned by one glyph plus its trailing blank column. */
private const val CHAR_ADVANCE_CELLS = 4

/** Cell size for two-glyph monograms. */
private const val GLYPH_CELL = 1.5f

/** Cell size for three-glyph monograms. */
private const val GLYPH_CELL_SMALL = 1.1f

/** Cell size for single-glyph monograms. */
private const val GLYPH_CELL_LARGE = 2f

/** Cell size for pixel-art emblem patterns. */
private const val EMBLEM_CELL = 1.4f

/** ARGB body colors, one named constant per pictogram. */
private const val DARK_GLYPH_ARGB = 0xFF232323u
private const val KOTLIN_ARGB = 0xFF8561EBu
private const val JAVA_ARGB = 0xFFE0522Du
private const val RUST_ARGB = 0xFFA83C14u
private const val PYTHON_ARGB = 0xFF3776ABu
private const val JAVASCRIPT_ARGB = 0xFFA5880Cu
private const val TYPESCRIPT_ARGB = 0xFF2F6FDEu
private const val JSON_ARGB = 0xFFC47F0Au
private const val TOML_ARGB = 0xFFA3402Fu
private const val YAML_ARGB = 0xFFCB3837u
private const val MARKDOWN_ARGB = 0xFF4A90D9u
private const val XML_ARGB = 0xFFCA6F26u
private const val HTML_ARGB = 0xFFD9542Bu
private const val CSS_ARGB = 0xFF1F6FEBu
private const val SCSS_ARGB = 0xFFC65B8Fu
private const val C_ARGB = 0xFF5B7A99u
private const val CPP_ARGB = 0xFF3D6FB8u
private const val H_ARGB = 0xFF7A8CA3u
private const val HPP_ARGB = 0xFF5B84B8u
private const val GO_ARGB = 0xFF0E7C90u
private const val GO_MOD_ARGB = 0xFF0E7C90u
private const val SWIFT_ARGB = 0xFFE06A1Bu
private const val PHP_ARGB = 0xFF666BA8u
private const val RUBY_ARGB = 0xFFB92830u
private const val DOCKER_ARGB = 0xFF1B7FD4u
private const val GIT_ARGB = 0xFFDE4C36u
private const val GRADLE_ARGB = 0xFF17536Bu
private const val MAKEFILE_ARGB = 0xFF6E6259u
private const val CMAKE_ARGB = 0xFF2E6DB8u
private const val ZIP_ARGB = 0xFF9A6B2Fu
private const val PDF_ARGB = 0xFFC1272Du
private const val IMAGE_ARGB = 0xFF1E9E6Au
private const val SVG_ARGB = 0xFFA94FA8u
private const val AUDIO_ARGB = 0xFF8E44ADu
private const val VIDEO_ARGB = 0xFF5B4CADu
private const val FONT_ARGB = 0xFF4B5CC4u
private const val DATABASE_ARGB = 0xFF26855Cu
private const val SHELL_ARGB = 0xFF263238u
private const val POWERSHELL_ARGB = 0xFF2B579Au
private const val LICENSE_ARGB = 0xFFB08A2Eu
private const val README_ARGB = 0xFF3E7CB1u
private const val SETTINGS_ARGB = 0xFF546E7Au
private const val LOCK_ARGB = 0xFF96690Fu
private const val LOG_ARGB = 0xFF607080u
private const val KEY_ARGB = 0xFF8C6D1Fu
private const val EXE_ARGB = 0xFF00838Fu
private const val DLL_ARGB = 0xFF1565A6u
private const val JAR_ARGB = 0xFFC05621u
private const val DIFF_ARGB = 0xFF388E3Cu
private const val TABLE_ARGB = 0xFF2F7D4Fu
private const val TXT_ARGB = 0xFF7A8794u

/** Red channel shift inside a packed ARGB UInt. */
private const val ARGB_RED_SHIFT = 16

/** Green channel shift inside a packed ARGB UInt. */
private const val ARGB_GREEN_SHIFT = 8

/** Alpha channel shift inside a packed ARGB UInt. */
private const val ARGB_ALPHA_SHIFT = 24

/** Single-byte channel mask inside a packed ARGB UInt. */
private const val ARGB_CHANNEL_MASK = 0xFFu

/** Divisor scaling a 0..255 channel into 0..1 alpha components. */
private const val ARGB_CHANNEL_SCALE = 255f

/**
 * Builds an sRGB [Color] from a packed ARGB UInt. `Color(ULong)` is the
 * packed color+colorspace representation, NOT raw ARGB — feeding it raw
 * ARGB bits corrupts the colorspace id and breaks `copy()` callers.
 */
private fun argbColor(argb: UInt): Color = Color(
    red = ((argb shr ARGB_RED_SHIFT) and ARGB_CHANNEL_MASK).toFloat() / ARGB_CHANNEL_SCALE,
    green = ((argb shr ARGB_GREEN_SHIFT) and ARGB_CHANNEL_MASK).toFloat() / ARGB_CHANNEL_SCALE,
    blue = (argb and ARGB_CHANNEL_MASK).toFloat() / ARGB_CHANNEL_SCALE,
    alpha = ((argb shr ARGB_ALPHA_SHIFT) and ARGB_CHANNEL_MASK).toFloat() / ARGB_CHANNEL_SCALE,
)

/** Dark glyph color that stays legible on a yellow sheet. */
private val DARK_GLYPH = argbColor(DARK_GLYPH_ARGB)

/** Darkens [color] for the folded corner. */
private fun darken(color: Color): Color = Color(
    red = color.red * FOLD_DARKEN,
    green = color.green * FOLD_DARKEN,
    blue = color.blue * FOLD_DARKEN,
    alpha = color.alpha,
)

/**
 * Builds a folded-corner sheet icon: a flat body color, a darker folded
 * corner, a translucent band near the bottom, and a [drawGlyph] emblem in
 * [glyphColor]. Colors are embedded because file-type pictograms must stay
 * distinguishable regardless of the host theme.
 */
private fun fileSheetIcon(
    name: String,
    bodyArgb: UInt,
    glyphColor: Color = Color.White,
    drawGlyph: PathBuilder.() -> Unit,
): ImageVector = ImageVector.Builder(
    name = name,
    defaultWidth = VIEWPORT_DIMENSION.dp,
    defaultHeight = VIEWPORT_DIMENSION.dp,
    viewportWidth = VIEWPORT_DIMENSION,
    viewportHeight = VIEWPORT_DIMENSION,
).apply {
    path(fill = SolidColor(argbColor(bodyArgb))) {
        moveTo(SHEET_LEFT, SHEET_TOP)
        lineTo(FOLD_START_X, SHEET_TOP)
        lineTo(SHEET_RIGHT, FOLD_END_Y)
        lineTo(SHEET_RIGHT, SHEET_BOTTOM)
        lineTo(SHEET_LEFT, SHEET_BOTTOM)
        close()
    }
    path(fill = SolidColor(darken(argbColor(bodyArgb)))) {
        moveTo(FOLD_START_X, SHEET_TOP)
        lineTo(SHEET_RIGHT, FOLD_END_Y)
        lineTo(FOLD_START_X, FOLD_END_Y)
        close()
    }
    path(fill = SolidColor(glyphColor.copy(alpha = BAND_ALPHA))) {
        moveTo(BAND_LEFT, BAND_TOP)
        lineTo(BAND_RIGHT, BAND_TOP)
        lineTo(BAND_RIGHT, BAND_BOTTOM)
        lineTo(BAND_LEFT, BAND_BOTTOM)
        close()
    }
    path(fill = SolidColor(glyphColor)) { drawGlyph() }
}.build()

/** Builds a sheet icon whose emblem is a pixel monogram. */
private fun monogramIcon(
    name: String,
    bodyArgb: UInt,
    text: String,
    cell: Float = GLYPH_CELL,
    glyphColor: Color = Color.White,
): ImageVector = fileSheetIcon(name, bodyArgb, glyphColor) { addPixelText(text, cell) }

/** Draws [rows] of filled cells (`#`/`1` cells; `.`/`0` empty) centered on ([centerX], [centerY]). */
private fun PathBuilder.addPixelPattern(
    rows: List<String>,
    cell: Float,
    centerX: Float = CENTER,
    centerY: Float = CENTER,
) {
    val cols = rows.maxOf { it.length }
    val originX = centerX - cols * cell * HALF
    val originY = centerY - rows.size * cell * HALF
    rows.forEachIndexed { rowIndex, row ->
        row.forEachIndexed { colIndex, ch ->
            if (ch == '#' || ch == '1') {
                moveTo(originX + colIndex * cell, originY + rowIndex * cell)
                horizontalLineToRelative(cell)
                verticalLineToRelative(cell)
                horizontalLineToRelative(-cell)
                close()
            }
        }
    }
}

/** Draws a pixel monogram centered on the sheet. */
private fun PathBuilder.addPixelText(text: String, cell: Float) {
    val totalCells = text.length * PIXEL_COLS + (text.length - 1) * CHAR_GAP_CELLS
    val originX = CENTER - totalCells * cell * HALF
    text.forEachIndexed { charIndex, ch ->
        val glyph = PIXEL_FONT[ch] ?: return@forEachIndexed
        val glyphCenterX = originX + (charIndex * CHAR_ADVANCE_CELLS + PIXEL_COLS * HALF) * cell
        addPixelPattern(glyph, cell, glyphCenterX, CENTER)
    }
}

/** Original 3x5 pixel glyphs; `1` cells are filled, `0` empty. */
private val PIXEL_FONT: Map<Char, List<String>> = mapOf(
    'A' to listOf("010", "101", "111", "101", "101"),
    'B' to listOf("110", "101", "110", "101", "110"),
    'C' to listOf("011", "100", "100", "100", "011"),
    'D' to listOf("110", "101", "101", "101", "110"),
    'E' to listOf("111", "100", "110", "100", "111"),
    'F' to listOf("111", "100", "110", "100", "100"),
    'G' to listOf("011", "100", "101", "101", "011"),
    'H' to listOf("101", "101", "111", "101", "101"),
    'I' to listOf("111", "010", "010", "010", "111"),
    'J' to listOf("011", "001", "001", "101", "010"),
    'K' to listOf("101", "101", "110", "101", "101"),
    'L' to listOf("100", "100", "100", "100", "111"),
    'M' to listOf("111", "101", "101", "101", "101"),
    'N' to listOf("101", "111", "111", "111", "101"),
    'O' to listOf("010", "101", "101", "101", "010"),
    'P' to listOf("110", "101", "110", "100", "100"),
    'Q' to listOf("010", "101", "101", "110", "011"),
    'R' to listOf("110", "101", "110", "101", "101"),
    'S' to listOf("011", "100", "010", "001", "110"),
    'T' to listOf("111", "010", "010", "010", "010"),
    'U' to listOf("101", "101", "101", "101", "111"),
    'V' to listOf("101", "101", "101", "101", "010"),
    'W' to listOf("101", "101", "101", "111", "111"),
    'X' to listOf("101", "101", "010", "101", "101"),
    'Y' to listOf("101", "101", "010", "010", "010"),
    'Z' to listOf("111", "001", "010", "100", "111"),
    '+' to listOf("000", "010", "111", "010", "000"),
    '-' to listOf("000", "000", "111", "000", "000"),
    '/' to listOf("001", "001", "010", "100", "100"),
    '<' to listOf("001", "010", "100", "010", "001"),
    '>' to listOf("100", "010", "001", "010", "100"),
    '_' to listOf("000", "000", "000", "000", "111"),
    '{' to listOf("011", "100", "110", "100", "011"),
    '}' to listOf("110", "001", "011", "001", "110"),
)

/** Mountain-and-sun scene for image files. */
private val IMAGE_PATTERN = listOf(".....##", "....###", "##.....", "#.##.##", "#######")

/** Single music note for audio files. */
private val AUDIO_PATTERN = listOf("....##", "....#.", "....#.", "....#.", ".###.#", ".###..")

/** Right-pointing play triangle for video files. */
private val VIDEO_PATTERN = listOf("#......", "##.....", "###....", "####...", "###....", "##.....", "#......")

/** Padlock with a keyhole gap for lock files. */
private val LOCK_PATTERN = listOf(".#####.", "##...##", "##...##", "#######", "##.#.##", "#######")

/** Bow-and-shaft key for key and certificate files. */
private val KEY_PATTERN = listOf(".##....", "#..#...", "#.#####", "#..#.#.", ".##..#.")

/** Toothed cog with a center gap for settings files. */
private val SETTINGS_PATTERN = listOf(
    "..###..",
    ".#####.",
    "###.###",
    "##.#.##",
    "###.###",
    ".#####.",
    "..###..",
)

/** Banded cylinder for database files. */
private val DATABASE_PATTERN = listOf(".###.", "#####", "#...#", "#####", "#...#", "#####", ".###.")

/** Ruled grid for table files. */
private val TABLE_PATTERN = listOf(
    "#######",
    "#.#.#.#",
    "#######",
    "#.#.#.#",
    "#######",
    "#.#.#.#",
    "#######",
)

/** Stacked containers for Docker files. */
private val DOCKER_PATTERN = listOf("..###..", ".#####.", "#######", ".......", "#######")

/** Ruled lines for plain-text files. */
private val TEXT_PATTERN = listOf("#######", "#####..", "#######", "...####", "#######")

/**
 * Original folded-corner file-type pictograms in the 24x24 viewport.
 *
 * Intended for file heads, where the type must read at 12-24dp from color
 * and emblem alone. Resolution strips directories and trailing `:ranges`
 * selectors, matches special file names before extensions, and falls back
 * to [Txt] for unknown inputs.
 */
object FileTypeIcons {
    val Kotlin: ImageVector by lazy { monogramIcon("Kotlin", KOTLIN_ARGB, "KT") }
    val Java: ImageVector by lazy { monogramIcon("Java", JAVA_ARGB, "JA") }
    val Rust: ImageVector by lazy { monogramIcon("Rust", RUST_ARGB, "RS") }
    val Python: ImageVector by lazy { monogramIcon("Python", PYTHON_ARGB, "PY") }
    val JavaScript: ImageVector by lazy {
        monogramIcon("JavaScript", JAVASCRIPT_ARGB, "JS", glyphColor = DARK_GLYPH)
    }
    val TypeScript: ImageVector by lazy { monogramIcon("TypeScript", TYPESCRIPT_ARGB, "TS") }
    val Json: ImageVector by lazy { monogramIcon("Json", JSON_ARGB, "{}") }
    val Toml: ImageVector by lazy { monogramIcon("Toml", TOML_ARGB, "TO") }
    val Yaml: ImageVector by lazy { monogramIcon("Yaml", YAML_ARGB, "YA") }
    val Markdown: ImageVector by lazy { monogramIcon("Markdown", MARKDOWN_ARGB, "MD") }
    val Xml: ImageVector by lazy { monogramIcon("Xml", XML_ARGB, "X/") }
    val Html: ImageVector by lazy { monogramIcon("Html", HTML_ARGB, "<>") }
    val Css: ImageVector by lazy { monogramIcon("Css", CSS_ARGB, "CS") }
    val Scss: ImageVector by lazy { monogramIcon("Scss", SCSS_ARGB, "SC") }
    val C: ImageVector by lazy { monogramIcon("C", C_ARGB, "C", GLYPH_CELL_LARGE) }
    val Cpp: ImageVector by lazy { monogramIcon("Cpp", CPP_ARGB, "C+") }
    val H: ImageVector by lazy { monogramIcon("H", H_ARGB, "H", GLYPH_CELL_LARGE) }
    val Hpp: ImageVector by lazy { monogramIcon("Hpp", HPP_ARGB, "H+") }
    val Go: ImageVector by lazy { monogramIcon("Go", GO_ARGB, "GO") }
    val GoMod: ImageVector by lazy { monogramIcon("GoMod", GO_MOD_ARGB, "GM") }
    val Swift: ImageVector by lazy { monogramIcon("Swift", SWIFT_ARGB, "SW") }
    val Php: ImageVector by lazy { monogramIcon("Php", PHP_ARGB, "PH") }
    val Ruby: ImageVector by lazy { monogramIcon("Ruby", RUBY_ARGB, "RB") }
    val Docker: ImageVector by lazy {
        fileSheetIcon("Docker", DOCKER_ARGB) { addPixelPattern(DOCKER_PATTERN, EMBLEM_CELL) }
    }
    val Git: ImageVector by lazy { monogramIcon("Git", GIT_ARGB, "GIT", GLYPH_CELL_SMALL) }
    val Gradle: ImageVector by lazy { monogramIcon("Gradle", GRADLE_ARGB, "GR") }
    val Makefile: ImageVector by lazy { monogramIcon("Makefile", MAKEFILE_ARGB, "MK") }
    val Cmake: ImageVector by lazy { monogramIcon("Cmake", CMAKE_ARGB, "CM") }
    val Zip: ImageVector by lazy { monogramIcon("Zip", ZIP_ARGB, "ZIP", GLYPH_CELL_SMALL) }
    val Pdf: ImageVector by lazy { monogramIcon("Pdf", PDF_ARGB, "PDF", GLYPH_CELL_SMALL) }
    val Image: ImageVector by lazy {
        fileSheetIcon("Image", IMAGE_ARGB) { addPixelPattern(IMAGE_PATTERN, EMBLEM_CELL) }
    }
    val Svg: ImageVector by lazy { monogramIcon("Svg", SVG_ARGB, "SVG", GLYPH_CELL_SMALL) }
    val Audio: ImageVector by lazy {
        fileSheetIcon("Audio", AUDIO_ARGB) { addPixelPattern(AUDIO_PATTERN, EMBLEM_CELL) }
    }
    val Video: ImageVector by lazy {
        fileSheetIcon("Video", VIDEO_ARGB) { addPixelPattern(VIDEO_PATTERN, EMBLEM_CELL) }
    }
    val Font: ImageVector by lazy { monogramIcon("Font", FONT_ARGB, "A", GLYPH_CELL_LARGE) }
    val Database: ImageVector by lazy {
        fileSheetIcon("Database", DATABASE_ARGB) { addPixelPattern(DATABASE_PATTERN, EMBLEM_CELL) }
    }
    val Shell: ImageVector by lazy { monogramIcon("Shell", SHELL_ARGB, ">_") }
    val Powershell: ImageVector by lazy { monogramIcon("Powershell", POWERSHELL_ARGB, "PS") }
    val License: ImageVector by lazy {
        monogramIcon("License", LICENSE_ARGB, "LIC", GLYPH_CELL_SMALL)
    }
    val Readme: ImageVector by lazy { monogramIcon("Readme", README_ARGB, "I", GLYPH_CELL_LARGE) }
    val Settings: ImageVector by lazy {
        fileSheetIcon("Settings", SETTINGS_ARGB) { addPixelPattern(SETTINGS_PATTERN, EMBLEM_CELL) }
    }
    val Lock: ImageVector by lazy {
        fileSheetIcon("Lock", LOCK_ARGB) { addPixelPattern(LOCK_PATTERN, EMBLEM_CELL) }
    }
    val Log: ImageVector by lazy { monogramIcon("Log", LOG_ARGB, "LOG", GLYPH_CELL_SMALL) }
    val Key: ImageVector by lazy {
        fileSheetIcon("Key", KEY_ARGB) { addPixelPattern(KEY_PATTERN, EMBLEM_CELL) }
    }
    val Exe: ImageVector by lazy { monogramIcon("Exe", EXE_ARGB, "EXE", GLYPH_CELL_SMALL) }
    val Dll: ImageVector by lazy { monogramIcon("Dll", DLL_ARGB, "DLL", GLYPH_CELL_SMALL) }
    val Jar: ImageVector by lazy { monogramIcon("Jar", JAR_ARGB, "JAR", GLYPH_CELL_SMALL) }
    val Diff: ImageVector by lazy { monogramIcon("Diff", DIFF_ARGB, "+-") }
    val Table: ImageVector by lazy {
        fileSheetIcon("Table", TABLE_ARGB) { addPixelPattern(TABLE_PATTERN, EMBLEM_CELL) }
    }
    val Txt: ImageVector by lazy {
        fileSheetIcon("Txt", TXT_ARGB) { addPixelPattern(TEXT_PATTERN, EMBLEM_CELL) }
    }

    /** Resolves a path to its file-type icon; unknown inputs fall back to [Txt]. */
    internal fun iconForPath(path: String): ImageVector {
        val base = path
            .substringAfterLast('/')
            .substringAfterLast('\\')
            .replace(RANGE_SUFFIX, "")
            .lowercase()
        val dot = base.lastIndexOf('.')
        return specialNameIcon(base) ?: if (dot <= 0 || dot == base.lastIndex) {
            Txt
        } else {
            iconForExtension(base.substring(dot + 1))
        }
    }

    /** Resolves an extension (with or without a leading dot) to its icon. */
    internal fun iconForExtension(extension: String): ImageVector {
        val ext = extension.trim().trimStart('.').lowercase()
        if (ext.isEmpty()) return Txt
        return EXTENSION_ICONS[ext] ?: Txt
    }

    /** Matches well-known file names that extensions alone cannot identify. */
    private fun specialNameIcon(base: String): ImageVector? {
        FILE_NAME_ICONS[base]?.let { return it }
        return when {
            DOCKER_PREFIXES.any { base.startsWith(it) } -> Docker
            MAKEFILE_PREFIXES.any { base.startsWith(it) } -> Makefile
            LICENSE_PREFIXES.any { base.startsWith(it) } -> License
            base.startsWith(README_PREFIX) -> Readme
            base.startsWith(ENV_PREFIX) -> Settings
            GRADLE_PREFIXES.any { base.startsWith(it) } -> Gradle
            LOCK_SUFFIXES.any { base.endsWith(it) } -> Lock
            else -> null
        }
    }

    /** Tool selectors such as `:12`, `:12-20`, `:12-20,30`, `:-5`. */
    private val RANGE_SUFFIX = Regex(":(?:\\d+(?:-\\d*)?(?:,\\d+(?:-\\d*)?)*|-\\d+)$")

    private val DOCKER_PREFIXES = listOf("dockerfile", "containerfile", "docker-compose")
    private val MAKEFILE_PREFIXES = listOf("makefile", "gnumakefile")
    private val LICENSE_PREFIXES = listOf("license", "licence", "copying")
    private const val README_PREFIX = "readme"
    private const val ENV_PREFIX = ".env"
    private val GRADLE_PREFIXES = listOf("build.gradle", "settings.gradle")
    private val LOCK_SUFFIXES = listOf(".lock", "-lock.json", "-lock.yaml", "-lock.yml")

    private val FILE_NAME_ICONS: Map<String, ImageVector> by lazy {
        mapOf(
            "go.mod" to GoMod,
            "go.sum" to Lock,
            "cmakelists.txt" to Cmake,
            ".gitignore" to Git,
            ".gitattributes" to Git,
            ".gitmodules" to Git,
            ".gitkeep" to Git,
            ".dockerignore" to Docker,
            ".env" to Settings,
            "settings.gradle" to Gradle,
            "settings.gradle.kts" to Gradle,
            "build.gradle" to Gradle,
            "build.gradle.kts" to Gradle,
        )
    }

    private val EXTENSION_ICONS: Map<String, ImageVector> by lazy {
        mapOf(
            "kt" to Kotlin,
            "kts" to Kotlin,
            "java" to Java,
            "rs" to Rust,
            "py" to Python,
            "pyw" to Python,
            "ts" to TypeScript,
            "tsx" to TypeScript,
            "mts" to TypeScript,
            "cts" to TypeScript,
            "js" to JavaScript,
            "jsx" to JavaScript,
            "mjs" to JavaScript,
            "cjs" to JavaScript,
            "go" to Go,
            "mod" to GoMod,
            "json" to Json,
            "jsonc" to Json,
            "xml" to Xml,
            "md" to Markdown,
            "markdown" to Markdown,
            "mdx" to Markdown,
            "gradle" to Gradle,
            "toml" to Toml,
            "yaml" to Yaml,
            "yml" to Yaml,
            "html" to Html,
            "htm" to Html,
            "css" to Css,
            "scss" to Scss,
            "less" to Css,
            "sass" to Scss,
            "sh" to Shell,
            "bash" to Shell,
            "zsh" to Shell,
            "fish" to Shell,
            "c" to C,
            "h" to H,
            "cpp" to Cpp,
            "cc" to Cpp,
            "cxx" to Cpp,
            "c++" to Cpp,
            "hpp" to Hpp,
            "hh" to Hpp,
            "hxx" to Hpp,
            "h++" to Hpp,
            "swift" to Swift,
            "rb" to Ruby,
            "ruby" to Ruby,
            "php" to Php,
            "sql" to Database,
            "db" to Database,
            "sqlite" to Database,
            "sqlite3" to Database,
            "png" to Image,
            "jpg" to Image,
            "jpeg" to Image,
            "gif" to Image,
            "webp" to Image,
            "bmp" to Image,
            "ico" to Image,
            "avif" to Image,
            "svg" to Svg,
            "zip" to Zip,
            "tar" to Zip,
            "gz" to Zip,
            "tgz" to Zip,
            "7z" to Zip,
            "rar" to Zip,
            "bz2" to Zip,
            "xz" to Zip,
            "zst" to Zip,
            "pdf" to Pdf,
            "csv" to Table,
            "tsv" to Table,
            "ini" to Settings,
            "properties" to Settings,
            "env" to Settings,
            "conf" to Settings,
            "cfg" to Settings,
            "lock" to Lock,
            "mp3" to Audio,
            "wav" to Audio,
            "flac" to Audio,
            "ogg" to Audio,
            "m4a" to Audio,
            "aac" to Audio,
            "opus" to Audio,
            "mp4" to Video,
            "mkv" to Video,
            "mov" to Video,
            "webm" to Video,
            "avi" to Video,
            "txt" to Txt,
            "text" to Txt,
            "log" to Log,
            "diff" to Diff,
            "patch" to Diff,
            "key" to Key,
            "pem" to Key,
            "crt" to Key,
            "cer" to Key,
            "pub" to Key,
            "ttf" to Font,
            "otf" to Font,
            "woff" to Font,
            "woff2" to Font,
            "ttc" to Font,
            "eot" to Font,
            "cmake" to Cmake,
            "mk" to Makefile,
            "ps1" to Powershell,
            "psm1" to Powershell,
            "jar" to Jar,
            "war" to Jar,
            "ear" to Jar,
            "exe" to Exe,
            "msi" to Exe,
            "dll" to Dll,
            "so" to Dll,
            "dylib" to Dll,
            "gitignore" to Git,
            "gitattributes" to Git,
        )
    }
}

/** Resolves a file path to its [FileTypeIcons] pictogram. */
fun fileTypeIcon(path: String): ImageVector = FileTypeIcons.iconForPath(path)
