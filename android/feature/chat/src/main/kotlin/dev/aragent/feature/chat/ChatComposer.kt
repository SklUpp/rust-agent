package dev.aragent.feature.chat

import android.content.Context
import android.graphics.BitmapFactory
import android.net.Uri
import android.provider.OpenableColumns
import android.util.Base64
import androidx.compose.foundation.Image
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.Send
import androidx.compose.material.icons.outlined.Close
import androidx.compose.material3.AssistChip
import androidx.compose.material3.Badge
import androidx.compose.material3.BadgedBox
import androidx.compose.material3.FilledIconButton
import androidx.compose.material3.FilledTonalIconButton
import androidx.compose.material3.FilterChip
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.IconButtonDefaults
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.OutlinedTextFieldDefaults
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.produceState
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import dev.aragent.core.chatui.R as SharedR
import dev.aragent.core.ui.AragentDimensTokens
import dev.aragent.core.ui.AragentIcons
import dev.aragent.core.ui.AragentMono
import java.io.ByteArrayOutputStream
import java.io.InputStream
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext

@Composable
internal fun AtFileAutocompleteBar(
    suggestions: List<String>,
    onSelect: (String) -> Unit,
) {
    Surface(
        color = MaterialTheme.colorScheme.surfaceContainerHigh,
        tonalElevation = 4.dp,
        modifier = Modifier.fillMaxWidth(),
    ) {
        Column(modifier = Modifier.padding(vertical = 4.dp)) {
            suggestions.forEach { path ->
                Row(
                    modifier = Modifier
                        .fillMaxWidth()
                        .clickable { onSelect(path) }
                        .padding(horizontal = 14.dp, vertical = 6.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    Icon(
                        imageVector = AragentIcons.Outlined.Description,
                        contentDescription = null,
                        tint = MaterialTheme.colorScheme.primary,
                        modifier = Modifier.size(15.dp),
                    )
                    Text(
                        text = "@$path",
                        style = AragentMono.body,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                }
            }
        }
    }
}

@Composable
internal fun SlashAutocompleteBar(
    suggestions: List<ChatSlashCommand>,
    onSelect: (ChatSlashCommand) -> Unit,
) {
    Surface(
        color = MaterialTheme.colorScheme.surfaceContainerHigh,
        tonalElevation = 4.dp,
        modifier = Modifier.fillMaxWidth(),
    ) {
        Column(modifier = Modifier.padding(vertical = 4.dp)) {
            suggestions.take(5).forEach { command ->
                Row(
                    modifier = Modifier
                        .fillMaxWidth()
                        .clickable { onSelect(command) }
                        .padding(horizontal = 14.dp, vertical = 6.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    Text(
                        text = "/${command.name.removePrefix("/")}",
                        style = AragentMono.title,
                        color = MaterialTheme.colorScheme.primary,
                    )
                    if (command.description.isNotBlank()) {
                        Text(
                            text = command.description,
                            style = MaterialTheme.typography.bodySmall,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                            modifier = Modifier.weight(1f),
                        )
                    } else {
                        Spacer(Modifier.weight(1f))
                    }
                    command.trailingHint?.takeIf { it.isNotBlank() }?.let { hint ->
                        Text(
                            text = hint,
                            style = MaterialTheme.typography.labelSmall,
                            color = MaterialTheme.colorScheme.primary,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                            modifier = Modifier.widthIn(max = 140.dp),
                        )
                    }
                }
            }
        }
    }
}

@Composable
internal fun ChatComposerDock(
    draft: String,
    streaming: Boolean,
    terminalMode: Boolean,
    pendingImages: List<PendingImage>,
    queuedCount: Int,
    bashRunning: Boolean,
    ultrathinkActive: Boolean,
    onToggleUltrathink: () -> Unit,
    onAppend32k: () -> Unit,
    onOpenHistory: () -> Unit,
    onInsertBtw: () -> Unit,
    onDraftChange: (String) -> Unit,
    onSend: () -> Unit,
    onSteer: () -> Unit,
    onFollowUp: () -> Unit,
    onAbort: () -> Unit,
    onReplace: () -> Unit,
    onAbortBash: () -> Unit,
    onPickImage: () -> Unit,
    onRemoveImage: (String) -> Unit,
) {
    Surface(
        color = MaterialTheme.colorScheme.surfaceContainer,
        tonalElevation = 2.dp,
        modifier = Modifier.fillMaxWidth().imePadding(),
    ) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .padding(
                    horizontal = if (terminalMode) 8.dp else 12.dp,
                    vertical = if (terminalMode) 5.dp else 8.dp,
                ),
            verticalArrangement = Arrangement.spacedBy(6.dp),
        ) {
            if (pendingImages.isNotEmpty()) {
                PendingImagesStrip(
                    images = pendingImages,
                    onRemove = onRemoveImage,
                )
            }
            OutlinedTextField(
                value = draft,
                onValueChange = onDraftChange,
                modifier = Modifier.fillMaxWidth(),
                textStyle = if (terminalMode) {
                    AragentMono.body
                } else {
                    MaterialTheme.typography.bodyMedium
                },
                prefix = if (terminalMode) {
                    {
                        Text(
                            text = "> ",
                            style = AragentMono.body,
                            color = MaterialTheme.colorScheme.primary,
                        )
                    }
                } else {
                    null
                },
                placeholder = {
                    Text(
                        text = when {
                            streaming -> "Steer running agent…"
                            terminalMode -> "command or prompt…"
                            else -> "Ask agent to inspect, edit, or run…"
                        },
                    )
                },
                shape = RoundedCornerShape(if (terminalMode) 10.dp else 24.dp),
                colors = OutlinedTextFieldDefaults.colors(
                    focusedContainerColor = MaterialTheme.colorScheme.surfaceContainerHigh,
                    unfocusedContainerColor = MaterialTheme.colorScheme.surfaceContainerHigh,
                    unfocusedBorderColor = Color.Transparent,
                ),
                maxLines = if (terminalMode) 4 else 5,
                trailingIcon = if (draft.isNotEmpty()) {
                    {
                        IconButton(onClick = { onDraftChange("") }) {
                            Icon(Icons.Outlined.Close, contentDescription = stringResource(SharedR.string.clear))
                        }
                    }
                } else {
                    null
                },
            )
            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(4.dp),
            ) {
                Row(
                    modifier = Modifier
                        .weight(1f)
                        .horizontalScroll(rememberScrollState()),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(4.dp),
                ) {
                    TextButton(
                        onClick = onPickImage,
                        contentPadding = PaddingValues(horizontal = 6.dp, vertical = 0.dp),
                    ) {
                        Icon(
                            imageVector = AragentIcons.Outlined.AddPhotoAlternate,
                            contentDescription = null,
                            modifier = Modifier.size(16.dp),
                        )
                        Spacer(Modifier.width(4.dp))
                        Text(stringResource(R.string.image), maxLines = 1)
                    }
                    FilterChip(
                        selected = ultrathinkActive,
                        onClick = onToggleUltrathink,
                        label = { Text(stringResource(R.string.ultrathink), maxLines = 1) },
                        modifier = Modifier.height(AragentDimensTokens.chip),
                    )
                    AssistChip(
                        onClick = onAppend32k,
                        label = { Text(stringResource(R.string.s_32k), maxLines = 1) },
                        modifier = Modifier.height(AragentDimensTokens.chip),
                    )
                    AssistChip(
                        onClick = onOpenHistory,
                        label = { Text(stringResource(R.string.history), maxLines = 1) },
                        modifier = Modifier.height(AragentDimensTokens.chip),
                    )
                    AssistChip(
                        onClick = onInsertBtw,
                        label = { Text(stringResource(R.string.btw), maxLines = 1) },
                        modifier = Modifier.height(AragentDimensTokens.chip),
                    )
                    if (bashRunning) {
                        IconButton(onClick = onAbortBash, modifier = Modifier.size(AragentDimensTokens.touchTarget)) {
                            Icon(
                                AragentIcons.Outlined.Stop,
                                contentDescription = stringResource(R.string.abort_bash),
                                modifier = Modifier.size(18.dp),
                            )
                        }
                    }
                    if (streaming) {
                        BadgedBox(
                            badge = {
                                if (queuedCount > 0) {
                                    Badge { Text(queuedCount.toString()) }
                                }
                            },
                        ) {
                            IconButton(onClick = onFollowUp, modifier = Modifier.size(AragentDimensTokens.touchTarget)) {
                                Icon(
                                    AragentIcons.Outlined.PlaylistAdd,
                                    contentDescription = if (draft.isBlank()) "View queue" else "Queue follow-up",
                                    modifier = Modifier.size(18.dp),
                                )
                            }
                        }
                        IconButton(onClick = onReplace, modifier = Modifier.size(AragentDimensTokens.touchTarget)) {
                            Icon(
                                AragentIcons.Outlined.EditNote,
                                contentDescription = stringResource(R.string.replace_running_turn),
                                modifier = Modifier.size(18.dp),
                            )
                        }
                    }
                }
                if (streaming) {
                    FilledTonalIconButton(
                        onClick = onSteer,
                        enabled = draft.isNotBlank(),
                        modifier = Modifier.size(AragentDimensTokens.touchTarget),
                    ) {
                        Icon(Icons.AutoMirrored.Rounded.Send, contentDescription = stringResource(R.string.steer))
                    }
                    FilledIconButton(
                        onClick = onAbort,
                        modifier = Modifier.size(AragentDimensTokens.touchTarget),
                        colors = IconButtonDefaults.filledIconButtonColors(
                            containerColor = MaterialTheme.colorScheme.errorContainer,
                            contentColor = MaterialTheme.colorScheme.onErrorContainer,
                        ),
                    ) {
                        Icon(AragentIcons.Outlined.Stop, contentDescription = stringResource(SharedR.string.stop_turn))
                    }
                } else {
                    FilledIconButton(
                        onClick = onSend,
                        enabled = draft.isNotBlank(),
                        modifier = Modifier.size(AragentDimensTokens.touchTarget),
                    ) {
                        Icon(Icons.AutoMirrored.Rounded.Send, contentDescription = stringResource(SharedR.string.send))
                    }
                }
            }
        }
    }
}

