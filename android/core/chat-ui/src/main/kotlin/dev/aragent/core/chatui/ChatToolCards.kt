package dev.aragent.core.chatui

import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.core.RepeatMode
import androidx.compose.animation.core.animateFloat
import androidx.compose.animation.core.infiniteRepeatable
import androidx.compose.animation.core.rememberInfiniteTransition
import androidx.compose.animation.core.tween
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.Build
import androidx.compose.material.icons.outlined.Check
import androidx.compose.material.icons.outlined.CheckCircle
import androidx.compose.material.icons.outlined.Info
import androidx.compose.material.icons.outlined.Search
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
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
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.platform.LocalClipboardManager
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.text.withStyle
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import dev.aragent.core.ui.AragentDimensTokens
import dev.aragent.core.ui.AragentIcons
import dev.aragent.core.ui.AragentMono
import dev.aragent.core.ui.CodeBlockCard
import dev.aragent.core.ui.LocalStatusColors

private const val MAX_ARG_LINES = 10
private const val MAX_CHANGE_LINES = 200
private const val MAX_OUTPUT_PREVIEW_LINES = 8
private const val COLLAPSED_PREVIEW_MAX_LINES = 5
private val COLLAPSED_PREVIEW_MAX_HEIGHT = 150.dp

private val SHELL_TOOL_NAMES = setOf("bash", "shell")
private val PATCH_TOOL_NAMES = setOf("edit", "apply_patch", "patch", "str_replace")
private val TRIVIAL_OK_TOOL_NAMES = setOf("write", "edit", "apply_patch", "eval")
private val HIDDEN_ARG_KEYS = setOf(
    "content", "newText", "new_string", "new_text", "new", "newStr",
    "oldText", "old_string", "old_text", "old", "oldStr",
    "code", "input", "patch", "diff", "cells", "__partialJson",
)

@Composable
fun ToolExecutionCard(
    tool: ToolRun,
    showTimestamp: Boolean = true,
) {
    var expanded by rememberSaveable(tool.id) { mutableStateOf(false) }
    val statusColors = LocalStatusColors.current
    val icon = toolIconFor(tool.name)
    val time = remember(showTimestamp, tool.createdAt) {
        if (showTimestamp) formatChatTime(tool.createdAt) else null
    }
    val benign = tool.isBenignSkip()
    val failed = tool.isError && !benign
    val presentation = remember(tool.name, tool.args, tool.argsSummary) {
        buildToolPresentation(tool)
    }
    val toolNameLower = tool.name.lowercase()
    val parsedArgs = remember(tool.name, tool.args) {
        parseToolArgs(tool.args.trim())
    }
    val actionTarget = remember(tool.name, tool.args, tool.argsSummary, presentation.primaryTarget) {
        actionTargetFor(tool, toolNameLower, parsedArgs, presentation)
    }
    val actionTitle = if (actionTarget.isBlank()) {
        tool.name
    } else {
        when (toolNameLower) {
            "read" -> stringResource(R.string.tool_action_read, actionTarget)
            "write" -> stringResource(R.string.tool_action_write, actionTarget)
            "edit", "apply_patch", "patch", "str_replace" ->
                stringResource(R.string.tool_action_edit, actionTarget)
            "bash", "shell" -> stringResource(R.string.tool_action_run, actionTarget)
            "glob", "grep", "web_search" ->
                stringResource(R.string.tool_action_search, actionTarget)
            else -> "${tool.name} $actionTarget"
        }
    }
    val showOutput = tool.output.isNotBlank() && !(
        toolNameLower in TRIVIAL_OK_TOOL_NAMES &&
            !failed &&
            !tool.running &&
            tool.output.length <= 4 &&
            tool.output.trim().equals("ok", ignoreCase = true)
        )
    val toolNameColor = when {
        failed -> MaterialTheme.colorScheme.error
        benign -> MaterialTheme.colorScheme.onSurfaceVariant
        else -> MaterialTheme.colorScheme.primary
    }
    val runningAlpha = rememberRunningTitleAlpha(tool.running)
    val titleColor = toolNameColor.copy(alpha = runningAlpha)
    val containerColor = if (failed) {
        MaterialTheme.colorScheme.errorContainer.copy(alpha = 0.28f)
    } else {
        MaterialTheme.colorScheme.surfaceContainerLow
    }
    val border = if (failed) {
        BorderStroke(1.dp, MaterialTheme.colorScheme.error.copy(alpha = 0.35f))
    } else {
        null
    }

    Surface(
        color = containerColor,
        shape = MaterialTheme.shapes.small,
        border = border,
        modifier = Modifier.fillMaxWidth(),
    ) {
        Column(modifier = Modifier.fillMaxWidth()) {
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .heightIn(min = AragentDimensTokens.touchTarget)
                    .clickable { expanded = !expanded }
                    .padding(start = 12.dp, end = 12.dp, top = 6.dp, bottom = 6.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                Icon(
                    imageVector = icon,
                    contentDescription = null,
                    tint = toolNameColor,
                    modifier = Modifier.size(16.dp),
                )
                Text(
                    text = actionTitle,
                    style = MaterialTheme.typography.labelLarge,
                    color = titleColor,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.weight(1f),
                )
                if (failed) {
                    Text(
                        text = stringResource(R.string.tool_error),
                        style = MaterialTheme.typography.labelSmall,
                        color = MaterialTheme.colorScheme.error,
                        maxLines = 1,
                    )
                }
                if (tool.truncated) {
                    Text(
                        text = stringResource(R.string.tool_truncated),
                        style = MaterialTheme.typography.labelSmall,
                        color = statusColors.warning,
                        maxLines = 1,
                    )
                }
                if (time != null) {
                    Text(
                        text = time,
                        style = MaterialTheme.typography.labelSmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                        maxLines = 1,
                    )
                }
                when {
                    tool.running -> CircularProgressIndicator(
                        modifier = Modifier.size(14.dp),
                        strokeWidth = 2.dp,
                    )
                    failed -> Icon(
                        imageVector = AragentIcons.Outlined.ErrorOutline,
                        contentDescription = stringResource(R.string.failed),
                        tint = MaterialTheme.colorScheme.error,
                        modifier = Modifier.size(15.dp),
                    )
                    benign -> Icon(
                        imageVector = Icons.Outlined.Info,
                        contentDescription = stringResource(R.string.interrupted),
                        tint = MaterialTheme.colorScheme.onSurfaceVariant,
                        modifier = Modifier.size(15.dp),
                    )
                    else -> Icon(
                        imageVector = Icons.Outlined.CheckCircle,
                        contentDescription = stringResource(R.string.completed),
                        tint = statusColors.success,
                        modifier = Modifier.size(15.dp),
                    )
                }
                Icon(
                    imageVector = if (expanded) {
                        AragentIcons.Outlined.ExpandLess
                    } else {
                        AragentIcons.Outlined.ExpandMore
                    },
                    contentDescription = stringResource(
                        if (expanded) R.string.tool_collapse_details else R.string.tool_expand_details,
                    ),
                    tint = MaterialTheme.colorScheme.onSurfaceVariant,
                    modifier = Modifier.size(16.dp),
                )
            }

            AnimatedVisibility(visible = !expanded) {
                CollapsedToolPreview(
                    tool = tool,
                    presentation = presentation,
                    toolNameLower = toolNameLower,
                    isError = failed,
                )
            }

            AnimatedVisibility(visible = expanded) {
                Column(
                    modifier = Modifier
                        .fillMaxWidth()
                        .padding(start = 12.dp, end = 12.dp, bottom = 10.dp),
                    verticalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    ToolArgsBlock(
                        lines = presentation.argLines,
                        omittedArgCount = presentation.omittedArgCount,
                        primaryTarget = presentation.primaryTarget,
                        toolId = tool.id,
                    )
                    presentation.change?.let { change ->
                        ToolChangeBlock(change = change, toolId = tool.id)
                    }
                    when {
                        showOutput -> ToolOutputBlock(
                            output = tool.output,
                            isError = failed,
                            tail = toolNameLower in SHELL_TOOL_NAMES,
                            toolId = tool.id,
                        )
                        tool.running -> Text(
                            text = stringResource(R.string.tool_running),
                            style = MaterialTheme.typography.labelSmall,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                        )
                        tool.output.isBlank() -> Text(
                            text = stringResource(R.string.tool_no_output),
                            style = MaterialTheme.typography.labelSmall,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                        )
                        else -> Unit
                    }
                    if (presentation.rawArgs.isNotBlank()) {
                        ToolRawDetails(rawArgs = presentation.rawArgs, toolId = tool.id)
                    }
                }
            }
        }
    }
}

