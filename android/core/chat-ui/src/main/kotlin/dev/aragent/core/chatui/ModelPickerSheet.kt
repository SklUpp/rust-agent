package dev.aragent.core.chatui

import android.content.Context
import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.clickable
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Star
import androidx.compose.material.icons.outlined.CheckCircle
import androidx.compose.material.icons.outlined.Close
import androidx.compose.material.icons.outlined.Refresh
import androidx.compose.material.icons.outlined.Search
import androidx.compose.material.icons.outlined.Star
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.FilledTonalButton
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.ListItem
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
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
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import dev.aragent.core.ui.LoadingRow
import dev.aragent.core.ui.LocalAragentDimensTokens
import dev.aragent.core.ui.LocalAragentSpacingTokens
import dev.aragent.core.ui.LocalStatusColors
import dev.aragent.core.ui.formatTokens


internal const val MODEL_PICKER_PREFS = "model_picker"
internal const val MODEL_PICKER_RECENT_CAP = 5
private const val MODEL_PICKER_KEY_FAVORITES = "favorites"
private const val MODEL_PICKER_KEY_RECENTS = "recents"

/** Picker identity for a model: the modelId the select callback receives. */
internal fun modelPickerKey(model: ChatModelOption): String = model.modelId.trim()

/** Move-to-front, dedupe, cap — the recents list invariant. */
internal fun addRecentModel(recents: List<String>, modelId: String, cap: Int = MODEL_PICKER_RECENT_CAP): List<String> {
    val id = modelId.trim()
    if (id.isEmpty()) return recents
    return (listOf(id) + recents.filter { it != id }).take(cap.coerceAtLeast(0))
}

internal fun toggleFavoriteModel(favorites: Set<String>, modelId: String): Set<String> {
    val id = modelId.trim()
    if (id.isEmpty()) return favorites
    return if (id in favorites) favorites - id else favorites + id
}

/** Ordered recents persist as newline-joined ids (StringSet would lose order). */
internal fun encodeModelIds(ids: Collection<String>): String =
    ids.map { it.trim() }.filter { it.isNotEmpty() }.distinct().joinToString("\n")

internal fun decodeModelIds(raw: String?): List<String> =
    raw?.split("\n")?.map { it.trim() }?.filter { it.isNotEmpty() }?.distinct().orEmpty()

internal data class ModelPickerGroups(
    val favorites: List<ChatModelOption>,
    val recents: List<ChatModelOption>,
    val all: List<ChatModelOption>,
)

/**
 * Non-search layout groups: favorites first, then recents (excluding
 * favorites already shown), then every remaining model in caller order.
 */
internal fun groupModelsForPicker(
    models: List<ChatModelOption>,
    favorites: Set<String>,
    recents: List<String>,
): ModelPickerGroups {
    val favoriteModels = models.filter { modelPickerKey(it) in favorites }
    val byKey = buildMap<String, ChatModelOption> {
        for (model in models) putIfAbsent(modelPickerKey(model), model)
    }
    val recentModels = recents
        .filter { it !in favorites }
        .mapNotNull { byKey[it] }
        .distinctBy { modelPickerKey(it) }
    val shown = (favoriteModels.map { modelPickerKey(it) } + recentModels.map { modelPickerKey(it) }).toSet()
    return ModelPickerGroups(
        favorites = favoriteModels,
        recents = recentModels,
        all = models.filter { modelPickerKey(it) !in shown },
    )
}