@Composable
private fun PendingImagesStrip(
    images: List<PendingImage>,
    onRemove: (String) -> Unit,
    modifier: Modifier = Modifier,
) {
    Row(
        modifier = modifier
            .fillMaxWidth()
            .horizontalScroll(rememberScrollState()),
        horizontalArrangement = Arrangement.spacedBy(6.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        images.forEach { image ->
            Surface(
                color = MaterialTheme.colorScheme.surfaceContainerHigh,
                shape = RoundedCornerShape(8.dp),
            ) {
                Row(
                    modifier = Modifier.padding(start = 4.dp, end = 2.dp, top = 2.dp, bottom = 2.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(4.dp),
                ) {
                    val thumbnail by produceState<ImageBitmap?>(initialValue = null, image.id) {
                        value = withContext(Dispatchers.Default) {
                            decodeThumbnail(image.dataUrl ?: image.uri)
                        }
                    }
                    val thumb = thumbnail
                    if (thumb != null) {
                        Image(
                            bitmap = thumb,
                            contentDescription = image.fileName ?: "Attached image",
                            contentScale = ContentScale.Crop,
                            modifier = Modifier
                                .size(34.dp)
                                .clip(RoundedCornerShape(5.dp)),
                        )
                    } else {
                        Icon(
                            imageVector = AragentIcons.Outlined.Image,
                            contentDescription = null,
                            tint = MaterialTheme.colorScheme.primary,
                            modifier = Modifier
                                .padding(start = 4.dp)
                                .size(15.dp),
                        )
                    }
                    Text(
                        text = image.fileName ?: "image",
                        style = MaterialTheme.typography.labelSmall,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                        modifier = Modifier.widthIn(max = 120.dp),
                    )
                    IconButton(
                        onClick = { onRemove(image.id) },
                        modifier = Modifier.size(AragentDimensTokens.touchTarget),
                    ) {
                        Icon(
                            imageVector = Icons.Outlined.Close,
                            contentDescription = stringResource(R.string.remove_image),
                            modifier = Modifier.size(14.dp),
                        )
                    }
                }
            }
        }
    }
}

private const val MAX_IMAGE_BYTES = 2 * 1024 * 1024

internal data class ImagePayload(
    val mimeType: String,
    val fileName: String?,
    val dataUrl: String,
)

internal fun readImagePayload(context: Context, uri: Uri): Result<ImagePayload> = runCatching {
    val resolver = context.contentResolver
    val mimeType = resolver.getType(uri) ?: "image/jpeg"
    val fileName = runCatching {
        resolver.query(uri, arrayOf(OpenableColumns.DISPLAY_NAME), null, null, null)?.use { cursor ->
            if (cursor.moveToFirst()) cursor.getString(0) else null
        }
    }.getOrNull()
    val bytes = resolver.openInputStream(uri)?.use { input ->
        readAtMost(input, MAX_IMAGE_BYTES + 1)
    } ?: error("Unable to open image")
    if (bytes.isEmpty()) error("Image is empty")
    if (bytes.size > MAX_IMAGE_BYTES) error("Image exceeds the 2 MB limit")
    val encoded = Base64.encodeToString(bytes, Base64.NO_WRAP)
    ImagePayload(
        mimeType = mimeType,
        fileName = fileName,
        dataUrl = "data:$mimeType;base64,$encoded",
    )
}

private fun readAtMost(input: InputStream, maxBytes: Int): ByteArray {
    val output = ByteArrayOutputStream()
    val buffer = ByteArray(8 * 1024)
    var total = 0
    while (total < maxBytes) {
        val read = input.read(buffer)
        if (read < 0) break
        val toWrite = minOf(read, maxBytes - total)
        output.write(buffer, 0, toWrite)
        total += toWrite
    }
    return output.toByteArray()
}

private fun decodeThumbnail(dataUrl: String): ImageBitmap? = runCatching {
    val encoded = dataUrl.substringAfter("base64,", dataUrl)
    val bytes = Base64.decode(encoded, Base64.DEFAULT)
    if (bytes.isEmpty()) return@runCatching null
    val bounds = BitmapFactory.Options().apply { inJustDecodeBounds = true }
    BitmapFactory.decodeByteArray(bytes, 0, bytes.size, bounds)
    var sample = 1
    while (bounds.outWidth / sample > 96 || bounds.outHeight / sample > 96) {
        sample *= 2
    }
    val options = BitmapFactory.Options().apply { inSampleSize = sample }
    BitmapFactory.decodeByteArray(bytes, 0, bytes.size, options)?.asImageBitmap()
}.getOrNull()