@Composable
private fun rememberRunningTitleAlpha(running: Boolean): Float {
    if (!running) return 1f
    val transition = rememberInfiniteTransition(label = "tool-running-title")
    val alpha by transition.animateFloat(
        initialValue = 0.55f,
        targetValue = 1f,
        animationSpec = infiniteRepeatable(
            animation = tween(durationMillis = 750),
            repeatMode = RepeatMode.Reverse,
        ),
        label = "tool-running-title-alpha",
    )
    return alpha
}

/**
 * Collapsed card preview. The preview is bounded to [COLLAPSED_PREVIEW_MAX_HEIGHT]
 * with deterministic line budgets: the raw command/args region takes ~30% of the
 * bounded height (at most 2 lines) and the output region takes ~70% (at most
 * [COLLAPSED_PREVIEW_MAX_LINES] lines, tail-biased for shell tools).
 */
@Composable
private fun CollapsedToolPreview(
    tool: ToolRun,
    presentation: ToolPresentation,
    toolNameLower: String,
    isError: Boolean,
) {
    val isShell = toolNameLower in SHELL_TOOL_NAMES
    val rawPreview = remember(tool.name, tool.args, toolNameLower, presentation.primaryTarget, presentation.summary) {
        when {
            isShell -> {
                val command = presentation.primaryTarget.ifBlank {
                    compactSingleLine(tool.args, 240)
                }
                if (command.isNotBlank()) "$ $command" else ""
            }
            else -> compactSingleLine(tool.args, 240).ifBlank { presentation.summary }
        }
    }
    val trimmedOutput = remember(tool.output) { tool.output.trimEnd('\n') }
    val outputPreview = remember(trimmedOutput, isShell) {
        when {
            trimmedOutput.isEmpty() -> LinePreview(emptyList(), 0)
            isShell -> tailLinePreview(trimmedOutput, COLLAPSED_PREVIEW_MAX_LINES)
            else -> headLinePreview(trimmedOutput, COLLAPSED_PREVIEW_MAX_LINES)
        }
    }
    val outputColor = if (isError) MaterialTheme.colorScheme.error else MaterialTheme.colorScheme.onSurface
    Surface(
        color = MaterialTheme.colorScheme.surfaceContainer,
        shape = MaterialTheme.shapes.small,
        modifier = Modifier
            .fillMaxWidth()
            .padding(start = 12.dp, end = 12.dp, bottom = 8.dp),
    ) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .heightIn(max = COLLAPSED_PREVIEW_MAX_HEIGHT),
        ) {
            Box(
                modifier = Modifier
                    .fillMaxWidth()
                    .weight(0.3f, fill = false)
                    .padding(horizontal = 8.dp, vertical = 4.dp),
            ) {
                SelectionContainer {
                    Text(
                        text = rawPreview.ifBlank { tool.name },
                        style = AragentMono.label,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                        maxLines = 2,
                        overflow = TextOverflow.Ellipsis,
                        modifier = Modifier.fillMaxWidth(),
                    )
                }
            }
            Surface(
                color = if (isError) {
                    MaterialTheme.colorScheme.errorContainer.copy(alpha = 0.2f)
                } else {
                    MaterialTheme.colorScheme.surfaceContainerHigh
                },
                modifier = Modifier
                    .fillMaxWidth()
                    .weight(0.7f, fill = false),
            ) {
                Box(
                    modifier = Modifier
                        .fillMaxWidth()
                        .verticalScroll(rememberScrollState())
                        .padding(horizontal = 8.dp, vertical = 4.dp),
                ) {
                    when {
                        tool.running && trimmedOutput.isEmpty() -> Text(
                            text = stringResource(R.string.tool_running),
                            style = MaterialTheme.typography.labelSmall,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                        )
                        trimmedOutput.isEmpty() -> Text(
                            text = stringResource(R.string.tool_no_output),
                            style = MaterialTheme.typography.labelSmall,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                        )
                        else -> SelectionContainer {
                            Column(modifier = Modifier.horizontalScroll(rememberScrollState())) {
                                outputPreview.lines.forEach { line ->
                                    Text(
                                        text = line.ifEmpty { " " },
                                        style = AragentMono.label.copy(lineHeight = 16.sp),
                                        color = outputColor,
                                        softWrap = false,
                                    )
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

private fun actionTargetFor(
    tool: ToolRun,
    toolName: String,
    args: Map<String, JsonValue>?,
    presentation: ToolPresentation,
): String {
    val path = args?.let { firstString(it, "path", "file_path", "file", "filename") }
    val command = args?.let { firstString(it, "command", "cmd", "script") }
    val pattern = args?.let { firstString(it, "pattern", "query") }
    val url = args?.let { firstString(it, "url") }
    val patchText = args?.let { firstCodeString(it, "input", "patch", "diff") }
    return when (toolName) {
        "read", "write", "edit", "apply_patch", "patch", "str_replace", "create", "delete" ->
            path ?: pathFromPatch(patchText ?: tool.args) ?: presentation.primaryTarget
        "bash", "shell" ->
            command ?: compactSingleLine(tool.args, 160).ifBlank { presentation.primaryTarget }
        "glob", "grep", "web_search" -> pattern ?: presentation.primaryTarget
        else -> url ?: presentation.primaryTarget.ifBlank { tool.argsSummary }
    }
}

@Composable
private fun ToolArgsBlock(
    lines: List<ToolArgLine>,
    omittedArgCount: Int,
    primaryTarget: String,
    toolId: String,
) {
    if (lines.isEmpty() && omittedArgCount == 0) return
    val keyColor = MaterialTheme.colorScheme.onSurfaceVariant
    val valueColor = MaterialTheme.colorScheme.onSurface
    Surface(
        color = MaterialTheme.colorScheme.surfaceContainer,
        shape = MaterialTheme.shapes.small,
        modifier = Modifier.fillMaxWidth(),
    ) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .padding(horizontal = 8.dp, vertical = 6.dp),
            verticalArrangement = Arrangement.spacedBy(3.dp),
        ) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                Text(
                    text = stringResource(R.string.tool_args),
                    style = MaterialTheme.typography.labelMedium,
                    color = MaterialTheme.colorScheme.primary,
                    modifier = Modifier.weight(1f),
                )
                if (primaryTarget.isNotBlank()) {
                    CopyIconButton(
                        text = primaryTarget,
                        description = stringResource(R.string.tool_copy_value),
                        stateKey = "$toolId:arg-copy",
                    )
                }
            }
            lines.forEach { line ->
                Text(
                    text = buildAnnotatedString {
                        withStyle(SpanStyle(color = keyColor)) { append(line.key) }
                        withStyle(SpanStyle(color = keyColor)) { append(": ") }
                        withStyle(SpanStyle(color = valueColor)) { append(line.value) }
                    },
                    style = AragentMono.body,
                    maxLines = 2,
                    overflow = TextOverflow.Ellipsis,
                )
            }
            if (omittedArgCount > 0) {
                Text(
                    text = stringResource(R.string.tool_more_args, omittedArgCount),
                    style = MaterialTheme.typography.labelSmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }
        }
    }
}

@Composable
private fun ToolChangeBlock(
    change: ChangePreview,
    toolId: String,
) {
    var showFull by rememberSaveable(toolId, "change") { mutableStateOf(false) }
    val collapsed = remember(change.lines) { compactChangeLines(change.lines) }
    val visible = if (showFull) change.lines else collapsed
    val hasMore = change.totalLines > collapsed.size
    val statusColors = LocalStatusColors.current
    val label = when (change.kind) {
        ChangeSectionKind.Content -> stringResource(R.string.tool_content)
        ChangeSectionKind.Changes -> stringResource(R.string.tool_changes)
        ChangeSectionKind.Code -> stringResource(R.string.tool_code)
    }
    val scrollModifier = if (showFull) {
        Modifier
            .heightIn(max = 260.dp)
            .verticalScroll(rememberScrollState())
    } else {
        Modifier
    }

    Surface(
        color = MaterialTheme.colorScheme.surfaceContainerHigh,
        shape = MaterialTheme.shapes.small,
        modifier = Modifier.fillMaxWidth(),
    ) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .padding(horizontal = 8.dp, vertical = 6.dp),
            verticalArrangement = Arrangement.spacedBy(4.dp),
        ) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                Text(
                    text = label,
                    style = MaterialTheme.typography.labelMedium,
                    color = MaterialTheme.colorScheme.primary,
                    modifier = Modifier.weight(1f),
                )
                CopyIconButton(
                    text = change.rawText,
                    description = stringResource(R.string.tool_copy_changes),
                    stateKey = "$toolId:change-copy",
                )
            }
            Box(
                modifier = Modifier
                    .fillMaxWidth()
                    .then(scrollModifier),
            ) {
                SelectionContainer {
                    Column(modifier = Modifier.horizontalScroll(rememberScrollState())) {
                        visible.forEach { line ->
                            val text = when (line.kind) {
                                ChangeKind.Added -> "+ ${line.text}"
                                ChangeKind.Removed -> "- ${line.text}"
                                ChangeKind.Header -> line.text
                                ChangeKind.Context -> line.text
                            }
                            val color = when (line.kind) {
                                ChangeKind.Added -> statusColors.success
                                ChangeKind.Removed -> MaterialTheme.colorScheme.error
                                ChangeKind.Header -> MaterialTheme.colorScheme.primary
                                ChangeKind.Context -> MaterialTheme.colorScheme.onSurface
                            }
                            Text(
                                text = text.ifEmpty { " " },
                                style = AragentMono.label.copy(lineHeight = 16.sp),
                                color = color,
                                softWrap = false,
                            )
                        }
                    }
                }
            }
            if (hasMore) {
                Row(
                    modifier = Modifier
                        .fillMaxWidth()
                        .heightIn(min = AragentDimensTokens.touchTarget)
                        .clickable { showFull = !showFull }
                        .padding(vertical = 2.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Text(
                        text = stringResource(if (showFull) R.string.tool_show_less else R.string.tool_show_all),
                        style = MaterialTheme.typography.labelSmall,
                        color = MaterialTheme.colorScheme.primary,
                    )
                    Spacer(Modifier.weight(1f))
                    if (!showFull) {
                        Text(
                            text = stringResource(R.string.tool_more_lines, change.totalLines - collapsed.size),
                            style = MaterialTheme.typography.labelSmall,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                        )
                    }
                }
            }
            if (showFull && change.totalLines > change.lines.size) {
                Text(
                    text = stringResource(R.string.tool_more_lines, change.totalLines - change.lines.size),
                    style = MaterialTheme.typography.labelSmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }
        }
    }
}

@Composable
private fun ToolOutputBlock(
    output: String,
    isError: Boolean,
    tail: Boolean,
    toolId: String,
) {
    var showFull by rememberSaveable(toolId, "output") { mutableStateOf(false) }
    val trimmed = remember(output) { output.trimEnd('\n') }
    val preview = remember(trimmed, tail) {
        when {
            trimmed.isEmpty() -> LinePreview(emptyList(), 0)
            tail -> tailLinePreview(trimmed, MAX_OUTPUT_PREVIEW_LINES)
            else -> headLinePreview(trimmed, MAX_OUTPUT_PREVIEW_LINES)
        }
    }
    val omitted = (preview.total - preview.lines.size).coerceAtLeast(0)
    val hasMore = omitted > 0
    val textColor = if (isError) MaterialTheme.colorScheme.error else MaterialTheme.colorScheme.onSurface
    val containerColor = if (isError) {
        MaterialTheme.colorScheme.errorContainer.copy(alpha = 0.2f)
    } else {
        MaterialTheme.colorScheme.surfaceContainerHigh
    }
    val scrollModifier = if (showFull) {
        Modifier
            .heightIn(max = 260.dp)
            .verticalScroll(rememberScrollState())
    } else {
        Modifier
    }

    Surface(
        color = containerColor,
        shape = MaterialTheme.shapes.small,
        modifier = Modifier.fillMaxWidth(),
    ) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .padding(horizontal = 8.dp, vertical = 6.dp),
            verticalArrangement = Arrangement.spacedBy(4.dp),
        ) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                Text(
                    text = stringResource(
                        if (isError) R.string.tool_error_output else R.string.tool_output,
                    ),
                    style = MaterialTheme.typography.labelMedium,
                    color = if (isError) MaterialTheme.colorScheme.error else MaterialTheme.colorScheme.primary,
                    modifier = Modifier.weight(1f),
                )
                CopyIconButton(
                    text = output,
                    description = stringResource(R.string.tool_copy_output),
                    stateKey = "$toolId:output-copy",
                )
            }
            if (trimmed.isEmpty()) {
                Text(
                    text = stringResource(R.string.tool_no_output),
                    style = MaterialTheme.typography.labelSmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            } else {
                Box(
                    modifier = Modifier
                        .fillMaxWidth()
                        .then(scrollModifier),
                ) {
                    SelectionContainer {
                        if (showFull) {
                            Text(
                                text = trimmed,
                                style = AragentMono.label.copy(lineHeight = 16.sp),
                                color = textColor,
                                softWrap = false,
                                modifier = Modifier.horizontalScroll(rememberScrollState()),
                            )
                        } else {
                            Column(modifier = Modifier.horizontalScroll(rememberScrollState())) {
                                preview.lines.forEach { line ->
                                    Text(
                                        text = line.ifEmpty { " " },
                                        style = AragentMono.label.copy(lineHeight = 16.sp),
                                        color = textColor,
                                        softWrap = false,
                                    )
                                }
                            }
                        }
                    }
                }
                if (hasMore) {
                    Row(
                        modifier = Modifier
                            .fillMaxWidth()
                            .heightIn(min = AragentDimensTokens.touchTarget)
                            .clickable { showFull = !showFull }
                            .padding(vertical = 2.dp),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        Text(
                            text = stringResource(if (showFull) R.string.tool_show_less else R.string.tool_show_all),
                            style = MaterialTheme.typography.labelSmall,
                            color = MaterialTheme.colorScheme.primary,
                        )
                        Spacer(Modifier.weight(1f))
                        if (!showFull) {
                            Text(
                                text = if (tail) {
                                    stringResource(R.string.tool_earlier_lines, omitted)
                                } else {
                                    stringResource(R.string.tool_more_lines, omitted)
                                },
                                style = MaterialTheme.typography.labelSmall,
                                color = MaterialTheme.colorScheme.onSurfaceVariant,
                            )
                        }
                    }
                }
            }
        }
    }
}

