package dev.aragent.core.chatui

import android.graphics.BitmapFactory
import android.util.Base64
import androidx.compose.animation.core.RepeatMode
import androidx.compose.animation.core.animateFloat
import androidx.compose.animation.core.infiniteRepeatable
import androidx.compose.animation.core.rememberInfiniteTransition
import androidx.compose.animation.core.tween
import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.Image
import androidx.compose.foundation.clickable
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.ScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.Build
import androidx.compose.material.icons.outlined.Search
import androidx.compose.material3.Icon
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.produceState
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.input.nestedscroll.NestedScrollConnection
import androidx.compose.ui.input.nestedscroll.NestedScrollSource
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.unit.Velocity
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.draw.clip
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.platform.LocalClipboardManager
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import dev.aragent.core.ui.AragentDimensTokens
import dev.aragent.core.ui.AragentMono
import dev.aragent.core.ui.LocalStatusColors
import dev.aragent.core.ui.AragentIcons
import dev.aragent.core.ui.formatDuration
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext


/**
 * Elapsed label for a finished, non-error tool, in the shared OMP
 * `formatDuration` scale (Formatters.kt; OMP packages/utils/src/format.ts:10-27)
 * also used by the turn footer. Null while running/failed or when either
 * instant is missing/non-positive.
 */
internal fun toolElapsedLabel(tool: ToolRun): String? {
    if (tool.running || tool.isError) return null
    val start = tool.startedAt ?: return null
    val finish = tool.finishedAt ?: return null
    val elapsedMs = finish - start
    if (elapsedMs <= 0) return null
    return formatDuration(elapsedMs)
}

/** Char budget for the single collapsed input line (variant A). */
internal const val COLLAPSED_INPUT_MAX_CHARS = 52

/**
 * Middle-truncate [text] to at most [maxChars]: head ~60% + `…` + tail ~40%
 * (OMP middle-truncation principle, edit/renderer.ts:243-256). For
 * path-like text the tail is extended (head shrunk) so the file extension
 * (`.ext` after the last `/`) survives whole. No-op when already short.
 */
internal fun middleTruncate(text: String, maxChars: Int = COLLAPSED_INPUT_MAX_CHARS): String {
    if (maxChars < 4 || text.length <= maxChars) return text
    val budget = maxChars - 1 // reserve the ellipsis
    var headLen = (budget * 0.6).toInt()
    var tailLen = budget - headLen
    val lastSlash = text.lastIndexOf('/')
    val lastDot = text.lastIndexOf('.')
    val extStart = if (lastDot > lastSlash && lastDot > 0 && lastDot < text.length - 1 &&
        text.substring(lastDot + 1).none { it.isWhitespace() || it == '/' }
    ) lastDot else -1
    if (extStart >= 0) {
        val extLen = text.length - extStart
        if (extLen > tailLen) {
            tailLen = extLen.coerceAtMost(budget - 1)
            headLen = budget - tailLen
        }
    }
    return text.substring(0, headLen) + "…" + text.substring(text.length - tailLen)
}

/** Consumes leftover scroll/fling so inner previews never drag the outer
 *  timeline once they reach their own ends. */
internal fun blockParentScrollConnectionFor(state: ScrollState) = object : NestedScrollConnection {
    override fun onPostScroll(
        consumed: Offset,
        available: Offset,
        source: NestedScrollSource,
    ): Offset = if (state.maxValue > 0) available else Offset.Zero

    override suspend fun onPostFling(consumed: Velocity, available: Velocity): Velocity =
        if (state.maxValue > 0) available else Velocity.Zero
}

@Composable
internal fun rememberBlockParentScrollConnection(state: ScrollState) =
    remember(state) { blockParentScrollConnectionFor(state) }

@OptIn(ExperimentalFoundationApi::class)
@Composable
fun ToolExecutionCard(
    tool: ToolRun,
    @Suppress("UNUSED_PARAMETER") showTimestamp: Boolean = true,
) {
    var expanded by rememberSaveable(tool.id) { mutableStateOf(false) }
    var menuExpanded by rememberSaveable(tool.id) { mutableStateOf(false) }
    val benign = tool.isBenignSkip()
    val failed = tool.isError && !benign
    val presentation = remember(
        tool.name,
        tool.args,
        tool.output,
        tool.partialOutput,
        tool.argsPreview,
        tool.running,
        tool.detailsJson,
        tool.isError,
        tool.errorCode,
        tool.editContextBefore,
        tool.editContextAfter,
    ) {
        buildToolPresentation(tool)
    }
    val accent = when {
        failed -> MaterialTheme.colorScheme.error
        benign -> MaterialTheme.colorScheme.onSurfaceVariant
        else -> when (tool.name.lowercase()) {
            "read", "glob", "grep", "ast_grep", "web_search", "ask" -> MaterialTheme.colorScheme.primary
            "write" -> MaterialTheme.colorScheme.tertiary
            "edit", "apply_patch", "ast_edit" -> MaterialTheme.colorScheme.secondary
            "bash", "shell" -> MaterialTheme.colorScheme.onSurface
            else -> MaterialTheme.colorScheme.onSurfaceVariant
        }
    }
    val runningAlpha = rememberRunningTitleAlpha(tool.running)
    val titleColor = accent.copy(alpha = runningAlpha)
    @Suppress("DEPRECATION")
    val clipboard = LocalClipboardManager.current

    Box(modifier = Modifier.fillMaxWidth()) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .clip(RoundedCornerShape(8.dp))
                .background(MaterialTheme.colorScheme.surfaceContainer)
                .border(1.dp, MaterialTheme.colorScheme.outlineVariant, RoundedCornerShape(8.dp))
                .combinedClickable(
                    onClick = { expanded = !expanded },
                    onLongClick = { menuExpanded = true },
                )
                .heightIn(min = 36.dp)
                .padding(horizontal = 6.dp, vertical = 1.dp),
            verticalArrangement = Arrangement.spacedBy(1.dp),
        ) {
            Row(
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(4.dp),
            ) {
                Icon(
                    imageVector = toolIconFor(tool.name),
                    contentDescription = null,
                    tint = titleColor,
                    modifier = Modifier.size(14.dp),
                )
                Text(
                    text = buildString {
                        append(presentation.header)
                        if (presentation.collapsedInput.isNotBlank()) {
                            append(" · ")
                            append(middleTruncate(presentation.collapsedInput))
                        }
                        toolElapsedLabel(tool)?.let {
                            append(" · ")
                            append(it)
                        }
                    },
                    style = MaterialTheme.typography.labelLarge,
                    color = titleColor,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.weight(1f),
                )
                Icon(
                    imageVector = if (expanded) AragentIcons.Outlined.ExpandLess else AragentIcons.Outlined.ExpandMore,
                    contentDescription = stringResource(if (expanded) R.string.tool_collapse_details else R.string.tool_expand_details),
                    tint = MaterialTheme.colorScheme.onSurfaceVariant,
                    modifier = Modifier.size(18.dp),
                )
            }
            Box(modifier = Modifier.padding(start = 18.dp)) {
                Column {
                    if (expanded) {
                        ExpandedToolPreview(
                            presentation = presentation,
                            isError = failed,
                        )
                        if (tool.truncated) {
                            Text(
                                text = stringResource(R.string.tool_output_truncated),
                                style = MaterialTheme.typography.labelSmall,
                                color = MaterialTheme.colorScheme.onSurfaceVariant,
                                modifier = Modifier.padding(vertical = 2.dp),
                            )
                        }
                    } else if (!presentation.diffLines.isNullOrEmpty()) {
                        DiffLinesView(lines = presentation.diffLines.take(3))
                }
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
                    clipboard.setText(AnnotatedString(presentation.outputText))
                    menuExpanded = false
                },
                enabled = presentation.outputText.isNotEmpty(),
                modifier = Modifier.heightIn(min = AragentDimensTokens.touchTarget),
            )
        }
    }
}

