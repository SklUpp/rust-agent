package dev.aragent.core.ui

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.width
import androidx.compose.material3.MaterialTheme
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp

/**
 * Drawn metadata separator (1dp x 10dp hairline with 7dp horizontal air, package 9)
 * replacing text dots (`·` / `•`) between plain text meta groups.
 */
@Suppress("FunctionNaming")
@Composable
fun MetaDivider(modifier: Modifier = Modifier) {
    Box(
        modifier
            .padding(horizontal = 7.dp)
            .width(1.dp)
            .height(10.dp)
            .background(MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = 0.28f)),
    )
}