@Composable
private fun ToolRawDetails(
    rawArgs: String,
    toolId: String,
) {
    var showRaw by rememberSaveable(toolId, "raw") { mutableStateOf(false) }
    Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .heightIn(min = AragentDimensTokens.touchTarget)
                .clickable { showRaw = !showRaw }
                .padding(vertical = 2.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(6.dp),
        ) {
            Icon(
                imageVector = if (showRaw) {
                    AragentIcons.Outlined.ExpandLess
                } else {
                    AragentIcons.Outlined.ExpandMore
                },
                contentDescription = null,
                tint = MaterialTheme.colorScheme.onSurfaceVariant,
                modifier = Modifier.size(15.dp),
            )
            Text(
                text = stringResource(R.string.tool_details),
                style = MaterialTheme.typography.labelMedium,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
        }
        AnimatedVisibility(visible = showRaw) {
            CodeBlockCard(code = rawArgs, language = "args")
        }
    }
}

@Composable
private fun CopyIconButton(
    text: String,
    description: String,
    stateKey: String,
    modifier: Modifier = Modifier,
) {
    var copied by rememberSaveable(stateKey) { mutableStateOf(false) }
    @Suppress("DEPRECATION")
    val clipboard = LocalClipboardManager.current
    IconButton(
        onClick = {
            clipboard.setText(AnnotatedString(text))
            copied = true
        },
        modifier = modifier.size(AragentDimensTokens.touchTarget),
    ) {
        Icon(
            imageVector = if (copied) Icons.Outlined.Check else AragentIcons.Outlined.ContentCopy,
            contentDescription = if (copied) stringResource(R.string.tool_copied) else description,
            tint = if (copied) {
                LocalStatusColors.current.success
            } else {
                MaterialTheme.colorScheme.onSurfaceVariant
            },
            modifier = Modifier.size(15.dp),
        )
    }
}

