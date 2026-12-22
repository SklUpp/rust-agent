package dev.aragent.core.chatui

import androidx.compose.animation.core.RepeatMode
import androidx.compose.animation.core.animateFloat
import androidx.compose.animation.core.infiniteRepeatable
import androidx.compose.animation.core.rememberInfiniteTransition
import androidx.compose.animation.core.tween
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.Build
import androidx.compose.material.icons.outlined.CheckCircle
import androidx.compose.material.icons.outlined.Info
import androidx.compose.material.icons.outlined.Search
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.HorizontalDivider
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
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.platform.LocalClipboardManager
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import dev.aragent.core.ui.AragentDimensTokens
import dev.aragent.core.ui.AragentIcons
import dev.aragent.core.ui.AragentMono
import dev.aragent.core.ui.LocalStatusColors

private val COLLAPSED_TOTAL_HEIGHT = 113.dp
private val EXPANDED_SECTION_MAX_HEIGHT = 280.dp
private val EXPANDED_DIFF_MAX_HEIGHT = 320.dp

@OptIn(ExperimentalFoundationApi::class)
@Composable
fun ToolExecutionCard(
    tool: ToolRun,
    @Suppress("UNUSED_PARAMETER") showTimestamp: Boolean = true,
) {
    var expanded by rememberSaveable(tool.id) { mutableStateOf(false) }
    var menuExpanded by rememberSaveable(tool.id) { mutableStateOf(false) }
    val statusColors = LocalStatusColors.current
    val icon = toolIconFor(tool.name)
    val benign = tool.isBenignSkip()
    val failed = tool.isError && !benign
    val presentation = remember(
        tool.name,
        tool.args,
        tool.output,
        tool.editContextBefore,
        tool.editContextAfter,
    ) {
        buildToolPresentation(tool)
    }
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
    @Suppress("DEPRECATION")
    val clipboard = LocalClipboardManager.current

    Box(modifier = Modifier.fillMaxWidth()) {
        Surface(
            color = containerColor,
            shape = MaterialTheme.shapes.small,
            border = border,
            modifier = Modifier
                .fillMaxWidth()
                .combinedClickable(
                    onClick = { expanded = !expanded },
                    onLongClick = { menuExpanded = true },
                ),
        ) {
            Column(modifier = Modifier.fillMaxWidth()) {
                Row(
                    modifier = Modifier
                        .fillMaxWidth()
                        .heightIn(min = AragentDimensTokens.touchTarget)
                        .padding(start = 12.dp, end = 12.dp, top = 6.dp, bottom = 6.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Icon(
                        imageVector = icon,
                        contentDescription = null,
                        tint = toolNameColor,
                        modifier = Modifier.size(16.dp),
                    )
                    Text(
                        text = presentation.header,
                        style = MaterialTheme.typography.labelLarge,
                        color = titleColor,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                        modifier = Modifier
                            .weight(1f)
                            .padding(horizontal = 8.dp),
                    )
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
                }

                if (expanded) {
                    ExpandedToolPreview(
                        presentation = presentation,
                        isError = failed,
                    )
                } else {
                    CollapsedToolPreview(
                        presentation = presentation,
                        isError = failed,
                    )
                }
            }
        }

        DropdownMenu(
            expanded = menuExpanded,
            onDismissRequest = { menuExpanded = false },
        ) {
            DropdownMenuItem(
                text = {
                    Text(
                        text = stringResource(R.string.tool_copy_input),
                        style = MaterialTheme.typography.labelLarge,
                    )
                },
                onClick = {
                    clipboard.setText(AnnotatedString(presentation.inputText))
                    menuExpanded = false
                },
                enabled = presentation.inputText.isNotEmpty(),
                modifier = Modifier.heightIn(min = AragentDimensTokens.touchTarget),
            )
            DropdownMenuItem(
                text = {
                    Text(
                        text = stringResource(R.string.tool_copy_output),
                        style = MaterialTheme.typography.labelLarge,
                    )
                },
                onClick = {
                    clipboard.setText(AnnotatedString(tool.output))
                    menuExpanded = false
                },
                enabled = tool.output.isNotEmpty(),
                modifier = Modifier.heightIn(min = AragentDimensTokens.touchTarget),
            )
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

@Composable
private fun CollapsedToolPreview(
    presentation: ToolPresentation,
    isError: Boolean,
) {
    val outputColor = if (isError) MaterialTheme.colorScheme.error else MaterialTheme.colorScheme.onSurface
    val diffLines = presentation.diffLines
    Surface(
        color = MaterialTheme.colorScheme.surfaceContainer,
        shape = MaterialTheme.shapes.small,
        modifier = Modifier
            .fillMaxWidth()
            .padding(start = 12.dp, end = 12.dp, bottom = 8.dp),
    ) {
        if (diffLines != null) {
            Box(
                modifier = Modifier
                    .fillMaxWidth()
                    .height(COLLAPSED_TOTAL_HEIGHT)
                    .verticalScroll(rememberScrollState())
                    .padding(horizontal = 8.dp, vertical = 4.dp),
            ) {
                DiffLinesView(lines = diffLines)
            }
        } else {
            Column(
                modifier = Modifier
                    .fillMaxWidth()
                    .height(COLLAPSED_TOTAL_HEIGHT),
            ) {
                VerbatimSection(
                    text = presentation.inputText,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    modifier = Modifier
                        .fillMaxWidth()
                        .weight(1f)
                        .verticalScroll(rememberScrollState())
                        .padding(horizontal = 8.dp, vertical = 4.dp),
                )
                HorizontalDivider(color = MaterialTheme.colorScheme.outlineVariant.copy(alpha = 0.5f))
                VerbatimSection(
                    text = presentation.outputText,
                    color = outputColor,
                    modifier = Modifier
                        .fillMaxWidth()
                        .weight(1f)
                        .verticalScroll(rememberScrollState())
                        .padding(horizontal = 8.dp, vertical = 4.dp),
                )
            }
        }
    }
}

@Composable
private fun ExpandedToolPreview(
    presentation: ToolPresentation,
    isError: Boolean,
) {
    val outputColor = if (isError) MaterialTheme.colorScheme.error else MaterialTheme.colorScheme.onSurface
    val diffLines = presentation.diffLines
    Surface(
        color = MaterialTheme.colorScheme.surfaceContainer,
        shape = MaterialTheme.shapes.small,
        modifier = Modifier
            .fillMaxWidth()
            .padding(start = 12.dp, end = 12.dp, bottom = 8.dp),
    ) {
        if (diffLines != null) {
            Box(
                modifier = Modifier
                    .fillMaxWidth()
                    .heightIn(max = EXPANDED_DIFF_MAX_HEIGHT)
                    .verticalScroll(rememberScrollState())
                    .padding(horizontal = 8.dp, vertical = 4.dp),
            ) {
                DiffLinesView(lines = diffLines)
            }
        } else {
            Column(modifier = Modifier.fillMaxWidth()) {
                Box(
                    modifier = Modifier
                        .fillMaxWidth()
                        .heightIn(max = EXPANDED_SECTION_MAX_HEIGHT)
                        .verticalScroll(rememberScrollState())
                        .padding(horizontal = 8.dp, vertical = 4.dp),
                ) {
                    VerbatimSection(
                        text = presentation.inputText,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                }
                HorizontalDivider(color = MaterialTheme.colorScheme.outlineVariant.copy(alpha = 0.5f))
                Box(
                    modifier = Modifier
                        .fillMaxWidth()
                        .heightIn(max = EXPANDED_SECTION_MAX_HEIGHT)
                        .verticalScroll(rememberScrollState())
                        .padding(horizontal = 8.dp, vertical = 4.dp),
                ) {
                    VerbatimSection(
                        text = presentation.outputText,
                        color = outputColor,
                    )
                }
            }
        }
    }
}

@Composable
private fun VerbatimSection(
    text: String,
    color: Color,
    modifier: Modifier = Modifier,
) {
    Box(modifier = modifier) {
        if (text.isNotEmpty()) {
            val lines = remember(text) { splitVerbatimLines(text) }
            Column(modifier = Modifier.horizontalScroll(rememberScrollState())) {
                lines.forEach { line ->
                    Text(
                        text = line.ifEmpty { " " },
                        style = AragentMono.label.copy(lineHeight = 16.sp),
                        color = color,
                        softWrap = false,
                    )
                }
            }
        }
    }
}

@Composable
private fun DiffLinesView(
    lines: List<DiffLine>,
) {
    if (lines.isEmpty()) return
    val statusColors = LocalStatusColors.current
    Column(modifier = Modifier.horizontalScroll(rememberScrollState())) {
        lines.forEach { line ->
            val text = when (line.kind) {
                DiffKind.Added -> "+${line.text}"
                DiffKind.Removed -> "-${line.text}"
                DiffKind.Context -> line.text
            }
            val color = when (line.kind) {
                DiffKind.Added -> statusColors.success
                DiffKind.Removed -> MaterialTheme.colorScheme.error
                DiffKind.Context -> MaterialTheme.colorScheme.onSurface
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

private enum class DiffKind { Added, Removed, Context }

private data class DiffLine(val text: String, val kind: DiffKind)

private data class ToolPresentation(
    val header: String,
    val inputText: String,
    val outputText: String,
    val diffLines: List<DiffLine>?,
)

private fun buildToolPresentation(tool: ToolRun): ToolPresentation {
    val toolName = tool.name.lowercase()
    val args = parseToolArgs(tool.args)
    val hasDiffArgs = args?.let { parsed ->
        listOf("oldText", "old_string", "old_text", "old", "oldStr", "newText", "new_string", "new_text", "new", "newStr")
            .any { key -> parsed.containsKey(key) }
    } == true
    val isDiffEdit = toolName == "edit" &&
        (hasDiffArgs || tool.editContextBefore.isNotBlank() || tool.editContextAfter.isNotBlank())
    val allDiffLines = if (isDiffEdit) buildEditDiffLines(tool, args) else null
    val failedEdit = isDiffEdit && tool.isError && !tool.isBenignSkip()
    val diffLines = if (failedEdit) null else allDiffLines
    val inputText = when {
        toolName == "bash" -> verbatimStringArg(args, "command") ?: tool.args
        toolName == "write" -> verbatimStringArg(args, "content") ?: tool.args
        isDiffEdit -> allDiffLines.orEmpty().joinToString("\n") { line ->
            when (line.kind) {
                DiffKind.Added -> "+${line.text}"
                DiffKind.Removed -> "-${line.text}"
                DiffKind.Context -> line.text
            }
        }
        else -> tool.args
    }
    val header = if (toolName == "edit") {
        val path = editPath(args, tool.args)
        if (path.isNullOrBlank()) "edit [diff]" else "edit:$path [diff]"
    } else {
        tool.name
    }
    return ToolPresentation(
        header = header,
        inputText = inputText,
        outputText = tool.output,
        diffLines = diffLines,
    )
}

private fun buildEditDiffLines(
    tool: ToolRun,
    args: Map<String, JsonValue>?,
): List<DiffLine> {
    val lines = ArrayList<DiffLine>()
    splitVerbatimLines(tool.editContextBefore).forEach { line ->
        lines += DiffLine(line, DiffKind.Context)
    }
    verbatimStringArg(args, "oldText", "old_string", "old_text", "old", "oldStr")?.let { old ->
        splitVerbatimLines(old).forEach { line ->
            lines += DiffLine(line, DiffKind.Removed)
        }
    }
    verbatimStringArg(args, "newText", "new_string", "new_text", "new", "newStr")?.let { new ->
        splitVerbatimLines(new).forEach { line ->
            lines += DiffLine(line, DiffKind.Added)
        }
    }
    splitVerbatimLines(tool.editContextAfter).forEach { line ->
        lines += DiffLine(line, DiffKind.Context)
    }
    return lines
}

private fun editPath(
    args: Map<String, JsonValue>?,
    rawArgs: String,
): String? {
    if (args != null) {
        for (key in listOf("path", "file_path", "file", "filename")) {
            val value = (args[key] as? JsonValue.Str)?.value?.trim()
            if (!value.isNullOrEmpty()) return value
        }
        verbatimStringArg(args, "input", "patch", "diff")?.let { decoded ->
            pathFromPatch(decoded)?.let { return it }
        }
    }
    return pathFromPatch(rawArgs.trim().removePrefix("\""))
}

private fun parseToolArgs(raw: String): Map<String, JsonValue>? {
    val trimmed = raw.trim()
    if (trimmed.isEmpty() || trimmed[0] != '{') return null
    val parsed = ToolJsonParser(trimmed).parse() as? JsonValue.Obj ?: return null
    return parsed.entries
}

/** Verbatim string accessor: returns the first present string value, including empty strings. */
private fun verbatimStringArg(args: Map<String, JsonValue>?, vararg keys: String): String? {
    if (args == null) return null
    for (key in keys) {
        val value = (args[key] as? JsonValue.Str)?.value
        if (value != null) return value
    }
    return null
}

private fun splitVerbatimLines(text: String): List<String> {
    if (text.isEmpty()) return emptyList()
    val lines = text.split('\n')
    return if (lines.size > 1 && lines.last().isEmpty()) lines.dropLast(1) else lines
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
