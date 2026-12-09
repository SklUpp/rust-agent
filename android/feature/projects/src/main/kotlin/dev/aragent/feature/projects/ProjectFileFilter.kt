package dev.aragent.feature.projects

/** Case-insensitive file-path filter used by the files pane; pure for JVM testing. */
internal fun filterFilePaths(files: List<String>, query: String): List<String> {
    val needle = query.trim()
    return if (needle.isEmpty()) files else files.filter { it.contains(needle, ignoreCase = true) }
}