private fun toolIconFor(name: String): ImageVector = when (name.lowercase()) {
    "bash", "shell" -> AragentIcons.Outlined.Terminal
    "read" -> AragentIcons.Outlined.Description
    "write", "edit", "apply_patch" -> AragentIcons.Outlined.EditNote
    "grep", "glob", "web_search" -> Icons.Outlined.Search
    "eval" -> AragentIcons.Outlined.Code
    else -> Icons.Outlined.Build
}

private sealed interface JsonValue {
    data class Str(val value: String) : JsonValue
    data class Scalar(val value: String) : JsonValue
    data class Arr(val items: List<JsonValue>) : JsonValue
    data class Obj(val entries: Map<String, JsonValue>) : JsonValue
}

private class ToolJsonParser(private val source: String) {
    private var pos = 0

    fun parse(): JsonValue? {
        skipWs()
        if (pos >= source.length || source[pos] != '{') return null
        val value = parseValue() ?: return null
        skipWs()
        return if (pos == source.length) value else null
    }

    private fun parseValue(): JsonValue? {
        skipWs()
        if (pos >= source.length) return null
        return when (source[pos]) {
            '{' -> parseObject()
            '[' -> parseArray()
            '"' -> parseString()?.let { JsonValue.Str(it) }
            't' -> if (source.startsWith("true", pos)) {
                pos += 4
                JsonValue.Scalar("true")
            } else {
                null
            }
            'f' -> if (source.startsWith("false", pos)) {
                pos += 5
                JsonValue.Scalar("false")
            } else {
                null
            }
            'n' -> if (source.startsWith("null", pos)) {
                pos += 4
                JsonValue.Scalar("null")
            } else {
                null
            }
            else -> parseNumber()
        }
    }

