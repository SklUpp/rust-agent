package dev.aragent.core.ui

import androidx.annotation.DrawableRes

/**
 * Resolves file paths and extensions to bundled Material Icon Theme
 * (MIT, v5.41.0) VectorDrawables named `fileicon_<name>`.
 *
 * Path lookup strips directories and trailing `:ranges` / `:-N` tool
 * selectors, normalizes the extension to lowercase and falls back to the
 * generic document icon for unknown inputs.
 */
object FileIcons {
    @DrawableRes
    fun drawableForPath(path: String): Int {
        val base = path
            .substringAfterLast('/')
            .substringAfterLast('\\')
            .replace(RANGE_SUFFIX, "")
            .lowercase()
        return FILE_NAME_ICONS[base] ?: run {
            val dot = base.lastIndexOf('.')
            if (dot <= 0 || dot == base.lastIndex) {
                FALLBACK
            } else {
                drawableForExtension(base.substring(dot + 1))
            }
        }
    }

    @DrawableRes
    fun drawableForExtension(extension: String): Int {
        val ext = extension.trim().trimStart('.').lowercase()
        if (ext.isEmpty()) return FALLBACK
        return EXTENSION_ICONS[ext] ?: FALLBACK
    }

    private val FALLBACK = R.drawable.fileicon_document

    /** Tool selectors such as `:12`, `:12-20`, `:12-20,30`, `:-5`. */
    private val RANGE_SUFFIX = Regex(":(?:\\d+(?:-\\d*)?(?:,\\d+(?:-\\d*)?)*|-\\d+)$")

    private val FILE_NAME_ICONS: Map<String, Int> = mapOf(
        "go.mod" to R.drawable.fileicon_go_mod,
        "dockerfile" to R.drawable.fileicon_docker,
        "makefile" to R.drawable.fileicon_makefile,
        "cmakelists.txt" to R.drawable.fileicon_cmake,
        ".gitignore" to R.drawable.fileicon_git,
        ".gitattributes" to R.drawable.fileicon_git,
        ".env" to R.drawable.fileicon_settings,
        "license" to R.drawable.fileicon_license,
        "licence" to R.drawable.fileicon_license,
        "license.txt" to R.drawable.fileicon_license,
        "licence.txt" to R.drawable.fileicon_license,
        "readme" to R.drawable.fileicon_readme,
    )

