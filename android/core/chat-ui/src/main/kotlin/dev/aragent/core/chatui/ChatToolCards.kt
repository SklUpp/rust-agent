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
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Box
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
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.ScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.foundation.verticalScroll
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
import androidx.compose.ui.input.nestedscroll.nestedScroll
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
import dev.aragent.core.ui.formatElapsed
import java.util.Locale
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext


/**
 * Elapsed label for a finished, non-error tool (`1.2s`, `12s`, `3m 04s`),
 * mirroring OMP's tool-execution header suffix semantics
 * (tool-execution.ts:1035-1043); >=10s delegates to the shared
 * [formatElapsed] used by the turn footer. Null while running/failed or
 * when either instant is missing/non-positive.
 */
internal fun toolElapsedLabel(tool: ToolRun): String? {
    if (tool.running || tool.isError) return null
    val start = tool.startedAt ?: return null
    val finish = tool.finishedAt ?: return null
    val elapsedMs = finish - start
    if (elapsedMs <= 0) return null
    return if (elapsedMs < 10_000) {
        String.format(Locale.US, "%.1fs", elapsedMs / 1_000.0)
    } else {
        formatElapsed(elapsedMs)
    }
}
private val COLLAPSED_SECTION_MAX_HEIGHT = 56.dp
private val COLLAPSED_DIFF_MAX_HEIGHT = COLLAPSED_SECTION_MAX_HEIGHT * 2
private val EXPANDED_SECTION_MAX_HEIGHT = 280.dp
private val EXPANDED_DIFF_MAX_HEIGHT = 320.dp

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
                .combinedClickable(
                    onClick = { expanded = !expanded },
                    onLongClick = { menuExpanded = true },
                )
                .padding(horizontal = 2.dp, vertical = 4.dp),
            verticalArrangement = Arrangement.spacedBy(2.dp),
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
                    text = toolElapsedLabel(tool)?.let { "${presentation.header} · $it" }
                        ?: presentation.header,
                    style = MaterialTheme.typography.labelLarge,
                    color = titleColor,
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
            Box(modifier = Modifier.padding(start = 18.dp)) {
                Column {
                    if (presentation.targetLine.isNotBlank()) {
                        Text(
                            text = presentation.targetLine,
                            style = MaterialTheme.typography.labelLarge,
                            color = titleColor,
                            maxLines = 2,
                            overflow = TextOverflow.Ellipsis,
                        )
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
                    if (tool.truncated) {
                        Text(
                            text = stringResource(R.string.tool_output_truncated),
                            style = MaterialTheme.typography.labelSmall,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                            modifier = Modifier.padding(vertical = 2.dp),
                        )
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
            .clickable { expanded = !expanded }
            .padding(horizontal = 2.dp, vertical = 4.dp),
        verticalArrangement = Arrangement.spacedBy(2.dp),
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
        if (expanded) {
            Column(modifier = Modifier.fillMaxWidth().padding(start = 8.dp)) {
                tools.forEach { tool ->
                    ToolExecutionCard(tool = tool, showTimestamp = false)
                }
            }
        } else {
            val targets = presentations.map { it.targetLine }.filter { it.isNotBlank() }
            if (targets.isNotEmpty()) {
                Column(modifier = Modifier.fillMaxWidth().padding(start = 18.dp)) {
                    targets.forEachIndexed { index, target ->
                        val branch = if (index < targets.lastIndex) "├─" else "└─"
                        Text(
                            text = "$branch $target",
                            style = MaterialTheme.typography.labelLarge,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                            maxLines = 2,
                            overflow = TextOverflow.Ellipsis,
                        )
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

@Composable
private fun rememberTailScrollState(): ScrollState {
    val state = rememberScrollState()
    LaunchedEffect(state.maxValue) {
        if (state.maxValue > 0) state.scrollTo(state.maxValue)
    }
    return state
}

@Composable
private fun CollapsedToolPreview(
    presentation: ToolPresentation,
    isError: Boolean,
) {
    val outputColor = if (isError) MaterialTheme.colorScheme.error else MaterialTheme.colorScheme.onSurface
    val diffLines = presentation.diffLines
    val diffScrollState = rememberTailScrollState()
    val outputScrollState = rememberTailScrollState()
    Column(modifier = Modifier.fillMaxWidth()) {
        if (diffLines != null) {
            Box(
                modifier = Modifier
                    .fillMaxWidth()
                    .heightIn(max = COLLAPSED_DIFF_MAX_HEIGHT)
                    .nestedScroll(rememberBlockParentScrollConnection(diffScrollState))
                    .verticalScroll(diffScrollState)
                    .padding(horizontal = 8.dp, vertical = 4.dp),
            ) {
                DiffLinesView(lines = diffLines)
            }
        } else {
            Column(modifier = Modifier.fillMaxWidth()) {
                if (presentation.argsInline.isNotBlank()) {
                    Text(
                        text = "└─ ${presentation.argsInline}",
                        style = MaterialTheme.typography.labelSmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                        modifier = Modifier.padding(horizontal = 8.dp, vertical = 2.dp),
                    )
                }
                if (presentation.primaryText.isNotEmpty()) {
                    Box(
                        modifier = Modifier
                            .fillMaxWidth()
                            .heightIn(max = COLLAPSED_SECTION_MAX_HEIGHT)
                            .nestedScroll(rememberBlockParentScrollConnection(outputScrollState))
                            .verticalScroll(outputScrollState)
                            .padding(horizontal = 8.dp, vertical = 4.dp),
                    ) {
                        VerbatimSection(
                            text = presentation.primaryText,
                            color = outputColor,
                        )
                    }
                }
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
    val diffScrollState = rememberTailScrollState()
    val argsScrollState = rememberScrollState()
    val outputScrollState = rememberTailScrollState()
    Column(modifier = Modifier.fillMaxWidth()) {
        if (diffLines != null) {
            Box(
                modifier = Modifier
                    .fillMaxWidth()
                    .heightIn(max = EXPANDED_DIFF_MAX_HEIGHT)
                    .nestedScroll(rememberBlockParentScrollConnection(diffScrollState))
                    .verticalScroll(diffScrollState)
                    .padding(horizontal = 8.dp, vertical = 4.dp),
            ) {
                DiffLinesView(lines = diffLines)
            }
        } else {
            Column(modifier = Modifier.fillMaxWidth()) {
                if (presentation.argsText.isNotBlank()) {
                    Text(
                        text = stringResource(R.string.tool_args),
                        style = MaterialTheme.typography.labelSmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                        modifier = Modifier.padding(horizontal = 8.dp, vertical = 2.dp),
                    )
                    Box(
                        modifier = Modifier
                            .fillMaxWidth()
                            .heightIn(max = EXPANDED_SECTION_MAX_HEIGHT)
                            .nestedScroll(rememberBlockParentScrollConnection(argsScrollState))
                            .verticalScroll(argsScrollState)
                            .padding(horizontal = 8.dp, vertical = 4.dp),
                    ) {
                        VerbatimSection(
                            text = presentation.argsText,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                        )
                    }
                }
                if (presentation.argsText.isNotBlank() && presentation.primaryText.isNotEmpty()) {
                    HorizontalDivider(color = MaterialTheme.colorScheme.outlineVariant.copy(alpha = 0.5f))
                }
                if (presentation.primaryText.isNotEmpty()) {
                    Box(
                        modifier = Modifier
                            .fillMaxWidth()
                            .heightIn(max = EXPANDED_SECTION_MAX_HEIGHT)
                            .nestedScroll(rememberBlockParentScrollConnection(outputScrollState))
                            .verticalScroll(outputScrollState)
                            .padding(horizontal = 8.dp, vertical = 4.dp),
                    ) {
                        VerbatimSection(
                            text = presentation.primaryText,
                            color = outputColor,
                        )
                    }
                }
            }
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
        modifier = Modifier.fillMaxWidth().padding(horizontal = 8.dp, vertical = 4.dp),
        verticalArrangement = Arrangement.spacedBy(6.dp),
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

private data class DiffLine(val text: String, val kind: DiffKind)

private data class ToolPresentation(
    val header: String,
    val inputText: String,
    val outputText: String,
    val diffLines: List<DiffLine>?,
    val primaryText: String,
    val argsInline: String,
    val argsText: String,
    val targetLine: String,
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
    val allDiffLines = if (isDiffEdit) buildEditDiffLines(tool, args) else null
    val failedEdit = isDiffEdit && tool.isError && !tool.isBenignSkip()
    val diffLines = if (failedEdit) null else allDiffLines
    val partialPreview = partialArgsPreviewText(tool)
    val inputText = when {
        partialPreview != null -> partialPreview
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
    val todoText = if (toolName == "todo") structuredTodoText(tool.detailsJson) else null
    val primaryText = when {
        todoText != null -> todoText
        failedEdit -> inputText
        partialPreview != null && !hasPartialOutput -> partialPreview
        toolName == "grep" -> grepTreeText(outputText) ?: outputText
        else -> outputText
    }
    val (argsInline, argsText) = toolArgsPresentation(toolName, args, tool.args, isDiffEdit)
    val displayName = toolName.replaceFirstChar { it.uppercase() }
    val header = if (toolName == "edit" && isDiffEdit) "$displayName [diff]" else displayName
    val targetLine = when {
        toolName == "edit" -> (editPath(args, tool.args)
            ?: partialStringField(tool.argsPreview, "path", "file_path", "file", "filename")).orEmpty()
        toolName == "bash" || toolName == "shell" ->
            verbatimStringArg(args, "command")?.lineSequence()?.firstOrNull()?.trim().orEmpty()
        toolName == "write" -> (toolTargetSummary(toolName, args)
            ?: partialStringField(tool.argsPreview, "path", "file_path", "file", "filename")).orEmpty()
        else -> toolTargetSummary(toolName, args).orEmpty()
    }
    return ToolPresentation(
        header = header,
        inputText = inputText,
        outputText = outputText,
        primaryText = primaryText,
        argsInline = argsInline,
        argsText = argsText,
        targetLine = targetLine,
        diffLines = diffLines,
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

/** One-line target shown next to the tool name (path/pattern); null when
 *  the tool has no meaningful target (bash/think/todo render the name
 *  only — model input arguments are not echoed). */
private fun toolTargetSummary(toolName: String, args: Map<String, JsonValue>?): String? {
    if (args == null) return null
    return when (toolName) {
        "read", "write" -> verbatimStringArg(args, "path", "file_path", "file", "filename")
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

/** Args presentation in OMP style: collapsed gets one inline
 *  `└─ key=value, …` summary line; expanded gets readable lines.
 *  bash/write/think show their verbatim payload (command/content/
 *  thoughts); diff edits and todo render their structured bodies
 *  instead (empty here). */
private fun toolArgsPresentation(
    toolName: String,
    args: Map<String, JsonValue>?,
    rawArgs: String,
    isDiffEdit: Boolean,
): Pair<String, String> {
    if (isDiffEdit || toolName == "todo") return "" to ""
    val verbatim = when (toolName) {
        "bash", "shell" -> verbatimStringArg(args, "command")
        "write" -> verbatimStringArg(args, "content")
        "think" -> verbatimStringArg(args, "thoughts", "thought")
        else -> null
    }
    if (verbatim != null) {
        val inline = if (toolName == "bash" || toolName == "shell") {
            ""
        } else {
            verbatim.lineSequence().firstOrNull()?.trim().orEmpty()
        }
        return inline to verbatim
    }
    if (args != null && args.isEmpty()) return "" to ""
    if (args.isNullOrEmpty()) return "" to rawArgs.trim()
    val shownKeys = setOf("path", "file_path", "file", "filename", "pattern", "pat")
    val inlineParts = ArrayList<String>()
    var extra = 0
    for ((key, value) in args) {
        if (key in shownKeys) continue
        if (inlineParts.size < 3) {
            inlineParts += "$key=${inlineValue(value)}"
        } else {
            extra++
        }
    }
    val inline = inlineParts.joinToString(", ") + if (extra > 0) ", …" else ""
    val text = args.entries.joinToString("\n") { (key, value) ->
        "$key: ${inlineValue(value, multiline = true)}"
    }
    return inline to text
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