    private fun parseObject(): JsonValue? {
        pos++
        skipWs()
        val entries = linkedMapOf<String, JsonValue>()
        if (pos < source.length && source[pos] == '}') {
            pos++
            return JsonValue.Obj(entries)
        }
        while (pos < source.length) {
            skipWs()
            if (pos >= source.length || source[pos] != '"') return null
            val key = parseString() ?: return null
            skipWs()
            if (pos >= source.length || source[pos] != ':') return null
            pos++
            val value = parseValue() ?: return null
            entries[key] = value
            skipWs()
            if (pos >= source.length) return null
            when (source[pos]) {
                ',' -> pos++
                '}' -> {
                    pos++
                    return JsonValue.Obj(entries)
                }
                else -> return null
            }
        }
        return null
    }

    private fun parseArray(): JsonValue? {
        pos++
        skipWs()
        val items = ArrayList<JsonValue>()
        if (pos < source.length && source[pos] == ']') {
            pos++
            return JsonValue.Arr(items)
        }
        while (pos < source.length) {
            val value = parseValue() ?: return null
            items += value
            skipWs()
            if (pos >= source.length) return null
            when (source[pos]) {
                ',' -> pos++
                ']' -> {
                    pos++
                    return JsonValue.Arr(items)
                }
                else -> return null
            }
        }
        return null
    }