    private val EXTENSION_ICONS: Map<String, Int> = mapOf(
        "kt" to R.drawable.fileicon_kotlin,
        "kts" to R.drawable.fileicon_kotlin,
        "java" to R.drawable.fileicon_java,
        "rs" to R.drawable.fileicon_rust,
        "py" to R.drawable.fileicon_python,
        "ts" to R.drawable.fileicon_typescript,
        "tsx" to R.drawable.fileicon_typescript,
        "js" to R.drawable.fileicon_javascript,
        "jsx" to R.drawable.fileicon_javascript,
        "go" to R.drawable.fileicon_go,
        "mod" to R.drawable.fileicon_go_mod,
        "json" to R.drawable.fileicon_json,
        "jsonc" to R.drawable.fileicon_json,
        "xml" to R.drawable.fileicon_xml,
        "md" to R.drawable.fileicon_markdown,
        "markdown" to R.drawable.fileicon_markdown,
        "mdx" to R.drawable.fileicon_markdown,
        "gradle" to R.drawable.fileicon_gradle,
        "toml" to R.drawable.fileicon_toml,
        "yaml" to R.drawable.fileicon_yaml,
        "yml" to R.drawable.fileicon_yaml,
        "html" to R.drawable.fileicon_html,
        "htm" to R.drawable.fileicon_html,
        "css" to R.drawable.fileicon_css,
        "scss" to R.drawable.fileicon_css,
        "less" to R.drawable.fileicon_css,
        "sh" to R.drawable.fileicon_console,
        "bash" to R.drawable.fileicon_console,
        "zsh" to R.drawable.fileicon_console,
        "fish" to R.drawable.fileicon_console,
        "c" to R.drawable.fileicon_c,
        "h" to R.drawable.fileicon_h,
        "cpp" to R.drawable.fileicon_cpp,
        "cc" to R.drawable.fileicon_cpp,
        "cxx" to R.drawable.fileicon_cpp,
        "hpp" to R.drawable.fileicon_hpp,
        "hh" to R.drawable.fileicon_hpp,
        "hxx" to R.drawable.fileicon_hpp,
        "swift" to R.drawable.fileicon_swift,
        "rb" to R.drawable.fileicon_ruby,
        "ruby" to R.drawable.fileicon_ruby,
        "php" to R.drawable.fileicon_php,
        "sql" to R.drawable.fileicon_database,
        "png" to R.drawable.fileicon_image,
        "jpg" to R.drawable.fileicon_image,
        "jpeg" to R.drawable.fileicon_image,
        "gif" to R.drawable.fileicon_image,
        "webp" to R.drawable.fileicon_image,
        "bmp" to R.drawable.fileicon_image,
        "ico" to R.drawable.fileicon_image,
        "svg" to R.drawable.fileicon_svg,
        "zip" to R.drawable.fileicon_zip,
        "tar" to R.drawable.fileicon_zip,
        "gz" to R.drawable.fileicon_zip,
        "tgz" to R.drawable.fileicon_zip,
        "7z" to R.drawable.fileicon_zip,
        "rar" to R.drawable.fileicon_zip,
        "bz2" to R.drawable.fileicon_zip,
        "xz" to R.drawable.fileicon_zip,
        "pdf" to R.drawable.fileicon_pdf,
        "csv" to R.drawable.fileicon_table,
        "tsv" to R.drawable.fileicon_table,
        "ini" to R.drawable.fileicon_settings,
        "properties" to R.drawable.fileicon_settings,
        "env" to R.drawable.fileicon_settings,
        "conf" to R.drawable.fileicon_settings,
        "cfg" to R.drawable.fileicon_settings,
        "lock" to R.drawable.fileicon_lock,
        "mp3" to R.drawable.fileicon_audio,
        "wav" to R.drawable.fileicon_audio,
        "flac" to R.drawable.fileicon_audio,
        "ogg" to R.drawable.fileicon_audio,
        "m4a" to R.drawable.fileicon_audio,
        "mp4" to R.drawable.fileicon_video,
        "mkv" to R.drawable.fileicon_video,
        "mov" to R.drawable.fileicon_video,
        "webm" to R.drawable.fileicon_video,
        "avi" to R.drawable.fileicon_video,
        "txt" to R.drawable.fileicon_document,
        "log" to R.drawable.fileicon_log,
        "diff" to R.drawable.fileicon_diff,
        "patch" to R.drawable.fileicon_diff,
        "license" to R.drawable.fileicon_license,
        "licence" to R.drawable.fileicon_license,
        "key" to R.drawable.fileicon_key,
        "pem" to R.drawable.fileicon_key,
        "crt" to R.drawable.fileicon_key,
        "cer" to R.drawable.fileicon_key,
        "pub" to R.drawable.fileicon_key,
        "ttf" to R.drawable.fileicon_font,
        "otf" to R.drawable.fileicon_font,
        "woff" to R.drawable.fileicon_font,
        "woff2" to R.drawable.fileicon_font,
        "ttc" to R.drawable.fileicon_font,
        "cmake" to R.drawable.fileicon_cmake,
        "ps1" to R.drawable.fileicon_powershell,
        "psm1" to R.drawable.fileicon_powershell,
        "jar" to R.drawable.fileicon_jar,
        "war" to R.drawable.fileicon_jar,
        "exe" to R.drawable.fileicon_exe,
        "dll" to R.drawable.fileicon_dll,
        "gitignore" to R.drawable.fileicon_git,
        "gitattributes" to R.drawable.fileicon_git,
    )
}
