package dev.aragent.core.chatui

import androidx.compose.animation.AnimatedVisibility
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.Build
import androidx.compose.material.icons.outlined.CheckCircle
import androidx.compose.material.icons.outlined.Info
import androidx.compose.material.icons.outlined.Search
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import dev.aragent.core.ui.AragentIcons
import dev.aragent.core.ui.AragentMono
import dev.aragent.core.ui.CodeBlockCard
import dev.aragent.core.ui.LocalStatusColors

@Composable
fun ToolExecutionCard(tool: ToolRun) {
    var expanded by rememberSaveable(tool.id) { mutableStateOf(false) }
    val statusColors = LocalStatusColors.current
    val icon = toolIconFor(tool.name)
    val benign = tool.isBenignSkip()
    val failed = tool.isError && !benign

    Surface(
        color = MaterialTheme.colorScheme.surfaceContainer,
        shape = MaterialTheme.shapes.small,
        modifier = Modifier
            .fillMaxWidth()
            .clickable { expanded = !expanded },
    ) {
        Column(
            modifier = Modifier.padding(horizontal = 12.dp, vertical = 10.dp),
            verticalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                Icon(
                    imageVector = icon,
                    contentDescription = null,
                    tint = when {
                        failed -> MaterialTheme.colorScheme.error
                        benign -> MaterialTheme.colorScheme.onSurfaceVariant
                        else -> MaterialTheme.colorScheme.primary
                    },
                    modifier = Modifier.size(17.dp),
                )
                Text(
                    text = tool.name,
                    style = MaterialTheme.typography.labelLarge,
                    color = when {
                        failed -> MaterialTheme.colorScheme.error
                        benign -> MaterialTheme.colorScheme.onSurfaceVariant
                        else -> MaterialTheme.colorScheme.onSurface
                    },
                )
                if (tool.argsSummary.isNotBlank()) {
                    Text(
                        text = tool.argsSummary,
                        style = AragentMono.body,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                        modifier = Modifier.weight(1f),
                    )
                } else {
                    Spacer(Modifier.weight(1f))
                }
                when {
                    tool.running -> CircularProgressIndicator(
                        modifier = Modifier.size(15.dp),
                        strokeWidth = 2.dp,
                    )
                    failed -> Icon(
                        imageVector = AragentIcons.Outlined.ErrorOutline,
                        contentDescription = stringResource(R.string.failed),
                        tint = MaterialTheme.colorScheme.error,
                        modifier = Modifier.size(16.dp),
                    )
                    benign -> Icon(
                        imageVector = Icons.Outlined.Info,
                        contentDescription = stringResource(R.string.interrupted),
                        tint = MaterialTheme.colorScheme.onSurfaceVariant,
                        modifier = Modifier.size(16.dp),
                    )
                    else -> Icon(
                        imageVector = Icons.Outlined.CheckCircle,
                        contentDescription = stringResource(R.string.completed),
                        tint = statusColors.success,
                        modifier = Modifier.size(16.dp),
                    )
                }
                Icon(
                    imageVector = if (expanded) AragentIcons.Outlined.ExpandLess else AragentIcons.Outlined.ExpandMore,
                    contentDescription = null,
                    tint = MaterialTheme.colorScheme.onSurfaceVariant,
                    modifier = Modifier.size(16.dp),
                )
            }

            AnimatedVisibility(visible = expanded) {
                Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    if (tool.args.isNotBlank()) {
                        CodeBlockCard(code = tool.args, language = "args")
                    }
                    if (tool.output.isNotBlank()) {
                        CodeBlockCard(
                            code = tool.output,
                            language = when {
                                benign -> "interrupted"
                                tool.isError -> "stderr"
                                else -> "output"
                            },
                        )
                    }
                }
            }
        }
    }
}

private fun toolIconFor(name: String): ImageVector = when (name.lowercase()) {
    "bash", "shell" -> AragentIcons.Outlined.Terminal
    "read" -> AragentIcons.Outlined.Description
    "write", "edit" -> AragentIcons.Outlined.EditNote
    "grep", "glob", "web_search" -> Icons.Outlined.Search
    "eval" -> AragentIcons.Outlined.Code
    else -> Icons.Outlined.Build
}