    private fun parseString(): String? {
        if (pos >= source.length || source[pos] != '"') return null
        pos++
        val builder = StringBuilder()
        while (pos < source.length) {
            val char = source[pos++]
            when (char) {
                '"' -> return builder.toString()
                '\\' -> {
                    if (pos >= source.length) return null
                    when (val escaped = source[pos++]) {
                        '"' -> builder.append('"')
                        '\\' -> builder.append('\\')
                        '/' -> builder.append('/')
                        'b' -> builder.append('\b')
                        'f' -> builder.append('\u000C')
                        'n' -> builder.append('\n')
                        'r' -> builder.append('\r')
                        't' -> builder.append('\t')
                        'u' -> {
                            if (pos + 4 > source.length) return null
                            val code = source.substring(pos, pos + 4).toIntOrNull(16) ?: return null
                            builder.append(code.toChar())
                            pos += 4
                        }
                        else -> builder.append(escaped)
                    }
                }
                else -> builder.append(char)
            }
        }
        return null
    }

    private fun parseNumber(): JsonValue? {
        val start = pos
        while (pos < source.length) {
            val char = source[pos]
            if (!char.isDigit() && char != '-' && char != '+' && char != '.' && char != 'e' && char != 'E') break
            pos++
        }
        if (pos == start) return null
        return JsonValue.Scalar(source.substring(start, pos))
    }

    private fun skipWs() {
        while (pos < source.length && source[pos].isWhitespace()) pos++
    }
}

private data class ToolArgLine(val key: String, val value: String)

private enum class ChangeKind { Added, Removed, Context, Header }

private data class ChangeLine(val text: String, val kind: ChangeKind)

private enum class ChangeSectionKind { Content, Changes, Code }

private data class ChangePreview(
    val kind: ChangeSectionKind,
    val lines: List<ChangeLine>,
    val totalLines: Int,
    val rawText: String,
)

private data class ToolPresentation(
    val summary: String,
    val primaryTarget: String,
    val argLines: List<ToolArgLine>,
    val omittedArgCount: Int,
    val change: ChangePreview?,
    val rawArgs: String,
)

private data class LinePreview(val lines: List<String>, val total: Int)

private data class ChangeLineSet(val lines: List<ChangeLine>, val total: Int)

private fun buildToolPresentation(tool: ToolRun): ToolPresentation {
    val rawArgs = tool.args.trim()
    val args = parseToolArgs(rawArgs)
    val toolName = tool.name.lowercase()
    val primaryTarget = primaryToolTarget(toolName, args, rawArgs)
    val summary = toolSummary(tool, toolName, args, rawArgs, primaryTarget)
    val argLines = ArrayList<ToolArgLine>()
    var omitted = 0
    if (args != null) {
        for ((key, value) in args) {
            if (key in HIDDEN_ARG_KEYS || key.startsWith("__")) continue
            val display = value.displayText()
            if (display.isBlank()) continue
            if (argLines.size >= MAX_ARG_LINES) {
                omitted++
                continue
            }
            argLines += ToolArgLine(key, compactSingleLine(display, 180))
        }
    } else if (rawArgs.isNotBlank()) {
        val key = if (toolName in SHELL_TOOL_NAMES) "command" else "input"
        argLines += ToolArgLine(key, compactSingleLine(rawArgs, 180))
    }
    return ToolPresentation(
        summary = summary,
        primaryTarget = primaryTarget,
        argLines = argLines,
        omittedArgCount = omitted,
        change = buildChangePreview(toolName, args),
        rawArgs = tool.args,
    )
}