internal fun rankModelsForSearch(
    models: List<ChatModelOption>,
    query: String,
    currentModel: String?,
    favorites: Set<String>,
    recents: List<String>,
): List<ChatModelOption> {
    val q = query.trim().lowercase()
    val matched = if (q.isEmpty()) models else models.filter { model ->
        model.modelId.lowercase().contains(q) ||
            model.provider.lowercase().contains(q) ||
            model.displayName.lowercase().contains(q)
    }
    fun tier(model: ChatModelOption): Int = when {
        currentModel != null && (model.modelId == currentModel || model.label == currentModel) -> 0
        modelPickerKey(model) in favorites -> 1
        modelPickerKey(model) in recents -> 2
        else -> 3
    }
    fun recentIndex(model: ChatModelOption): Int =
        recents.indexOf(modelPickerKey(model)).takeIf { it >= 0 } ?: Int.MAX_VALUE
    return matched.sortedWith(compareBy({ tier(it) }, { recentIndex(it) }))
}
@OptIn(ExperimentalMaterial3Api::class, ExperimentalFoundationApi::class)
@Composable
fun ModelPickerSheet(
    models: List<ChatModelOption>,
    currentModel: String?,
    loading: Boolean = false,
    onRefresh: () -> Unit,
    onSelect: (ChatModelOption) -> Unit,
    onOpenRouter: (() -> Unit)? = null,
    onDismiss: () -> Unit,
) {
    var query by rememberSaveable { mutableStateOf("") }
    val context = LocalContext.current
    val prefs = remember(context) {
        context.applicationContext.getSharedPreferences(MODEL_PICKER_PREFS, Context.MODE_PRIVATE)
    }
    var favorites by remember {
        mutableStateOf(prefs.getStringSet(MODEL_PICKER_KEY_FAVORITES, null)?.toSet().orEmpty())
    }
    var recents by remember {
        mutableStateOf(decodeModelIds(prefs.getString(MODEL_PICKER_KEY_RECENTS, null)))
    }
    val searching = query.isNotBlank()
    val groups = remember(models, favorites, recents) { groupModelsForPicker(models, favorites, recents) }
    val rankedModels = remember(models, query, currentModel, favorites, recents) {
        rankModelsForSearch(models, query, currentModel, favorites, recents)
    }
    val filteredModels = if (searching) rankedModels else groups.favorites + groups.recents + groups.all
    val handleSelect = { model: ChatModelOption ->
        val updated = addRecentModel(recents, model.modelId)
        recents = updated
        prefs.edit().putString(MODEL_PICKER_KEY_RECENTS, encodeModelIds(updated)).apply()
        onSelect(model)
    }
    val handleToggleFavorite = { model: ChatModelOption ->
        val updated = toggleFavoriteModel(favorites, model.modelId)
        favorites = updated
        prefs.edit().putStringSet(MODEL_PICKER_KEY_FAVORITES, updated).apply()
    }

    ModalBottomSheet(onDismissRequest = onDismiss) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .padding(horizontal = LocalAragentSpacingTokens.current.lg)
                .padding(bottom = LocalAragentSpacingTokens.current.xl),
            verticalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.SpaceBetween,
            ) {
                Text(stringResource(R.string.select_model), style = MaterialTheme.typography.titleMedium)
                Row(
                    horizontalArrangement = Arrangement.spacedBy(LocalAragentSpacingTokens.current.xs),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    IconButton(onClick = onRefresh, enabled = !loading) {
                        if (loading) {
                            CircularProgressIndicator(
                                modifier = Modifier.size(LocalAragentDimensTokens.current.iconMd),
                                strokeWidth = 2.dp,
                            )
                        } else {
                            Icon(
                                Icons.Outlined.Refresh,
                                contentDescription = stringResource(R.string.models_refresh),
                            )
                        }
                    }
                    if (onOpenRouter != null) {
                        TextButton(onClick = onOpenRouter) {
                            Text(stringResource(R.string.router))
                        }
                    }
                }
            }
            if (models.isNotEmpty()) {
                OutlinedTextField(
                    value = query,
                    onValueChange = { query = it },
                    placeholder = { Text(stringResource(R.string.search_model_or_provider)) },
                    singleLine = true,
                    leadingIcon = {
                        Icon(Icons.Outlined.Search, contentDescription = null, modifier = Modifier.size(LocalAragentDimensTokens.current.iconMd))
                    },
                    trailingIcon = if (query.isNotEmpty()) {
                        {
                            IconButton(onClick = { query = "" }) {
                                Icon(Icons.Outlined.Close, contentDescription = stringResource(R.string.clear_search))
                            }
                        }
                    } else {
                        null
                    },
                    modifier = Modifier.fillMaxWidth(),
                )
            }
            if (loading && models.isEmpty()) {
                LoadingRow(label = stringResource(R.string.models_loading))
                if (onOpenRouter != null) {
                    FilledTonalButton(onClick = onOpenRouter) {
                        Text(stringResource(R.string.open_router_panel))
                    }
                }
            } else if (models.isEmpty()) {
                Text(
                    text = stringResource(R.string.no_models_advertised_yet_ensure_the_router_is_ru),
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
                if (onOpenRouter != null) {
                    FilledTonalButton(onClick = onOpenRouter) {
                        Text(stringResource(R.string.open_router_panel))
                    }
                }
            } else if (filteredModels.isEmpty()) {
                Text(
                    text = stringResource(R.string.no_matching_models),
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            } else {
                val pickerListState = rememberLazyListState()
                val groupedSections = listOfNotNull(
                    groups.favorites.takeIf { it.isNotEmpty() }?.let { R.string.model_picker_favorites to it },
                    groups.recents.takeIf { it.isNotEmpty() }?.let { R.string.model_picker_recent to it },
                    groups.all.takeIf { it.isNotEmpty() }?.let { R.string.model_picker_all to it },
                )
                val pickerSections = if (searching) listOf(rankedModels) else groupedSections.map { it.second }
                LaunchedEffect(currentModel, query, models) {
                    val selectedIndex = filteredModels.indexOfFirst {
                        it.modelId == currentModel || it.label == currentModel
                    }
                    if (selectedIndex > 0) {
                        var remaining = selectedIndex
                        var lazyIndex = 0
                        for (section in pickerSections) {
                            if (!searching) lazyIndex++
                            if (remaining < section.size) {
                                lazyIndex += remaining
                                break
                            }
                            remaining -= section.size
                            lazyIndex += section.size
                        }
                        if (lazyIndex > 0) pickerListState.scrollToItem(lazyIndex)
                    }
                }
                LazyColumn(
                    state = pickerListState,
                    modifier = Modifier.heightIn(max = 360.dp),
                    verticalArrangement = Arrangement.spacedBy(LocalAragentSpacingTokens.current.xs),
                ) {
                    if (searching) {
                        itemsIndexed(
                            items = rankedModels,
                            key = { index, model -> "search\u0000${model.provider}\u0000${model.modelId}\u0000$index" },
                            contentType = { _, _ -> "model-row" },
                        ) { _, model ->
                            ModelPickerRow(
                                model = model,
                                selected = model.modelId == currentModel || model.label == currentModel,
                                favorite = modelPickerKey(model) in favorites,
                                onSelect = { handleSelect(model) },
                                onToggleFavorite = { handleToggleFavorite(model) },
                            )
                        }
                    } else {
                        groupedSections.forEachIndexed { sectionIndex, (headerRes, section) ->
                            stickyHeader(key = "model-header-$sectionIndex-$headerRes") {
                                Surface(
                                    color = MaterialTheme.colorScheme.surface,
                                    modifier = Modifier.fillMaxWidth(),
                                ) {
                                    Text(
                                        text = stringResource(headerRes),
                                        style = MaterialTheme.typography.labelLarge,
                                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                                        modifier = Modifier.padding(horizontal = LocalAragentSpacingTokens.current.xs, vertical = LocalAragentSpacingTokens.current.xs),
                                    )
                                }
                            }
                            itemsIndexed(
                                items = section,
                                key = { index, model -> "$sectionIndex\u0000${model.provider}\u0000${model.modelId}\u0000$index" },
                                contentType = { _, _ -> "model-row" },
                            ) { _, model ->
                                ModelPickerRow(
                                    model = model,
                                    selected = model.modelId == currentModel || model.label == currentModel,
                                    favorite = modelPickerKey(model) in favorites,
                                    onSelect = { handleSelect(model) },
                                    onToggleFavorite = { handleToggleFavorite(model) },
                                )
                            }
                        }
                    }
                }
            }
        }
    }
}

