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