private fun primaryToolTarget(
    toolName: String,
    args: Map<String, JsonValue>?,
    rawArgs: String,
): String {
    val path = args?.let { firstString(it, "path", "file_path", "file", "filename") }
    val command = args?.let { firstString(it, "command", "cmd", "script") }
    val pattern = args?.let { firstString(it, "pattern", "query") }
    val url = args?.let { firstString(it, "url") }
    val patchText = args?.let { firstCodeString(it, "input", "patch", "diff") }
    return when (toolName) {
        "read", "write", "edit", "apply_patch", "patch", "create", "delete" ->
            path ?: pathFromPatch(patchText ?: rawArgs) ?: rawArgs.takeIf { it.isNotBlank() }?.let { compactSingleLine(it, 180) }.orEmpty()
        "bash", "shell" ->
            command ?: rawArgs.takeIf { it.isNotBlank() }?.let { compactSingleLine(it, 180) }.orEmpty()
        "glob", "grep" -> path ?: pattern ?: ""
        "eval" -> args?.let { firstString(it, "title") } ?: args?.let { firstString(it, "language") } ?: ""
        "web_search" -> pattern ?: ""
        "web_fetch" -> url ?: ""
        else -> path ?: command ?: pattern ?: url ?: ""
    }
}

private fun toolSummary(
    tool: ToolRun,
    toolName: String,
    args: Map<String, JsonValue>?,
    rawArgs: String,
    primaryTarget: String,
): String {
    val path = args?.let { firstString(it, "path", "file_path", "file", "filename") }
    val pattern = args?.let { firstString(it, "pattern", "query") }
    val combined = if (toolName == "glob" || toolName == "grep") {
        when {
            pattern != null && path != null -> "$pattern  $path"
            pattern != null -> pattern
            path != null -> path
            else -> null
        }
    } else {
        null
    }
    val candidate = combined
        ?: primaryTarget.takeIf { it.isNotBlank() }
        ?: tool.argsSummary.takeIf { it.isNotBlank() }
        ?: rawArgs.takeIf { it.isNotBlank() }
        ?: tool.name
    return compactSingleLine(candidate, 200)
}

private fun buildChangePreview(
    toolName: String,
    args: Map<String, JsonValue>?,
): ChangePreview? {
    val oldText = args?.let { firstCodeString(it, "oldText", "old_string", "old_text", "old", "oldStr") }
    val newText = args?.let { firstCodeString(it, "newText", "new_string", "new_text", "new", "newStr") }
    val content = args?.let { firstCodeString(it, "content", "text") }
    val patch = args?.let { firstCodeString(it, "patch", "diff") }
        ?: (if (toolName in PATCH_TOOL_NAMES) args?.let { firstCodeString(it, "input") } else null)
    val code = args?.let { firstCodeString(it, "code") } ?: evalCellsCode(args)
    return when {
        toolName == "eval" && !code.isNullOrBlank() -> {
            val parsed = textLines(code, ChangeKind.Context)
            ChangePreview(ChangeSectionKind.Code, parsed.lines, parsed.total, code)
        }
        oldText != null || newText != null -> {
            val oldLines = oldText?.let { textLines(it, ChangeKind.Removed) }
            val newLines = newText?.let { textLines(it, ChangeKind.Added) }
            val lines = ArrayList<ChangeLine>()
            if (oldLines != null) lines += oldLines.lines
            if (newLines != null) lines += newLines.lines
            val total = (oldLines?.total ?: 0) + (newLines?.total ?: 0)
            if (total == 0) {
                null
            } else {
                ChangePreview(
                    kind = ChangeSectionKind.Changes,
                    lines = lines,
                    totalLines = total,
                    rawText = newText ?: oldText.orEmpty(),
                )
            }
        }
        !patch.isNullOrBlank() -> {
            val parsed = diffLines(patch)
            if (parsed.total == 0) {
                null
            } else {
                ChangePreview(ChangeSectionKind.Changes, parsed.lines, parsed.total, patch)
            }
        }
        !content.isNullOrBlank() -> {
            val parsed = textLines(content, ChangeKind.Added)
            if (parsed.total == 0) {
                null
            } else {
                ChangePreview(ChangeSectionKind.Content, parsed.lines, parsed.total, content)
            }
        }
        else -> null
    }
}

private fun evalCellsCode(args: Map<String, JsonValue>?): String? {
    val cells = args?.get("cells") as? JsonValue.Arr ?: return null
    val parts = ArrayList<String>(minOf(cells.items.size, 4))
    for (item in cells.items) {
        if (parts.size >= 4) break
        val code = ((item as? JsonValue.Obj)?.entries?.get("code") as? JsonValue.Str)?.value
        if (!code.isNullOrBlank()) parts += code
    }
    return parts.takeIf { it.isNotEmpty() }?.joinToString("\n\n")
}

private fun parseToolArgs(raw: String): Map<String, JsonValue>? {
    if (raw.isEmpty() || raw[0] != '{') return null
    val parsed = ToolJsonParser(raw).parse() as? JsonValue.Obj ?: return null
    return parsed.entries
}

private fun firstString(args: Map<String, JsonValue>, vararg keys: String): String? {
    for (key in keys) {
        val value = (args[key] as? JsonValue.Str)?.value?.trim()
        if (!value.isNullOrEmpty()) return value
    }
    return null
}

/** Verbatim string accessor for code/patch/content previews (no trimming). */
private fun firstCodeString(args: Map<String, JsonValue>, vararg keys: String): String? {
    for (key in keys) {
        val value = (args[key] as? JsonValue.Str)?.value
        if (!value.isNullOrEmpty()) return value
    }
    return null
}

