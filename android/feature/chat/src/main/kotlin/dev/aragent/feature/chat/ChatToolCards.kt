package dev.aragent.feature.chat

import androidx.compose.animation.AnimatedVisibility
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.RoundedCornerShape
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
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import dev.aragent.core.ui.AragentIcons
import dev.aragent.core.ui.AragentMono
import dev.aragent.core.ui.CodeBlockCard
import dev.aragent.core.ui.LocalStatusColors
import dev.aragent.core.ui.StatusPill
import dev.aragent.core.ui.StatusTone

@Composable
internal fun TerminalToolLine(tool: ToolRun) {
    var expanded by rememberSaveable(tool.id) { mutableStateOf(false) }
    val statusColors = LocalStatusColors.current
    Surface(
        color = if (tool.isError) {
            MaterialTheme.colorScheme.errorContainer.copy(alpha = 0.25f)
        } else {
            MaterialTheme.colorScheme.surfaceContainerLowest
        },
        shape = RoundedCornerShape(6.dp),
        modifier = Modifier
            .fillMaxWidth()
            .clickable { expanded = !expanded },
    ) {
        Column(
            modifier = Modifier.padding(horizontal = 8.dp, vertical = 4.dp),
            verticalArrangement = Arrangement.spacedBy(4.dp),
        ) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(6.dp),
            ) {
                Text(
                    text = "$ ${tool.name}",
                    style = AragentMono.label,
                    fontWeight = FontWeight.SemiBold,
                    color = if (tool.isError) MaterialTheme.colorScheme.error else MaterialTheme.colorScheme.primary,
                )
                Text(
                    text = tool.argsSummary,
                    style = AragentMono.body,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.weight(1f),
                )
                Text(
                    text = when {
                        tool.running -> "…"
                        tool.isError -> "ERR"
                        else -> "OK"
                    },
                    style = AragentMono.label,
                    color = when {
                        tool.running -> MaterialTheme.colorScheme.primary
                        tool.isError -> MaterialTheme.colorScheme.error
                        else -> statusColors.success
                    },
                )
            }
            AnimatedVisibility(visible = expanded) {
                Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
                    if (tool.args.isNotBlank()) {
                        CodeBlockCard(code = tool.args, language = "args")
                    }
                    if (tool.output.isNotBlank()) {
                        CodeBlockCard(
                            code = tool.output,
                            language = if (tool.isError) "stderr" else "output",
                        )
                    }
                }
            }
        }
    }
}