@Composable
private fun ModelPickerRow(
    model: ChatModelOption,
    selected: Boolean,
    favorite: Boolean,
    onSelect: () -> Unit,
    onToggleFavorite: () -> Unit,
) {
    Surface(
        // User rule: model list rows keep fill backgrounds; the only
        // contour in the picker is on the active/selected row.
        color = if (selected) {
            MaterialTheme.colorScheme.surfaceContainerHigh
        } else {
            MaterialTheme.colorScheme.surfaceContainerLow
        },
        border = if (selected) {
            BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant)
        } else {
            null
        },
        shape = MaterialTheme.shapes.small,
        modifier = Modifier
            .fillMaxWidth()
            .clickable { onSelect() },
    ) {
        // Badges only for metadata the upstream actually sent; absent
        // metadata keeps the plain provider line.
        val visionBadge = stringResource(R.string.model_badge_vision)
        val contextBadge = model.contextWindow?.takeIf { it > 0L }?.let {
            stringResource(R.string.model_badge_context, formatTokens(it))
        }
        val badges = buildList {
            if (model.reasoning == true) add("◆")
            if (model.supportsVision) add(visionBadge)
            contextBadge?.let { add(it) }
        }
        val favoriteDescription = stringResource(
            if (favorite) R.string.model_favorite_remove else R.string.model_favorite_add,
        )
        ListItem(
            headlineContent = { Text(model.headline, maxLines = 1) },
            supportingContent = {
                Text(
                    text = listOf(model.provider)
                        .filter { it.isNotBlank() }
                        .plus(badges)
                        .joinToString(" · "),
                    maxLines = 1,
                )
            },
            trailingContent = {
                Row(verticalAlignment = Alignment.CenterVertically) {
                    if (selected) {
                        Icon(
                            imageVector = Icons.Outlined.CheckCircle,
                            contentDescription = stringResource(R.string.active),
                            tint = LocalStatusColors.current.success,
                        )
                    }
                    IconButton(
                        onClick = onToggleFavorite,
                        modifier = Modifier
                            .size(48.dp)
                            .semantics { contentDescription = favoriteDescription },
                    ) {
                        Icon(
                            imageVector = if (favorite) Icons.Filled.Star else Icons.Outlined.Star,
                            contentDescription = favoriteDescription,
                            tint = if (favorite) {
                                LocalStatusColors.current.warning
                            } else {
                                MaterialTheme.colorScheme.onSurfaceVariant
                            },
                        )
                    }
                }
            },
        )
    }
}