/** Consecutive same-name calls merged into one `Name (N)` card (OMP style):
 *  collapsed shows each call's target as tree branches; expanded stacks the
 *  individual cards (each keeps its own toggle and long-press menu). */
@Composable
fun GroupedToolExecutionCard(tools: List<ToolRun>) {
    if (tools.isEmpty()) return
    val first = tools.first()
    var expanded by rememberSaveable(first.id) { mutableStateOf(false) }
    var expandedChildren by remember(first.id) { mutableStateOf<Set<String>>(emptySet()) }
    val presentations = remember(tools.map { listOf(it.id, it.name, it.args, it.detailsJson, it.output, it.partialOutput, it.argsPreview, it.running) }) { tools.map { buildToolPresentation(it) } }
    val anyFailed = tools.any { it.isError && !it.isBenignSkip() }
    val titleColor = if (anyFailed) {
        MaterialTheme.colorScheme.error
    } else {
        MaterialTheme.colorScheme.onSurfaceVariant
    }
    val runningAlpha = rememberRunningTitleAlpha(tools.any { it.running })
    Column(
        modifier = Modifier
            .fillMaxWidth()
            .clip(RoundedCornerShape(8.dp))
            .background(MaterialTheme.colorScheme.surfaceContainer)
            .border(1.dp, MaterialTheme.colorScheme.outlineVariant, RoundedCornerShape(8.dp))
            .clickable { expanded = !expanded }
            .heightIn(min = 36.dp)
            .padding(horizontal = 6.dp, vertical = 1.dp),
        verticalArrangement = Arrangement.spacedBy(1.dp),
    ) {
        Row(
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(4.dp),
        ) {
            Icon(
                imageVector = toolIconFor(first.name),
                contentDescription = null,
                tint = titleColor.copy(alpha = runningAlpha),
                modifier = Modifier.size(14.dp),
            )
            Text(
                text = "${presentations.first().header} (${tools.size})",
                style = MaterialTheme.typography.labelLarge,
                color = titleColor.copy(alpha = runningAlpha),
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
            Spacer(modifier = Modifier.weight(1f))
            Icon(
                imageVector = if (expanded) AragentIcons.Outlined.ExpandLess else AragentIcons.Outlined.ExpandMore,
                contentDescription = stringResource(if (expanded) R.string.tool_collapse_details else R.string.tool_expand_details),
                tint = MaterialTheme.colorScheme.onSurfaceVariant,
                modifier = Modifier.size(18.dp),
            )
        }
        Column(modifier = Modifier.fillMaxWidth().padding(start = 18.dp)) {
            tools.forEachIndexed { index, tool ->
                val presentation = presentations[index]
                val branch = if (index < tools.lastIndex) "├─" else "└─"
                val label = middleTruncate(
                    presentation.collapsedInput.ifBlank { presentation.header },
                )
                val childOpen = tool.id in expandedChildren
                Row(
                    modifier = Modifier
                        .fillMaxWidth()
                        .heightIn(min = 20.dp)
                        .clickable(enabled = expanded) {
                            expandedChildren = if (childOpen) expandedChildren - tool.id else expandedChildren + tool.id
                        },
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    if (!(expanded && childOpen)) {
                        Text(
                            text = "$branch $label",
                            style = MaterialTheme.typography.labelLarge,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                            modifier = Modifier.weight(1f),
                        )
                    } else {
                        Spacer(modifier = Modifier.weight(1f))
                    }
                    if (expanded) {
                        Icon(
                            imageVector = if (childOpen) AragentIcons.Outlined.ExpandLess else AragentIcons.Outlined.ExpandMore,
                            contentDescription = null,
                            tint = MaterialTheme.colorScheme.onSurfaceVariant,
                            modifier = Modifier.size(16.dp),
                        )
                    }
                }
                if (expanded && childOpen) {
                    Box(modifier = Modifier.padding(start = 18.dp, bottom = 2.dp)) {
                        ExpandedToolPreview(
                            presentation = presentation,
                            isError = tool.isError && !tool.isBenignSkip(),
                            headerLine = label,
                        )
                    }
                } else if (!presentation.diffLines.isNullOrEmpty()) {
                    Box(modifier = Modifier.padding(start = 18.dp)) {
                        DiffLinesView(lines = presentation.diffLines.take(2))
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


/** Expanded body (OMP two-section scheme): the single-card header, or
 *  [headerLine] for a grouped child, already declares the target, so the
 *  body is the result only — diff or primary text — preceded by
 *  secondary `k: v` lines ([ToolPresentation.argsText]) for arguments
 *  the header/result does not already declare. Everything wraps at
 *  natural height: no horizontal scroll, no fixed-height
 *  vertical-scroll caps. Diff edits render [DiffLinesView]
 *  (details.diff preferred upstream in [buildToolPresentation]). */
@Composable
private fun ExpandedToolPreview(
    presentation: ToolPresentation,
    isError: Boolean,
    headerLine: String? = null,
) {
    val outputColor = if (isError) MaterialTheme.colorScheme.error else MaterialTheme.colorScheme.onSurface
    val diffLines = presentation.diffLines
    Column(modifier = Modifier.fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(1.dp)) {
        if (!headerLine.isNullOrBlank()) {
            Text(
                text = middleTruncate(headerLine),
                style = MaterialTheme.typography.labelMedium,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
                softWrap = false,
                modifier = Modifier.fillMaxWidth(),
            )
        }
        if (presentation.argsText.isNotBlank()) {
            VerbatimSection(
                text = presentation.argsText,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                modifier = Modifier.fillMaxWidth(),
            )
        }
        if (diffLines != null) {
            DiffLinesView(lines = diffLines)
        } else if (presentation.primaryText.isNotEmpty()) {
            if (presentation.argsText.isNotBlank()) {
                HorizontalDivider(color = MaterialTheme.colorScheme.outlineVariant.copy(alpha = 0.5f))
            }
            VerbatimSection(
                text = presentation.primaryText,
                color = outputColor,
                modifier = Modifier.fillMaxWidth(),
            )
        }
        ToolResultImages(presentation.images)
    }
}

/** One `details.images` entry (host shape: base64 `data` + `mimeType`;
 *  `mime_type` accepted as fallback, per pi-agent `image_parts_from_details`
 *  in crates/pi-agent/src/loop.rs:101-125). */
data class ToolImageBlock(
    val data: String,
    val mimeType: String?,
)

/** Caps so a hostile/huge payload can neither blow up the card nor the
 *  decode: first 8 entries only, encoded length bounded per entry. */
private const val MAX_TOOL_IMAGE_BLOCKS = 8
private const val MAX_TOOL_IMAGE_ENCODED_CHARS = 4 * 1024 * 1024

/** Largest decoded side kept for a tool-result thumbnail (display is
 *  further capped by layout); bounds the pixel allocation per image. */
private const val TOOL_IMAGE_MAX_DIMENSION = 512

/**
 * Image entries from `details.images`, mirroring OMP's
 * `imageBlocksFromDetails` (tool-execution.ts:87-95): non-object details,
 * a non-array `images`, and entries whose `data`/`mimeType` are present
 * but not strings are dropped. Blank `data`, non-image mime types,
 * and over-budget payloads are dropped too — absent data renders as
 * absent, never as a fabricated image.
 *
 * Producers today: the host `read` raster attachments and MCP/host
 * tools attach `{data, mimeType}` base64 entries (crates/pi-agent/src/
 * loop.rs, crates/aragent/src/rpc/host_tools.rs); there is no path-based
 * entry shape, so `path`-only entries are ignored rather than guessing
 * a filesystem location from tool output.
 */
fun toolImagesFromDetails(detailsJson: String): List<ToolImageBlock> {
    if (detailsJson.isBlank()) return emptyList()
    val root = ToolJsonParser(detailsJson).parse() as? JsonValue.Obj ?: return emptyList()
    val items = (root.entries["images"] as? JsonValue.Arr)?.items ?: return emptyList()
    val images = ArrayList<ToolImageBlock>()
    for (item in items) {
        if (images.size >= MAX_TOOL_IMAGE_BLOCKS) break
        val entry = item as? JsonValue.Obj ?: continue
        val data = (entry.entries["data"] as? JsonValue.Str)?.value?.trim().orEmpty()
        if (data.isEmpty() || data.length > MAX_TOOL_IMAGE_ENCODED_CHARS) continue
        val mimeType = (entry.entries["mimeType"] ?: entry.entries["mime_type"])
            ?.let { (it as? JsonValue.Str)?.value?.trim()?.takeIf { mime -> mime.isNotEmpty() } }
        if (mimeType != null && !mimeType.startsWith("image/", ignoreCase = true)) continue
        images += ToolImageBlock(data, mimeType)
    }
    return images
}

/**
 * Bounded decode for one image entry: strips a `data:<mime>;base64,`
 * prefix when present, ignores whitespace in the payload, reads bounds
 * first, then downsamples (`inSampleSize`) so no side exceeds
 * [TOOL_IMAGE_MAX_DIMENSION]. Any failure — bad base64, undecodable
 * bytes, empty payload — returns null and the entry renders as nothing,
 * so malformed image data can never crash the card. Animated images
 * (GIF/WebP) show their first frame.
 */
internal fun decodeToolImage(data: String): ImageBitmap? = runCatching {
    val encoded = if (data.startsWith("data:")) {
        data.substringAfter("base64,", missingDelimiterValue = "")
    } else {
        data
    }.filterNot { it.isWhitespace() }
    val bytes = Base64.decode(encoded, Base64.DEFAULT)
    if (bytes.isEmpty()) return@runCatching null
    val bounds = BitmapFactory.Options().apply { inJustDecodeBounds = true }
    BitmapFactory.decodeByteArray(bytes, 0, bytes.size, bounds)
    if (bounds.outWidth <= 0 || bounds.outHeight <= 0) return@runCatching null
    var sample = 1
    while (bounds.outWidth / sample > TOOL_IMAGE_MAX_DIMENSION ||
        bounds.outHeight / sample > TOOL_IMAGE_MAX_DIMENSION
    ) {
        sample *= 2
    }
    val options = BitmapFactory.Options().apply { inSampleSize = sample }
    BitmapFactory.decodeByteArray(bytes, 0, bytes.size, options)?.asImageBitmap()
}.getOrNull()

/** `details.images` thumbnails for the expanded preview, under the
 *  primary text. Collapsed cards stay text-only. */
@Composable
fun ToolResultImages(images: List<ToolImageBlock>) {
    if (images.isEmpty()) return
    Column(
        modifier = Modifier.fillMaxWidth().padding(horizontal = 8.dp, vertical = 2.dp),
        verticalArrangement = Arrangement.spacedBy(4.dp),
    ) {
        images.forEach { image -> ToolResultImage(image) }
    }
}

@Composable
private fun ToolResultImage(image: ToolImageBlock) {
    // Decoded off the UI thread, keyed by content hash (hash + length +
    // mime): identical payloads keep one decode, a changed payload
    // re-decodes instead of showing the stale bitmap. Undecodable
    // entries hide silently (null bitmap below).
    val bitmap by produceState<ImageBitmap?>(
        initialValue = null,
        image.data.hashCode(),
        image.data.length,
        image.mimeType,
    ) {
        value = withContext(Dispatchers.Default) { decodeToolImage(image.data) }
    }
    val decoded = bitmap ?: return
    Image(
        bitmap = decoded,
        contentDescription = stringResource(R.string.tool_result_image),
        contentScale = ContentScale.Fit,
        modifier = Modifier
            .widthIn(max = 320.dp)
            .heightIn(max = 240.dp)
            .clip(RoundedCornerShape(8.dp)),
    )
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
            Column(modifier = Modifier.fillMaxWidth()) {
                lines.forEach { line ->
                    Text(
                        text = line.ifEmpty { " " },
                        style = AragentMono.label.copy(lineHeight = 14.sp),
                        color = color,
                        softWrap = true,
                        modifier = Modifier.fillMaxWidth(),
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
    val numbered = lines.any { it.number != null }
    Column(modifier = Modifier.fillMaxWidth()) {
        lines.forEach { line ->
            val gutter = when (line.kind) {
                DiffKind.Added -> "+"
                DiffKind.Removed -> "-"
                DiffKind.Context -> " "
            } + (line.number?.let { "$it|" } ?: "")
            val color = when (line.kind) {
                DiffKind.Added -> statusColors.success
                DiffKind.Removed -> MaterialTheme.colorScheme.error
                DiffKind.Context -> MaterialTheme.colorScheme.onSurface
            }
            Row(modifier = Modifier.fillMaxWidth()) {
                Text(
                    text = gutter,
                    style = AragentMono.label.copy(lineHeight = 14.sp),
                    color = color,
                    softWrap = false,
                    modifier = Modifier.width(if (numbered) 44.dp else 12.dp),
                )
                Text(
                    text = line.text.ifEmpty { " " },
                    style = AragentMono.label.copy(lineHeight = 14.sp),
                    color = color,
                    softWrap = true,
                    modifier = Modifier.weight(1f),
                )
            }
        }
    }
}


private fun toolIconFor(name: String): ImageVector = when (name.lowercase()) {
    "bash", "shell" -> AragentIcons.Outlined.Terminal
    "read" -> AragentIcons.Outlined.Description
    "write", "edit", "apply_patch", "ast_edit" -> AragentIcons.Outlined.EditNote
    "grep", "glob", "web_search" -> Icons.Outlined.Search
    "eval" -> AragentIcons.Outlined.Code
    "ask" -> AragentIcons.AutoMirrored.Outlined.Chat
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

private data class DiffLine(val text: String, val kind: DiffKind, val number: String? = null)

private data class ToolPresentation(
    val header: String,
    val inputText: String,
    val outputText: String,
    val diffLines: List<DiffLine>?,
    val primaryText: String,
    /** Variant A single semantic input line for the collapsed card. */
    val collapsedInput: String,
    val argsText: String,
    val images: List<ToolImageBlock> = emptyList(),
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
    // Engine details.diff (numbered `-12|old`/`+13|new`/` 12|ctx` lines)
    // wins over the args-synthesized diff when present.
    val detailsDiff = detailsDiffLines(tool.detailsJson)
    val synthesizeDiff = isDiffEdit || detailsDiff == null && toolName in setOf("apply_patch", "ast_edit") &&
        (hasDiffArgs || tool.editContextBefore.isNotBlank() || tool.editContextAfter.isNotBlank())
    val allDiffLines = detailsDiff ?: if (synthesizeDiff) buildEditDiffLines(tool, args) else null
    val failedEdit = isDiffEdit && tool.isError && !tool.isBenignSkip()
    val partialPreview = partialArgsPreviewText(tool)
    val inputText = when {
        partialPreview != null -> partialPreview
        toolName == "bash" -> verbatimStringArg(args, "command") ?: tool.args
        toolName == "write" -> verbatimStringArg(args, "content") ?: tool.args
        isDiffEdit || allDiffLines != null -> allDiffLines.orEmpty().joinToString("\n") { line ->
            val num = line.number?.let { "$it|" } ?: ""
            when (line.kind) {
                DiffKind.Added -> "+$num${line.text}"
                DiffKind.Removed -> "-$num${line.text}"
                DiffKind.Context -> " $num${line.text}"
            }
        }
        else -> tool.args
    }
    val hasPartialOutput = tool.running && tool.partialOutput.isNotEmpty()
    val outputText = if (hasPartialOutput) {
        // Live partial output while the tool runs (engine `tool.update`
        // deltas accumulated by the VM): the collapsed (and expanded)
        // preview shows it, tail-scrolled, until the final output
        // lands and supersedes it.
        tool.partialOutput
    } else if (
        (toolName == "write" || toolName == "edit") &&
            tool.output.trim().equals("ok", ignoreCase = true)
    ) {
        ""
    } else {
        tool.output
    }
    val todoText = if (toolName == "todo") todoExpandedText(tool.detailsJson, args, tool.args) else null
    val detailsPath = detailsStringField(tool.detailsJson, "path", "file_path", "file", "filename")
    val collapsedInput = collapsedInputLine(
        toolName = toolName,
        args = args,
        tool = tool,
        detailsPath = detailsPath,
        todoText = todoText,
        outputText = outputText,
    )
    val readPathHint = detailsPath
        ?: verbatimStringArg(args, "path", "file_path", "file", "filename")
    val primaryText = when {
        todoText != null -> todoText
        failedEdit -> inputText
        partialPreview != null && !hasPartialOutput -> partialPreview
        toolName == "think" && outputText.trim().let { it.length >= 3 && it.all { c -> c == '-' } } -> ""
        toolName == "write" -> stripWriteSuccessSentence(outputText)
        toolName == "read" -> stripReadSnapshotHeader(outputText, readPathHint)
        toolName == "grep" -> grepTreeText(outputText) ?: outputText
        else -> outputText
    }
    val argsText = secondaryArgsPresentation(
        toolName = toolName,
        args = args,
        rawArgs = tool.args,
        isDiffEdit = isDiffEdit || allDiffLines != null,
        collapsedInput = collapsedInput,
    )
    val displayName = toolName.replaceFirstChar { it.uppercase() }
    val header = if (allDiffLines != null) "$displayName [diff]" else displayName
    return ToolPresentation(
        header = header,
        inputText = inputText,
        outputText = outputText,
        primaryText = primaryText,
        collapsedInput = collapsedInput,
        argsText = argsText,
        diffLines = allDiffLines,
        images = if ("\"images\"" in tool.detailsJson) toolImagesFromDetails(tool.detailsJson) else emptyList(),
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

/** First non-blank string field of a details object (`path` etc.). */
private fun detailsStringField(detailsJson: String, vararg keys: String): String? {
    if (detailsJson.isBlank()) return null
    val root = ToolJsonParser(detailsJson).parse() as? JsonValue.Obj ?: return null
    for (key in keys) {
        val value = (root.entries[key] as? JsonValue.Str)?.value?.trim()
        if (!value.isNullOrEmpty()) return value
    }
    return null
}

/** Engine `details.diff`: numbered lines `-12|old` / `+13|new` / ` 12|ctx`
 *  (contract S1+S2). Null when absent/blank/unparseable. */
private fun detailsDiffLines(detailsJson: String): List<DiffLine>? {
    if (detailsJson.isBlank()) return null
    val root = ToolJsonParser(detailsJson).parse() as? JsonValue.Obj ?: return null
    val diff = (root.entries["diff"] as? JsonValue.Str)?.value ?: return null
    if (diff.isBlank()) return null
    val allLines = splitVerbatimLines(diff)
    // Unified-diff file headers (`--- a/x`, `+++ b/x`) are stripped only
    // where a hunk follows: at the start, or right before an `@@` line
    // (multi-file patches repeat the pair per file). A content line that
    // merely starts with `--- `/`+++ ` mid-hunk is real removed/added text
    // and survives, since the next line is content, not `@@`.
    fun isFileHeader(line: String): Boolean {
        val trimmed = line.trimEnd()
        return trimmed == "---" || trimmed == "+++" || trimmed.startsWith("--- ") || trimmed.startsWith("+++ ")
    }
    val rawLines = allLines.filterIndexed { index, line ->
        if (!isFileHeader(line)) {
            true
        } else {
            val nextIsHunk = allLines.getOrNull(index + 1)?.startsWith("@@") == true
            val pairThenHunk = isFileHeader(allLines.getOrNull(index + 1).orEmpty()) &&
                allLines.getOrNull(index + 2)?.startsWith("@@") == true
            !(nextIsHunk || pairThenHunk)
        }
    }
    if (rawLines.isEmpty()) return null
    return rawLines.map { line ->
        val kind = when (line.firstOrNull()) {
            '+' -> DiffKind.Added
            '-' -> DiffKind.Removed
            else -> DiffKind.Context
        }
        val pipe = if (line.isNotEmpty() && (line[0] == '+' || line[0] == '-' || line[0] == ' ')) line.indexOf('|', 1) else -1
        val number = if (pipe > 1) line.substring(1, pipe).trim().takeIf { it.isNotEmpty() && it.all(Char::isDigit) } else null
        if (number != null) {
            DiffLine(text = line.substring(pipe + 1), kind = kind, number = number)
        } else if (line.isNotEmpty() && (line[0] == '+' || line[0] == '-' || line[0] == ' ')) {
            DiffLine(text = line.substring(1), kind = kind)
        } else {
            DiffLine(text = line, kind = DiffKind.Context)
        }
    }
}

/** Variant A collapsed input line: semantic per tool, never raw JSON.
 *  read/glob/grep/ast_grep/write/edit(+apply_patch/ast_edit) → path or
 *  pattern; bash → whitespace-collapsed command; web_search → query;
 *  ask → first question; todo/think → existing structured mini-text. */
private fun collapsedInputLine(
    toolName: String,
    args: Map<String, JsonValue>?,
    tool: ToolRun,
    detailsPath: String?,
    todoText: String?,
    outputText: String,
): String {
    val pathKeys = arrayOf("path", "file_path", "file", "filename")
    val raw: String? = when (toolName) {
        "todo" -> todoCollapsedLine(args)
            ?: todoText?.lineSequence()?.firstOrNull()
            ?: outputText.lineSequence().firstOrNull()
        "think" -> (verbatimStringArg(args, "thoughts", "thought")
            ?: partialStringField(tool.args, "thoughts", "thought")
            ?: partialStringField(tool.argsPreview, "thoughts", "thought"))
            ?.lineSequence()?.firstOrNull()?.trim()
        "bash", "shell" -> (verbatimStringArg(args, "command")
            ?: partialStringField(tool.args, "command")
            ?: partialStringField(tool.argsPreview, "command"))
            ?.replace(Regex("\\s+"), " ")?.trim()
        "web_search" -> verbatimStringArg(args, "query")
            ?: partialStringField(tool.args, "query")
            ?: partialStringField(tool.argsPreview, "query")
        "ask" -> toolTargetSummary(toolName, args)
            ?: partialStringField(tool.args, "question")
            ?: partialStringField(tool.argsPreview, "question")
        "edit", "apply_patch", "ast_edit" -> detailsPath
            ?: editPath(args, tool.args)
            ?: partialStringField(tool.argsPreview, *pathKeys, "pat", "pattern", "query")
            ?: partialStringField(tool.args, *pathKeys, "pat", "pattern", "query")
            ?: toolTargetSummary(toolName, args)
        "read", "write", "glob", "grep", "ast_grep" -> toolTargetSummary(toolName, args)
            ?: partialStringField(tool.argsPreview, *pathKeys, "pattern", "pat", "query")
            ?: partialStringField(tool.args, *pathKeys, "pattern", "pat", "query")
        else -> toolTargetSummary(toolName, args)
            ?: args?.entries?.firstOrNull()?.let { "${it.key}: ${inlineValue(it.value)}" }
            ?: partialStringField(tool.args, "path", "pattern", "query", "pat")
    }
    return raw?.replace('\n', ' ')?.trim().orEmpty()
}

/** Todo collapsed mini-text from call args (`op`/`task`/`items`/`list`). */
private fun todoCollapsedLine(args: Map<String, JsonValue>?): String? {
    if (args == null) return null
    val op = verbatimStringArg(args, "op")?.trim()
    val task = verbatimStringArg(args, "task")?.trim()?.takeIf { it.isNotEmpty() }
    val phase = verbatimStringArg(args, "phase")?.trim()?.takeIf { it.isNotEmpty() }
    val firstItem = ((args["items"] as? JsonValue.Arr)?.items?.firstOrNull() as? JsonValue.Str)?.value?.trim()?.takeIf { it.isNotEmpty() }
    val listFirst = (args["list"] as? JsonValue.Arr)?.items?.firstOrNull() as? JsonValue.Obj
    val listPhase = (listFirst?.entries?.get("phase") as? JsonValue.Str)?.value?.trim()?.takeIf { it.isNotEmpty() }
    val listItem = (((listFirst?.entries?.get("items") as? JsonValue.Arr)?.items?.firstOrNull()) as? JsonValue.Str)?.value?.trim()?.takeIf { it.isNotEmpty() }
    return when (op) {
        "init" -> listPhase ?: listItem ?: firstItem ?: task
        "append" -> firstItem ?: task ?: phase
        "start", "done", "block", "unblock", "rm", "drop" -> task ?: phase
        else -> task ?: firstItem ?: listPhase ?: listItem
    }
}

private data class TodoTaskView(val content: String, val status: String, val blocker: String?)
private data class TodoPhaseView(val name: String, val tasks: List<TodoTaskView>)

/**
 * Expanded todo: ONLY the target edit zone of this call fully expanded —
 * every phase header (`IX. Name · n/m`) always shows; under a phase, only
 * changed items show; unaffected leaf items are hidden.
 *
 * Derivation (prior list state is not carried on [ToolRun], so the zone is
 * derived from this call's args + the post-state in `details.phases`):
 * engine `details.completedTasks` (phase+content transitions, todo.rs:789)
 * plus args targets — init: every `list`/`items` entry (all new);
 * append: `items`; start/done/block/unblock/rm/drop: `task` (and its
 * `phase`); plus post-state active items (`in_progress`/`blocked`, which
 * covers engine auto-start normalization after done/block/rm).
 */
private fun todoExpandedText(detailsJson: String, args: Map<String, JsonValue>?, rawArgs: String): String? {
    if (detailsJson.isBlank()) return structuredTodoText(detailsJson)
    val root = ToolJsonParser(detailsJson).parse() as? JsonValue.Obj ?: return structuredTodoText(detailsJson)
    val phaseValues = (root.entries["phases"] as? JsonValue.Arr)?.items ?: return structuredTodoText(detailsJson)
    val phases = phaseValues.mapNotNull { phaseValue ->
        val phase = phaseValue as? JsonValue.Obj ?: return@mapNotNull null
        val name = (phase.entries["name"] as? JsonValue.Str)?.value.orEmpty()
        val tasks = ((phase.entries["tasks"] as? JsonValue.Arr)?.items.orEmpty()).mapNotNull { taskValue ->
            val task = taskValue as? JsonValue.Obj ?: return@mapNotNull null
            val content = (task.entries["content"] as? JsonValue.Str)?.value?.takeIf { it.isNotBlank() } ?: return@mapNotNull null
            TodoTaskView(
                content = content,
                status = (task.entries["status"] as? JsonValue.Str)?.value ?: "pending",
                blocker = (task.entries["blocker"] as? JsonValue.Str)?.value?.takeIf { it.isNotBlank() },
            )
        }
        TodoPhaseView(name, tasks)
    }
    val parsedArgs = args ?: parseToolArgs(rawArgs)
    val changedContents = HashSet<String>()
    val changedPhases = HashSet<String>()
    (root.entries["completedTasks"] as? JsonValue.Arr)?.items?.forEach { entry ->
        val obj = entry as? JsonValue.Obj ?: return@forEach
        (obj.entries["content"] as? JsonValue.Str)?.value?.let { changedContents += it }
        (obj.entries["phase"] as? JsonValue.Str)?.value?.let { changedPhases += it }
    }
    val op = (root.entries["op"] as? JsonValue.Str)?.value?.trim()
        ?: parsedArgs?.let { verbatimStringArg(it, "op")?.trim() }
    val argPhase = parsedArgs?.let { verbatimStringArg(it, "phase")?.trim()?.takeIf { p -> p.isNotEmpty() } }
    when (op) {
        "init" -> {
            ((parsedArgs?.get("list") as? JsonValue.Arr)?.items.orEmpty()).forEach { entry ->
                val obj = entry as? JsonValue.Obj ?: return@forEach
                (obj.entries["phase"] as? JsonValue.Str)?.value?.let { changedPhases += it }
                ((obj.entries["items"] as? JsonValue.Arr)?.items.orEmpty()).forEach { item ->
                    (item as? JsonValue.Str)?.value?.let { changedContents += it }
                }
            }
            ((parsedArgs?.get("items") as? JsonValue.Arr)?.items.orEmpty()).forEach { item ->
                (item as? JsonValue.Str)?.value?.let { changedContents += it }
            }
            argPhase?.let { changedPhases += it }
        }
        "append" -> {
            ((parsedArgs?.get("items") as? JsonValue.Arr)?.items.orEmpty()).forEach { item ->
                (item as? JsonValue.Str)?.value?.let { changedContents += it }
            }
            argPhase?.let { changedPhases += it }
        }
        "start", "done", "block", "unblock", "rm", "drop" -> {
            parsedArgs?.let { verbatimStringArg(it, "task") }?.let { changedContents += it }
            argPhase?.let { changedPhases += it }
        }
        else -> Unit
    }
    phases.forEach { phase ->
        phase.tasks.forEach { task ->
            if (task.status == "in_progress" || task.status == "blocked") {
                changedContents += task.content
                changedPhases += phase.name
            }
        }
    }
    val errorText = (root.entries["error"] as? JsonValue.Str)?.value?.takeIf { it.isNotBlank() }
    val lines = ArrayList<String>()
    if (errorText != null) lines += "error: $errorText"
    phases.forEachIndexed { phaseIndex, phase ->
        val done = phase.tasks.count { it.status == "completed" || it.status == "abandoned" }
        if (phase.name.isNotBlank()) {
            lines += "${romanPhaseLabel(phaseIndex + 1)}. ${phase.name} · $done/${phase.tasks.size}"
        }
        val shown = phase.tasks.filter { it.content in changedContents }
        shown.forEachIndexed { taskIndex, task ->
            val glyph = when (task.status) {
                "completed" -> "✓"
                "in_progress" -> "●"
                "blocked" -> "!"
                "abandoned" -> "—"
                else -> "○"
            }
            val branch = if (taskIndex < shown.lastIndex) "├─" else "└─"
            lines += if (task.blocker != null) "$branch $glyph ${task.content} — ${task.blocker}" else "$branch $glyph ${task.content}"
        }
    }
    return lines.takeIf { it.isNotEmpty() }?.joinToString("\n")
}

/** One-line target shown next to the tool name (path/pattern); null when
 *  the tool has no meaningful target (bash/think/todo render the name
 *  only — model input arguments are not echoed). */
private fun toolTargetSummary(toolName: String, args: Map<String, JsonValue>?): String? {
    if (args == null) return null
    return when (toolName) {
        "read", "write", "edit", "apply_patch" -> verbatimStringArg(args, "path", "file_path", "file", "filename")
        "ast_edit" -> verbatimStringArg(args, "path", "file_path", "file", "filename")
            ?: verbatimStringArg(args, "pat", "pattern", "query")
        "glob" -> verbatimStringArg(args, "pattern")
        "grep" -> {
            val pattern = verbatimStringArg(args, "pattern") ?: return null
            val path = verbatimStringArg(args, "path")?.takeIf { it.isNotBlank() }
            if (path == null) pattern else "$pattern in $path"
        }
        "ast_grep" -> verbatimStringArg(args, "pat", "pattern")
        "web_search" -> verbatimStringArg(args, "query")
        "ask" -> ((args["questions"] as? JsonValue.Arr)?.items?.firstOrNull() as? JsonValue.Obj)
            ?.entries?.get("question")?.let { it as? JsonValue.Str }?.value?.takeIf { it.isNotBlank() }
        else -> null
    }
}

/** Structured todo lines from `details.phases` (phase counters + status
 *  glyphs), or null when details are absent/unparseable (caller falls
 *  back to the raw output text). */
private fun structuredTodoText(detailsJson: String): String? {
    if (detailsJson.isBlank()) return null
    val root = ToolJsonParser(detailsJson).parse() as? JsonValue.Obj ?: return null
    val phases = (root.entries["phases"] as? JsonValue.Arr)?.items ?: return null
    val errorText = (root.entries["error"] as? JsonValue.Str)?.value?.takeIf { it.isNotBlank() }
    val lines = ArrayList<String>()
    if (errorText != null) lines += "error: $errorText"
    for ((phaseIndex, phaseValue) in phases.withIndex()) {
        val phase = phaseValue as? JsonValue.Obj ?: continue
        val name = (phase.entries["name"] as? JsonValue.Str)?.value.orEmpty()
        val tasks = (phase.entries["tasks"] as? JsonValue.Arr)?.items.orEmpty()
        val validTasks = tasks.mapNotNull { taskValue ->
            val task = taskValue as? JsonValue.Obj ?: return@mapNotNull null
            val content = (task.entries["content"] as? JsonValue.Str)?.value
                ?.takeIf { it.isNotBlank() } ?: return@mapNotNull null
            Triple(task, content, (task.entries["status"] as? JsonValue.Str)?.value ?: "pending")
        }
        val done = validTasks.count { it.third == "completed" || it.third == "abandoned" }
        if (name.isNotBlank()) {
            lines += "${romanPhaseLabel(phaseIndex + 1)}. $name · $done/${validTasks.size}"
        }
        for ((taskIndex, valid) in validTasks.withIndex()) {
            val (task, content, status) = valid
            val glyph = when (status) {
                "completed" -> "✓"
                "in_progress" -> "●"
                "blocked" -> "!"
                "abandoned" -> "—"
                else -> "○"
            }
            val blocker = (task.entries["blocker"] as? JsonValue.Str)?.value
                ?.takeIf { it.isNotBlank() }
            val branch = if (taskIndex < validTasks.lastIndex) "├─" else "└─"
            lines += if (blocker != null) "$branch $glyph $content — $blocker" else "$branch $glyph $content"
        }
    }
    return lines.takeIf { it.isNotEmpty() }?.joinToString("\n")
}

private data class GrepLineParts(val file: String, val no: String, val marker: String, val text: String)

private val GREP_LINE_REGEX = Regex("""^(.+?):(\d+)([:\-])\s?(.*)$""")

private fun parseGrepLine(line: String): GrepLineParts? {
    val match = GREP_LINE_REGEX.find(line) ?: return null
    val (file, no, marker, text) = match.destructured
    if (file.isBlank()) return null
    return GrepLineParts(file, no, marker, text)
}

/** Grep output grouped by file as a tree (OMP style): file headers with
 *  `├─`/`└─`, matches indented under their file, host trailer lines
 *  (`[...]`, notices) kept verbatim after the groups. Presentation only;
 *  returns null when no line parses as a match so callers show raw output. */
private fun grepTreeText(text: String): String? {
    val byFile = LinkedHashMap<String, MutableList<String>>()
    val trailer = ArrayList<String>()
    for (line in text.lineSequence()) {
        val parts = parseGrepLine(line)
        if (parts == null) {
            if (line.isNotBlank()) trailer += line
        } else {
            byFile.getOrPut(parts.file) { ArrayList() } += "${parts.no}${parts.marker} ${parts.text}"
        }
    }
    if (byFile.isEmpty()) return null
    val lines = ArrayList<String>()
    val files = byFile.entries.toList()
    files.forEachIndexed { fileIndex, (file, matches) ->
        val lastFile = fileIndex == files.lastIndex
        lines += "${if (lastFile) "└─" else "├─"} $file"
        val prefix = if (lastFile) "   " else "│  "
        matches.forEach { lines += "$prefix$it" }
    }
    lines += trailer
    return lines.joinToString("\n")
}

/** Expanded secondary args (OMP two-section scheme): only arguments the
 *  header ([collapsedInput]) / result does not already declare, as
 *  compact `k: v` lines. Per kind:
 *  - diff edits / todo: none (diff / structured todo body carries it);
 *  - bash/shell: header carries the command, so only secondary args
 *    (cwd/timeout/env…) remain; expanded shows output only;
 *  - write/think: the verbatim payload (content/thoughts) is the useful
 *    expanded body, plus any secondary args beyond path/content;
 *  - ask: `questions` dropped (header carries the first question, the
 *    result carries the answers);
 *  - read/grep/glob/ast_grep/edit/ast_edit/web_search: target keys the
 *    header declares are dropped (see [headerDeclaredArgKeys]);
 *  - eval/default/custom: args block minus header-declared keys.
 *  Unparseable args never fall back to raw JSON — only extracted
 *  semantic fields not already in the header. */
private fun secondaryArgsPresentation(
    toolName: String,
    args: Map<String, JsonValue>?,
    rawArgs: String,
    isDiffEdit: Boolean,
    collapsedInput: String,
): String {
    if (isDiffEdit || toolName == "todo") return ""
    val declared = headerDeclaredArgKeys(toolName, args, collapsedInput)
    fun secondaryLines(vararg extraExclude: String): String =
        args?.entries
            ?.filter { it.key !in declared && it.key !in extraExclude }
            ?.joinToString("\n") { (key, value) -> "$key: ${inlineValue(value, multiline = true)}" }
            .orEmpty()
    return when (toolName) {
        "bash", "shell" -> secondaryLines()
        "write" -> {
            val content = verbatimStringArg(args, "content")
            if (content == null) {
                secondaryLines("content")
            } else {
                val rest = secondaryLines("content")
                if (rest.isBlank()) content else "$content\n$rest"
            }
        }
        "think" -> verbatimStringArg(args, "thoughts", "thought") ?: secondaryLines()
        else -> if (args.isNullOrEmpty()) {
            val keys = listOf("path", "file_path", "file", "filename", "pattern", "pat", "query", "command", "url")
            keys.mapNotNull { key ->
                if (key in declared) return@mapNotNull null
                val value = partialStringField(rawArgs, key)?.takeIf { it.isNotBlank() } ?: return@mapNotNull null
                if (collapsedInput.isNotBlank() && collapsedInput.contains(value.replace('\n', ' '))) return@mapNotNull null
                "$key: ${value.replace('\n', ' ')}"
            }.joinToString("\n")
        } else {
            secondaryLines()
        }
    }
}

/** Arg keys already declared by the header line ([collapsedInput], full
 *  untruncated text), so the expanded block must not repeat them. */
private fun headerDeclaredArgKeys(
    toolName: String,
    args: Map<String, JsonValue>?,
    collapsedInput: String,
): Set<String> {
    if (args.isNullOrEmpty() || collapsedInput.isBlank()) return emptySet()
    val pathKeys = setOf("path", "file_path", "file", "filename")
    return when (toolName) {
        "todo", "think" -> emptySet()
        "bash", "shell" -> setOf("command", "cmd")
        "web_search" -> setOf("query")
        "ask" -> setOf("questions", "question")
        "edit", "apply_patch", "read", "write" -> pathKeys
        "ast_edit" -> {
            val hasPath = pathKeys.any { key ->
                (args[key] as? JsonValue.Str)?.value?.isNotBlank() == true
            }
            if (hasPath) pathKeys else pathKeys + setOf("pat", "pattern", "query")
        }
        "glob" -> setOf("pattern")
        "grep" -> setOf("pattern", "path")
        "ast_grep" -> setOf("pat", "pattern")
        else -> {
            val target = toolTargetSummary(toolName, args)
            if (target != null) {
                setOf("path", "file_path", "file", "filename", "pattern", "pat", "query", "url", "command")
                    .filter { key ->
                        (args[key] as? JsonValue.Str)?.value?.takeIf { it.isNotBlank() }
                            ?.let { target.contains(it) } == true
                    }
                    .toSet()
            } else {
                val firstKey = collapsedInput.substringBefore(": ").trim()
                val value = (args[firstKey] as? JsonValue.Str)?.value
                if (firstKey.isNotEmpty() && value != null && !value.contains('\n') && value.length <= 60 && collapsedInput == "$firstKey: $value") {
                    setOf(firstKey)
                } else {
                    emptySet()
                }
            }
        }
    }
}

/** Write result is an engine sentence (`Successfully wrote N bytes to
 *  {path}`): the path is already in the header, so drop the sentence
 *  line and keep any following lines. Single-line results become "". */
private fun stripWriteSuccessSentence(text: String): String {
    val lines = text.lineSequence().toList()
    if (lines.isEmpty() || !lines.first().startsWith("Successfully wrote ")) return text
    return lines.drop(1).joinToString("\n")
}

private val READ_SNAPSHOT_HEADER_REGEX = Regex("""^\[([^#\]]+)#([^\]]+)\]\s*$""")

/** Read hashline output leads with a `[path#tag]` snapshot line that
 *  repeats the header path; strip it (and one blank separator) when the
 *  snapshot path matches the header path hint. */
private fun stripReadSnapshotHeader(text: String, pathHint: String?): String {
    val lines = text.lineSequence().toList()
    val first = lines.firstOrNull()?.trim() ?: return text
    val match = READ_SNAPSHOT_HEADER_REGEX.matchEntire(first) ?: return text
    val snapshotPath = match.groupValues[1].trim()
    if (!pathHint.isNullOrBlank() && snapshotPath != pathHint) return text
    var rest = lines.drop(1)
    if (rest.firstOrNull()?.isBlank() == true) rest = rest.drop(1)
    return rest.joinToString("\n")
}

private fun inlineValue(value: JsonValue, multiline: Boolean = false): String = when (value) {
    is JsonValue.Str -> if (multiline) value.value else value.value.replace('\n', ' ').take(60)
    is JsonValue.Scalar -> value.value
    is JsonValue.Arr -> value.items.joinToString(prefix = "[", postfix = "]", limit = 4) {
        inlineValue(it)
    }
    is JsonValue.Obj -> value.entries.entries.joinToString(prefix = "{", postfix = "}", limit = 3) {
            (key, inner) -> "$key=${inlineValue(inner)}"
    }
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

/** Bound for the streamed-arguments preview shown on a running card
 *  (the VM already tail-caps the accumulated raw preview). */
private const val PARTIAL_ARGS_PREVIEW_MAX_CHARS = 4_000

/** Decoded string value of [key] from a *partial* JSON arguments text:
 *  an unterminated trailing string decodes up to end-of-input (an
 *  unfinished escape is dropped). Preview-only heuristic — complete
 *  args always go through [parseToolArgs]. Principle from OMP TS
 *  `partialJsonOf` / `rawTextInputFromPartialJson`
 *  (~/omp-work/.../modes/components/tool-execution.ts:130-149). */
private fun partialStringField(raw: String, vararg keys: String): String? {
    for (key in keys) {
        val needle = "\"$key\""
        var searchFrom = 0
        while (true) {
            val at = raw.indexOf(needle, searchFrom)
            if (at < 0) break
            var i = at + needle.length
            while (i < raw.length && raw[i].isWhitespace()) i++
            if (i >= raw.length || raw[i] != ':') {
                searchFrom = at + needle.length
                continue
            }
            i++
            while (i < raw.length && raw[i].isWhitespace()) i++
            if (i >= raw.length || raw[i] != '"') {
                searchFrom = at + needle.length
                continue
            }
            i++
            val out = StringBuilder()
            var terminated = false
            while (i < raw.length) {
                val c = raw[i]
                when (c) {
                    '"' -> {
                        terminated = true
                        i++
                        break
                    }
                    '\\' -> {
                        if (i + 1 >= raw.length) {
                            i = raw.length
                            break
                        }
                        when (raw[i + 1]) {
                            '"' -> { out.append('"'); i += 2 }
                            '\\' -> { out.append('\\'); i += 2 }
                            '/' -> { out.append('/'); i += 2 }
                            'b' -> { out.append('\b'); i += 2 }
                            'f' -> { out.append('\u000C'); i += 2 }
                            'n' -> { out.append('\n'); i += 2 }
                            'r' -> { out.append('\r'); i += 2 }
                            't' -> { out.append('\t'); i += 2 }
                            'u' -> {
                                val hex = raw.substring(i + 2, minOf(i + 6, raw.length))
                                val code = hex.toIntOrNull(16)
                                if (code == null || hex.length < 4) {
                                    i = raw.length
                                    break
                                }
                                out.append(code.toChar())
                                i += 6
                            }
                            else -> { out.append(raw[i + 1]); i += 2 }
                        }
                    }
                    else -> { out.append(c); i++ }
                }
            }
            // Both a closed string and the streamed (unterminated) tail
            // are usable previews; an empty decode is not a hit.
            if (out.isNotEmpty() || terminated) return out.toString()
            searchFrom = at + needle.length
        }
    }
    return null
}

/** OMP TS `stripTrailingUnbalancedRemoval` (tool-execution.ts:48-69),
 *  adapted: drop a trailing run of removal/`@@` diff lines that has no
 *  later addition, so a half-streamed diff does not show removals whose
 *  replacement has not arrived yet. */
private fun stripTrailingUnbalancedRemoval(text: String): String {
    val lines = text.split("\n")
    var lastAddIdx = -1
    for (rev in lines.indices.reversed()) {
        if (lines[rev].startsWith("+")) {
            lastAddIdx = rev
            break
        }
    }
    var unbalanced = false
    for (idx in lastAddIdx + 1 until lines.size) {
        val line = lines[idx]
        if (line.startsWith("-") || line.startsWith("@@")) {
            unbalanced = true
            break
        }
    }
    if (!unbalanced) return text
    if (lastAddIdx < 0) return ""
    return lines.subList(0, lastAddIdx + 1).joinToString("\n")
}

/** Growing preview text for a running edit/write whose complete args
 *  have not landed yet (engine `tool.arguments_delta` tail in
 *  [ToolRun.argsPreview]): the decoded `content`/`newText` prefix when
 *  extractable, else the bounded raw tail. Null when authoritative
 *  args exist or the tool is not edit/write. */
private fun partialArgsPreviewText(tool: ToolRun): String? {
    if (!tool.running || tool.args.isNotBlank()) return null
    val toolName = tool.name.lowercase()
    if (toolName != "edit" && toolName != "write") return null
    val raw = tool.argsPreview
    if (raw.isBlank()) return null
    val keys = if (toolName == "write") {
        listOf("content")
    } else {
        listOf("newText", "new_string", "new_text", "new", "newStr")
    }
    val decoded = keys.firstNotNullOfOrNull { partialStringField(raw, it) }
    val full = decoded ?: raw
    val bounded = if (full.length <= PARTIAL_ARGS_PREVIEW_MAX_CHARS) {
        full
    } else {
        val tail = full.takeLast(PARTIAL_ARGS_PREVIEW_MAX_CHARS)
        if (tail.isNotEmpty() && tail[0].code in 0xDC00..0xDFFF) tail.substring(1) else tail
    }
    if (decoded == null) return bounded
    // Only diff-shaped text gets the unbalanced-removal strip.
    val diffShaped = bounded.lineSequence().filter { it.isNotEmpty() }
        .all { it[0] == '+' || it[0] == '-' || it[0] == ' ' || it.startsWith("@@") }
    return if (diffShaped) stripTrailingUnbalancedRemoval(bounded) else bounded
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