@Composable
internal fun ToolExecutionCard(tool: ToolRun) {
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

@Composable
internal fun BashResultCard(bash: ChatTimelineItem.BashResult) {
    var expanded by rememberSaveable(bash.id) { mutableStateOf(false) }
    val statusColors = LocalStatusColors.current
    Surface(
        color = if (bash.isError) {
            MaterialTheme.colorScheme.errorContainer.copy(alpha = 0.25f)
        } else {
            MaterialTheme.colorScheme.surfaceContainer
        },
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
                    imageVector = AragentIcons.Outlined.Terminal,
                    contentDescription = null,
                    tint = if (bash.isError) MaterialTheme.colorScheme.error else MaterialTheme.colorScheme.primary,
                    modifier = Modifier.size(17.dp),
                )
                Text(
                    text = bash.command,
                    style = AragentMono.title,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                    color = if (bash.isError) MaterialTheme.colorScheme.error else MaterialTheme.colorScheme.onSurface,
                    modifier = Modifier.weight(1f),
                )
                BashContextBadge(excluded = bash.excludedFromContext)
                when {
                    bash.running -> CircularProgressIndicator(
                        modifier = Modifier.size(15.dp),
                        strokeWidth = 2.dp,
                    )
                    bash.isError -> Icon(
                        imageVector = AragentIcons.Outlined.ErrorOutline,
                        contentDescription = stringResource(R.string.bash_failed),
                        tint = MaterialTheme.colorScheme.error,
                        modifier = Modifier.size(16.dp),
                    )
                    else -> Icon(
                        imageVector = Icons.Outlined.CheckCircle,
                        contentDescription = stringResource(R.string.bash_completed),
                        tint = statusColors.success,
                        modifier = Modifier.size(16.dp),
                    )
                }
                bash.exitCode?.let { code ->
                    Text(
                        text = stringResource(R.string.exit_code, code),
                        style = AragentMono.label,
                        color = if (code == 0) statusColors.success else MaterialTheme.colorScheme.error,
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
                if (bash.output.isBlank()) {
                    Text(
                        text = if (bash.running) "Running…" else "No output",
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                } else {
                    CodeBlockCard(
                        code = bash.output,
                        language = if (bash.isError) "stderr" else "shell",
                    )
                }
            }
        }
    }
}

@Composable
internal fun TerminalBashLine(bash: ChatTimelineItem.BashResult) {
    var expanded by rememberSaveable(bash.id) { mutableStateOf(false) }
    Surface(
        color = if (bash.isError) {
            MaterialTheme.colorScheme.errorContainer.copy(alpha = 0.25f)
        } else {
            MaterialTheme.colorScheme.surfaceContainerLowest
        },
        shape = RoundedCornerShape(6.dp),
        modifier = Modifier
            .fillMaxWidth()
            .clickable { expanded = !expanded },
    ) {
        Column(
            modifier = Modifier.padding(horizontal = 8.dp, vertical = 4.dp),
            verticalArrangement = Arrangement.spacedBy(4.dp),
        ) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(6.dp),
            ) {
                Text(
                    text = if (bash.excludedFromContext) "!!" else "!",
                    style = AragentMono.label,
                    fontWeight = FontWeight.Bold,
                    color = if (bash.isError) MaterialTheme.colorScheme.error else MaterialTheme.colorScheme.primary,
                )
                Text(
                    text = bash.command,
                    style = AragentMono.body,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.weight(1f),
                )
                BashContextBadge(excluded = bash.excludedFromContext)
                Text(
                    text = when {
                        bash.running -> "…"
                        bash.exitCode != null -> "exit ${bash.exitCode}"
                        bash.isError -> "ERR"
                        else -> "OK"
                    },
                    style = AragentMono.label,
                    color = when {
                        bash.running -> MaterialTheme.colorScheme.primary
                        bash.isError -> MaterialTheme.colorScheme.error
                        else -> LocalStatusColors.current.success
                    },
                )
            }
            AnimatedVisibility(visible = expanded) {
                if (bash.output.isNotBlank()) {
                    CodeBlockCard(
                        code = bash.output,
                        language = if (bash.isError) "stderr" else "shell",
                    )
                }
            }
        }
    }
}

@Composable
private fun BashContextBadge(excluded: Boolean) {
    val colors = MaterialTheme.colorScheme
    Surface(
        color = if (excluded) {
            colors.surfaceContainerHighest.copy(alpha = 0.6f)
        } else {
            colors.primaryContainer.copy(alpha = 0.45f)
        },
        shape = RoundedCornerShape(4.dp),
    ) {
        Text(
            text = if (excluded) "excluded from context" else "in context",
            style = MaterialTheme.typography.labelSmall,
            color = if (excluded) {
                colors.onSurfaceVariant.copy(alpha = 0.6f)
            } else {
                colors.onPrimaryContainer
            },
            maxLines = 1,
            modifier = Modifier.padding(horizontal = 5.dp, vertical = 1.dp),
        )
    }
}

@Composable
internal fun ReadToolGroupCard(tools: List<ToolRun>) {
    var expanded by rememberSaveable(tools.first().id) { mutableStateOf(false) }
    val running = remember(tools) { tools.any { it.running } }
    val failed = remember(tools) { tools.count { it.isError && !it.isBenignSkip() } }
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
                    imageVector = AragentIcons.Outlined.Description,
                    contentDescription = null,
                    tint = MaterialTheme.colorScheme.primary,
                    modifier = Modifier.size(17.dp),
                )
                Text(
                    text = "Read (${tools.size} files)",
                    style = MaterialTheme.typography.labelLarge,
                )
                Spacer(Modifier.weight(1f))
                if (running) {
                    CircularProgressIndicator(modifier = Modifier.size(15.dp), strokeWidth = 2.dp)
                } else if (failed > 0) {
                    StatusPill(label = "$failed failed", tone = StatusTone.Error)
                } else {
                    Icon(
                        imageVector = Icons.Outlined.CheckCircle,
                        contentDescription = stringResource(R.string.completed),
                        tint = LocalStatusColors.current.success,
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
                Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
                    tools.forEach { tool ->
                        Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
                            Text(
                                text = tool.argsSummary.ifBlank { tool.name },
                                style = AragentMono.body,
                                color = MaterialTheme.colorScheme.onSurfaceVariant,
                                maxLines = 2,
                                overflow = TextOverflow.Ellipsis,
                            )
                            if (tool.output.isNotBlank()) {
                                CodeBlockCard(code = tool.output, language = "output")
                            }
                        }
                    }
                }
            }
        }
    }
}