private fun JsonValue.displayText(): String = when (this) {
    is JsonValue.Str -> value
    is JsonValue.Scalar -> value
    is JsonValue.Arr -> "[${items.size} items]"
    is JsonValue.Obj -> "{${entries.size} fields}"
}

private fun compactSingleLine(raw: String, maxChars: Int): String {
    if (raw.isEmpty()) return ""
    val builder = StringBuilder(minOf(raw.length, maxChars + 1))
    var previousWasSpace = false
    for (char in raw) {
        if (builder.length >= maxChars) {
            builder.append('…')
            break
        }
        when (char) {
            '\n', '\r', '\t' -> {
                if (!previousWasSpace && builder.isNotEmpty()) {
                    builder.append(' ')
                    previousWasSpace = true
                }
            }
            else -> {
                builder.append(char)
                previousWasSpace = char == ' '
            }
        }
    }
    return builder.toString().trim()
}

private fun pathFromPatch(raw: String): String? {
    if (raw.isBlank()) return null
    val first = raw.lineSequence().firstOrNull()?.trim().orEmpty()
    if (first.startsWith("[") && first.contains("]")) {
        val end = first.indexOf(']')
        if (end > 1) {
            val inner = first.substring(1, end)
            val hash = inner.indexOf('#')
            val path = if (hash > 0) inner.substring(0, hash) else inner
            if (path.isNotBlank()) return path
        }
    }
    val prefixes = listOf("*** Update File:", "*** Add File:", "*** Delete File:", "+++ b/", "--- a/")
    for (line in raw.lineSequence().take(20)) {
        val trimmed = line.trim()
        for (prefix in prefixes) {
            if (trimmed.startsWith(prefix)) {
                val path = trimmed.removePrefix(prefix).trim()
                if (path.isNotEmpty() && path != "/dev/null") return path
            }
        }
    }
    return null
}

private fun countLines(text: String): Int {
    val trimmed = text.trimEnd('\n')
    if (trimmed.isEmpty()) return 0
    var count = 1
    for (char in trimmed) {
        if (char == '\n') count++
    }
    return count
}

private fun textLines(text: String, kind: ChangeKind): ChangeLineSet {
    val total = countLines(text)
    if (total == 0) return ChangeLineSet(emptyList(), 0)
    val lines = text.trimEnd('\n')
        .lineSequence()
        .take(MAX_CHANGE_LINES)
        .map { ChangeLine(it, kind) }
        .toList()
    return ChangeLineSet(lines, total)
}

private fun diffLines(patch: String): ChangeLineSet {
    val total = countLines(patch)
    if (total == 0) return ChangeLineSet(emptyList(), 0)
    val lines = patch.trimEnd('\n')
        .lineSequence()
        .take(MAX_CHANGE_LINES)
        .map { raw ->
            val line = raw.trimEnd('\r')
            when {
                line.startsWith("+++") ||
                    line.startsWith("---") ||
                    line.startsWith("@@") ||
                    line.startsWith("diff ") ||
                    line.startsWith("index ") -> ChangeLine(line, ChangeKind.Header)
                line.startsWith("+") -> ChangeLine(line.substring(1), ChangeKind.Added)
                line.startsWith("-") -> ChangeLine(line.substring(1), ChangeKind.Removed)
                line.startsWith(" ") -> ChangeLine(line.substring(1), ChangeKind.Context)
                else -> ChangeLine(line, ChangeKind.Context)
            }
        }
        .toList()
    return ChangeLineSet(lines, total)
}

private fun compactChangeLines(lines: List<ChangeLine>): List<ChangeLine> {
    if (lines.size <= 8) return lines
    var removed = 0
    var added = 0
    var context = 0
    val result = ArrayList<ChangeLine>(10)
    for (line in lines) {
        val keep = when (line.kind) {
            ChangeKind.Removed -> removed < 4
            ChangeKind.Added -> added < 5
            ChangeKind.Context, ChangeKind.Header -> context < 1
        }
        if (!keep) continue
        result += line
        when (line.kind) {
            ChangeKind.Removed -> removed++
            ChangeKind.Added -> added++
            ChangeKind.Context, ChangeKind.Header -> context++
        }
        if (result.size >= 10) break
    }
    return result
}

private fun headLinePreview(text: String, maxLines: Int): LinePreview {
    val result = ArrayList<String>(maxLines)
    var start = 0
    var total = 0
    while (start <= text.length) {
        val newline = text.indexOf('\n', start)
        val end = if (newline < 0) text.length else newline
        if (result.size < maxLines) result += text.substring(start, end)
        total++
        if (newline < 0) break
        start = newline + 1
    }
    return LinePreview(result, total)
}

private fun tailLinePreview(text: String, maxLines: Int): LinePreview {
    if (text.isEmpty()) return LinePreview(emptyList(), 0)
    var total = 1
    for (char in text) {
        if (char == '\n') total++
    }
    val take = minOf(maxLines, total)
    val lines = ArrayList<String>(take)
    var lineEnd = text.length
    repeat(take) {
        val previous = text.lastIndexOf('\n', lineEnd - 1)
        val start = if (previous < 0) 0 else previous + 1
        lines.add(text.substring(start, lineEnd))
        lineEnd = previous
    }
    lines.reverse()
    return LinePreview(lines, total)
}
