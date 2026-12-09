package dev.aragent.app

import androidx.compose.runtime.Composable

@Composable
fun AragentTheme(
    themeMode: String = "system",
    content: @Composable () -> Unit,
) {
    dev.aragent.core.ui.AragentTheme(themeMode = themeMode, content = content)
}
