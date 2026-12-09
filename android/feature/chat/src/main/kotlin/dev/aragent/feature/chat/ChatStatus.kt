package dev.aragent.feature.chat

import androidx.compose.animation.AnimatedVisibility
import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.clickable
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.CheckCircle
import androidx.compose.material.icons.outlined.MoreVert
import androidx.compose.material.icons.outlined.Close
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.role
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import dev.aragent.core.data.rpc.RpcTodoItem
import dev.aragent.core.data.rpc.RpcTodoPhase
import dev.aragent.core.ui.AragentDimensTokens
import dev.aragent.core.ui.AragentIcons
import dev.aragent.core.ui.LocalStatusColors

@Composable
internal fun SubagentsBar(
    subagents: List<SubagentItem>,
    onOpenTranscript: (String) -> Unit,
    onOpenHub: () -> Unit,
) {
    var expanded by rememberSaveable { mutableStateOf(false) }
    val running = subagents.count { it.running }
    Surface(
        color = MaterialTheme.colorScheme.surfaceContainerLow,
        tonalElevation = 1.dp,
        modifier = Modifier
            .fillMaxWidth()
            .semantics { role = Role.Button }
            .clickable { expanded = !expanded },
    ) {
        Column(
            modifier = Modifier.padding(horizontal = 12.dp, vertical = 6.dp),
            verticalArrangement = Arrangement.spacedBy(4.dp),
        ) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(6.dp),
            ) {
                Icon(
                    imageVector = AragentIcons.Outlined.Groups,
                    contentDescription = null,
                    tint = MaterialTheme.colorScheme.primary,
                    modifier = Modifier.size(16.dp),
                )
                Text(stringResource(R.string.subagents), style = MaterialTheme.typography.labelLarge)
                Text(
                    text = if (running > 0) "$running running · ${subagents.size}" else "${subagents.size} tracked",
                    style = MaterialTheme.typography.labelSmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
                Spacer(Modifier.weight(1f))
                IconButton(
                    onClick = onOpenHub,
                    modifier = Modifier.size(AragentDimensTokens.touchTarget),
                ) {
                    Icon(
                        imageVector = AragentIcons.Outlined.Groups,
                        contentDescription = stringResource(R.string.all_subagents),
                        tint = MaterialTheme.colorScheme.onSurfaceVariant,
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
                LazyColumn(
                    modifier = Modifier
                        .fillMaxWidth()
                        .heightIn(max = 240.dp),
                    verticalArrangement = Arrangement.spacedBy(2.dp),
                ) {
                    items(
                        items = subagents,
                        key = { it.id },
                        contentType = { "subagent-row" },
                    ) { subagent ->
                        SubagentRow(
                            subagent = subagent,
                            onOpenTranscript = onOpenTranscript,
                        )
                    }
                }
            }
        }
    }
}

@Composable
internal fun SubagentRow(
    subagent: SubagentItem,
    onOpenTranscript: (String) -> Unit,
) {
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .heightIn(min = AragentDimensTokens.touchTarget)
            .semantics { role = Role.Button }
            .clickable { onOpenTranscript(subagent.id) }
            .padding(vertical = 2.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(6.dp),
    ) {
        if (subagent.running) {
            CircularProgressIndicator(
                modifier = Modifier.size(13.dp),
                strokeWidth = 2.dp,
            )
        } else {
            Icon(
                imageVector = if (subagent.status == "error") AragentIcons.Outlined.ErrorOutline else Icons.Outlined.CheckCircle,
                contentDescription = null,
                tint = if (subagent.status == "error") {
                    MaterialTheme.colorScheme.error
                } else {
                    LocalStatusColors.current.success
                },
                modifier = Modifier.size(14.dp),
            )
        }
        Text(
            text = subagent.name,
            style = MaterialTheme.typography.labelMedium,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
        )
        Text(
            text = subagent.status,
            style = MaterialTheme.typography.labelSmall,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
        )
        if (subagent.message.isNotBlank()) {
            Text(
                text = subagent.message,
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
                modifier = Modifier.weight(1f),
            )
        } else {
            Spacer(Modifier.weight(1f))
        }
        Icon(
            imageVector = AragentIcons.Outlined.History,
            contentDescription = stringResource(R.string.open_transcript),
            tint = MaterialTheme.colorScheme.onSurfaceVariant,
            modifier = Modifier.size(14.dp),
        )
    }
}

@OptIn(ExperimentalFoundationApi::class)
@Composable
internal fun TodoTrackerBanner(
    phases: List<RpcTodoPhase>,
    onUpdate: (List<RpcTodoPhase>) -> Unit = {},
) {
    var expanded by rememberSaveable { mutableStateOf(false) }
    var menuTarget by remember { mutableStateOf<Pair<Int, Int>?>(null) }
    var addTaskPhase by remember { mutableStateOf<Int?>(null) }
    var addTaskText by remember { mutableStateOf("") }
    val tasks = phases.flatMap { it.tasks }
    val completed = tasks.count { it.status == "completed" }
    val active = tasks.count { it.status == "in_progress" }
    Surface(
        color = MaterialTheme.colorScheme.surfaceContainerLow,
        tonalElevation = 1.dp,
        modifier = Modifier.fillMaxWidth(),
    ) {
        Column(
            modifier = Modifier.padding(horizontal = 12.dp, vertical = 6.dp),
            verticalArrangement = Arrangement.spacedBy(4.dp),
        ) {
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .semantics { role = Role.Button }
                    .clickable { expanded = !expanded },
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(6.dp),
            ) {
                Icon(
                    imageVector = AragentIcons.Outlined.Checklist,
                    contentDescription = null,
                    tint = MaterialTheme.colorScheme.primary,
                    modifier = Modifier.size(16.dp),
                )
                Text(stringResource(R.string.todo), style = MaterialTheme.typography.labelLarge)
                Text(
                    text = buildString {
                        append("$completed/${tasks.size} done")
                        if (active > 0) append(" · $active active")
                        append(" · ${phases.size} phase${if (phases.size == 1) "" else "s"}")
                    },
                    style = MaterialTheme.typography.labelSmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
                val activeTask = tasks.firstOrNull { it.status == "in_progress" }
                if (!expanded && activeTask != null) {
                    Text(
                        text = activeTask.content,
                        style = MaterialTheme.typography.labelSmall,
                        color = MaterialTheme.colorScheme.primary,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                        modifier = Modifier.weight(1f),
                    )
                } else {
                    Spacer(Modifier.weight(1f))
                }
                Icon(
                    imageVector = if (expanded) AragentIcons.Outlined.ExpandLess else AragentIcons.Outlined.ExpandMore,
                    contentDescription = null,
                    tint = MaterialTheme.colorScheme.onSurfaceVariant,
                    modifier = Modifier.size(16.dp),
                )
            }
            AnimatedVisibility(visible = expanded) {
                LazyColumn(
                    modifier = Modifier
                        .fillMaxWidth()
                        .heightIn(max = 320.dp),
                    verticalArrangement = Arrangement.spacedBy(6.dp),
                ) {
                    phases.forEachIndexed { phaseIndex, phase ->
                        item(
                            key = "todo-phase-$phaseIndex-${phase.name}",
                            contentType = "todo-phase",
                        ) {
                            Row(
                                modifier = Modifier.fillMaxWidth(),
                                verticalAlignment = Alignment.CenterVertically,
                                horizontalArrangement = Arrangement.SpaceBetween,
                            ) {
                                Text(
                                    text = phase.name,
                                    style = MaterialTheme.typography.labelMedium,
                                    color = MaterialTheme.colorScheme.primary,
                                )
                                TextButton(
                                    onClick = {
                                        addTaskText = ""
                                        addTaskPhase = phaseIndex
                                    },
                                ) { Text(stringResource(R.string.add_task), style = MaterialTheme.typography.labelSmall) }
                            }
                        }
                        itemsIndexed(
                            items = phase.tasks,
                            key = { taskIndex, _ -> "todo-task-$phaseIndex-$taskIndex" },
                            contentType = { _, _ -> "todo-task" },
                        ) { taskIndex, task ->
                            TodoTaskRow(
                                task = task,
                                onLongPress = { menuTarget = phaseIndex to taskIndex },
                            )
                        }
                    }
                }
            }
        }
    }

    menuTarget?.let { (phaseIndex, taskIndex) ->
        val task = phases.getOrNull(phaseIndex)?.tasks?.getOrNull(taskIndex)
        if (task != null) {
            AlertDialog(
                onDismissRequest = { menuTarget = null },
                title = { Text(stringResource(R.string.update_task)) },
                text = {
                    Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
                        Text(task.content, style = MaterialTheme.typography.bodyMedium)
                        Text(
                            "Long-press a task to start, complete, drop or remove it.",
                            style = MaterialTheme.typography.bodySmall,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                        )
                    }
                },
                confirmButton = {
                    TextButton(
                        onClick = {
                            onUpdate(
                                phases.mapIndexed { pIndex, phase ->
                                    if (pIndex != phaseIndex) {
                                        phase
                                    } else {
                                        phase.copy(
                                            tasks = phase.tasks.mapIndexed { tIndex, item ->
                                                if (tIndex == taskIndex) item.copy(status = "in_progress") else item
                                            },
                                        )
                                    }
                                },
                            )
                            menuTarget = null
                        },
                    ) { Text(stringResource(R.string.start)) }
                },
                dismissButton = {
                    Row {
                        TextButton(
                            onClick = {
                                onUpdate(
                                    phases.mapIndexed { pIndex, phase ->
                                        if (pIndex != phaseIndex) {
                                            phase
                                        } else {
                                            phase.copy(
                                                tasks = phase.tasks.mapIndexed { tIndex, item ->
                                                    if (tIndex == taskIndex) item.copy(status = "completed") else item
                                                },
                                            )
                                        }
                                    },
                                )
                                menuTarget = null
                            },
                        ) { Text(stringResource(R.string.done)) }
                        TextButton(
                            onClick = {
                                onUpdate(
                                    phases.mapIndexed { pIndex, phase ->
                                        if (pIndex != phaseIndex) {
                                            phase
                                        } else {
                                            phase.copy(
                                                tasks = phase.tasks.mapIndexed { tIndex, item ->
                                                    if (tIndex == taskIndex) item.copy(status = "abandoned") else item
                                                },
                                            )
                                        }
                                    },
                                )
                                menuTarget = null
                            },
                        ) { Text(stringResource(R.string.drop)) }
                        TextButton(
                            onClick = {
                                onUpdate(
                                    phases.mapIndexed { pIndex, phase ->
                                        if (pIndex != phaseIndex) {
                                            phase
                                        } else {
                                            phase.copy(
                                                tasks = phase.tasks.filterIndexed { tIndex, _ -> tIndex != taskIndex },
                                            )
                                        }
                                    },
                                )
                                menuTarget = null
                            },
                        ) { Text(stringResource(R.string.remove)) }
                    }
                },
            )
        }
    }

    addTaskPhase?.let { phaseIndex ->
        AlertDialog(
            onDismissRequest = { addTaskPhase = null },
            title = { Text(stringResource(R.string.add_task)) },
            text = {
                OutlinedTextField(
                    value = addTaskText,
                    onValueChange = { addTaskText = it },
                    singleLine = true,
                    label = { Text(stringResource(R.string.task)) },
                    modifier = Modifier.fillMaxWidth(),
                )
            },
            confirmButton = {
                TextButton(
                    onClick = {
                        val content = addTaskText.trim()
                        if (content.isNotEmpty()) {
                            onUpdate(
                                phases.mapIndexed { pIndex, phase ->
                                    if (pIndex != phaseIndex) {
                                        phase
                                    } else {
                                        phase.copy(tasks = phase.tasks + RpcTodoItem(content = content))
                                    }
                                },
                            )
                        }
                        addTaskPhase = null
                    },
                    enabled = addTaskText.isNotBlank(),
                ) { Text(stringResource(R.string.add)) }
            },
            dismissButton = {
                TextButton(onClick = { addTaskPhase = null }) { Text(stringResource(R.string.cancel)) }
            },
        )
    }
}

