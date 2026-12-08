package dev.aragent.app

import androidx.compose.runtime.Composable

@Composable
fun AragentTheme(content: @Composable () -> Unit) {
    dev.aragent.core.ui.AragentTheme(content = content)
}