@OptIn(ExperimentalFoundationApi::class)
@Composable
private fun TodoTaskRow(task: RpcTodoItem, onLongPress: () -> Unit = {}) {
    val statusColor = when (task.status) {
        "completed" -> LocalStatusColors.current.success
        "in_progress" -> MaterialTheme.colorScheme.primary
        "blocked" -> MaterialTheme.colorScheme.error
        "abandoned" -> MaterialTheme.colorScheme.onSurfaceVariant
        else -> MaterialTheme.colorScheme.onSurfaceVariant
    }
    Column(verticalArrangement = Arrangement.spacedBy(1.dp)) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .combinedClickable(onClick = {}, onLongClick = onLongPress),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(6.dp),
        ) {
            when (task.status) {
                "in_progress" -> CircularProgressIndicator(
                    modifier = Modifier.size(12.dp),
                    strokeWidth = 2.dp,
                )
                "completed" -> Icon(
                    imageVector = Icons.Outlined.CheckCircle,
                    contentDescription = null,
                    tint = statusColor,
                    modifier = Modifier.size(14.dp),
                )
                "blocked" -> Icon(
                    imageVector = AragentIcons.Outlined.ErrorOutline,
                    contentDescription = null,
                    tint = statusColor,
                    modifier = Modifier.size(14.dp),
                )
                "abandoned" -> Icon(
                    imageVector = Icons.Outlined.Close,
                    contentDescription = null,
                    tint = statusColor,
                    modifier = Modifier.size(14.dp),
                )
                else -> Icon(
                    imageVector = Icons.Outlined.CheckCircle,
                    contentDescription = null,
                    tint = MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = 0.35f),
                    modifier = Modifier.size(14.dp),
                )
            }
            Text(
                text = task.content,
                style = MaterialTheme.typography.bodySmall,
                color = if (task.status == "completed") {
                    MaterialTheme.colorScheme.onSurfaceVariant
                } else {
                    MaterialTheme.colorScheme.onSurface
                },
                modifier = Modifier.weight(1f),
            )
            Text(
                text = task.status.replace('_', ' '),
                style = MaterialTheme.typography.labelSmall,
                color = statusColor,
            )
            IconButton(
                onClick = onLongPress,
                modifier = Modifier.size(AragentDimensTokens.touchTarget),
            ) {
                Icon(
                    imageVector = Icons.Outlined.MoreVert,
                    contentDescription = stringResource(R.string.todo_task_actions),
                    tint = MaterialTheme.colorScheme.onSurfaceVariant,
                    modifier = Modifier.size(16.dp),
                )
            }
        }
        task.blocker?.takeIf { it.isNotBlank() }?.let { blocker ->
            Text(
                text = stringResource(R.string.blocked_reason, blocker),
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.error,
                modifier = Modifier.padding(start = 20.dp),
            )
        }
    }
}

