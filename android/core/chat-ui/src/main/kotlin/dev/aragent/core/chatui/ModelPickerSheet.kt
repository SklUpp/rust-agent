package dev.aragent.core.chatui

import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Star
import androidx.compose.material.icons.outlined.CheckCircle
import androidx.compose.material.icons.outlined.Refresh
import androidx.compose.material.icons.outlined.Star
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.FilledTonalButton
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.rememberModalBottomSheetState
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
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.input.nestedscroll.NestedScrollConnection
import androidx.compose.ui.input.nestedscroll.NestedScrollSource
import androidx.compose.ui.input.nestedscroll.nestedScroll
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.Velocity
import androidx.compose.runtime.Immutable
import androidx.compose.runtime.rememberCoroutineScope
import android.util.Log
import java.io.IOException
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import dev.aragent.core.ui.LoadingRow
import dev.aragent.core.ui.ListRowItem
import dev.aragent.core.ui.LocalAragentDimensTokens
import dev.aragent.core.ui.LocalAragentSpacingTokens
import dev.aragent.core.ui.LocalStatusColors
import dev.aragent.core.ui.SearchField
import dev.aragent.core.ui.formatTokens


internal const val MODEL_PICKER_PREFS = "model_picker"
internal const val MODEL_PICKER_RECENT_CAP = 5
private const val TAG = "ModelPickerSheet"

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

@Immutable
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

/**
 * Top-overscroll decision for the picker list: consume a downward
 * (sheet-dismissing) delta only when the list is exactly at its top
 * (first item, zero offset). Delta sign follows the nested-scroll
 * convention: dragging a finger down is negative and dragging up
 * (scrolling the list forward) is positive, for fling velocity alike.
 * There is deliberately no distance threshold/accumulator: any
 * downward drag or fling that reaches the list at the top is
 * absorbed, while upward scrolls and downward scrolls away from the
 * top pass through untouched. The sheet stays dismissible via its
 * drag handle (outside the list), scrim tap, and back.
 */
internal fun shouldConsumeModelPickerTopOverscroll(
    firstVisibleItemIndex: Int,
    firstVisibleItemScrollOffset: Int,
    deltaY: Float,
): Boolean =
    firstVisibleItemIndex == 0 && firstVisibleItemScrollOffset == 0 && deltaY < 0f

/**
 * [NestedScrollConnection] wiring [shouldConsumeModelPickerTopOverscroll]
 * for [listState]: pre-scroll stops a downward drag at the top before
 * the sheet sees it, post-scroll absorbs the leftover of a drag that
 * scrolled the list back to the top within the same event, and both
 * fling passes absorb a careless downward fling at the top.
 * Programmatic (`SideEffect`) scrolls are never consumed.
 */
internal fun modelPickerTopOverscrollConnection(listState: LazyListState): NestedScrollConnection =
    object : NestedScrollConnection {
        private fun consumesOverscroll(deltaY: Float): Boolean =
            shouldConsumeModelPickerTopOverscroll(
                firstVisibleItemIndex = listState.firstVisibleItemIndex,
                firstVisibleItemScrollOffset = listState.firstVisibleItemScrollOffset,
                deltaY = deltaY,
            )

        override fun onPreScroll(
            available: Offset,
            source: NestedScrollSource,
        ): Offset =
            if (source == NestedScrollSource.UserInput && consumesOverscroll(available.y)) {
                available
            } else {
                Offset.Zero
            }

        override fun onPostScroll(
            consumed: Offset,
            available: Offset,
            source: NestedScrollSource,
        ): Offset =
            if (source == NestedScrollSource.UserInput && consumesOverscroll(available.y)) {
                available
            } else {
                Offset.Zero
            }

        override suspend fun onPreFling(available: Velocity): Velocity =
            if (consumesOverscroll(available.y)) available else Velocity.Zero

        override suspend fun onPostFling(
            consumed: Velocity,
            available: Velocity,
        ): Velocity =
            if (consumesOverscroll(available.y)) available else Velocity.Zero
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
    val preferences = remember(context) { ModelPickerPreferences(context) }
    var favorites by remember { mutableStateOf(emptySet<String>()) }
    var recents by remember { mutableStateOf(emptyList<String>()) }
    var prefsLoaded by remember { mutableStateOf(false) }
    LaunchedEffect(preferences) {
        // DataStore load is async off the main thread. Handlers below
        // ignore input until prefsLoaded so a tap cannot be overwritten
        // by the pending load.
        val (loadedFavorites, loadedRecents) = try {
            preferences.load()
        } catch (error: CancellationException) {
            throw error
        } catch (_: IOException) {
            Log.w(TAG, "model picker preferences load failed")
            emptySet<String>() to emptyList<String>()
        }
        favorites = loadedFavorites
        recents = loadedRecents
        // Set last: flipping this relaunches the scroll effect below, which
        // must already see the loaded favorites/recents.
        prefsLoaded = true
    }
    val searching = query.isNotBlank()
    val groups = remember(models, favorites, recents) { groupModelsForPicker(models, favorites, recents) }
    val rankedModels = remember(models, query, currentModel, favorites, recents) {
        rankModelsForSearch(models, query, currentModel, favorites, recents)
    }
    val filteredModels = if (searching) rankedModels else groups.favorites + groups.recents + groups.all
    val scope = rememberCoroutineScope()
    val handleSelect = { model: ChatModelOption ->
        if (prefsLoaded) {
            val updated = addRecentModel(recents, model.modelId)
            recents = updated
            // onSelect normally closes this sheet and cancels the composition
            // scope. Start undispatched and enter NonCancellable immediately so
            // the preference write still lands when the sheet leaves composition.
            scope.launch(start = CoroutineStart.UNDISPATCHED) {
                withContext(NonCancellable) {
                    try {
                        preferences.saveRecents(updated)
                    } catch (_: IOException) {
                        Log.w(TAG, "model picker recents persist failed")
                    }
                }
            }
            onSelect(model)
        }
    }
    val handleToggleFavorite = { model: ChatModelOption ->
        if (prefsLoaded) {
            val updated = toggleFavoriteModel(favorites, model.modelId)
            favorites = updated
            scope.launch(start = CoroutineStart.UNDISPATCHED) {
                withContext(NonCancellable) {
                    try {
                        preferences.saveFavorites(updated)
                    } catch (_: IOException) {
                        Log.w(TAG, "model picker favorites persist failed")
                    }
                }
            }
        }
    }

    ModalBottomSheet(
        onDismissRequest = onDismiss,
        sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true),
    ) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .imePadding()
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
                                modifier = Modifier.size(LocalAragentDimensTokens.current.iconButton),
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
                SearchField(
                    value = query,
                    onValueChange = { query = it },
                    placeholder = stringResource(R.string.search_model_or_provider),
                    clearDescription = stringResource(R.string.clear_search),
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
                // Absorbs downward drags/flings at the exact top of the
                // list so they cannot dismiss the sheet (see factory docs).
                val sheetDismissGuard = remember(pickerListState) {
                    modelPickerTopOverscrollConnection(pickerListState)
                }
                // Grouping/order only (favorites, recents, rest): no
                // standalone section-label rows in the picker.
                val groupedSections = listOfNotNull(
                    groups.favorites.takeIf { it.isNotEmpty() },
                    groups.recents.takeIf { it.isNotEmpty() },
                    groups.all.takeIf { it.isNotEmpty() },
                )
                val pickerSections = if (searching) listOf(rankedModels) else groupedSections
                LaunchedEffect(currentModel, query, models, prefsLoaded) {
                    if (!prefsLoaded) return@LaunchedEffect
                    val selectedIndex = filteredModels.indexOfFirst {
                        it.modelId == currentModel || it.label == currentModel
                    }
                    if (selectedIndex > 0) {
                        var remaining = selectedIndex
                        var lazyIndex = 0
                        for (section in pickerSections) {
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
                    modifier = Modifier.heightIn(max = 360.dp).nestedScroll(sheetDismissGuard),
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
                        groupedSections.forEachIndexed { sectionIndex, section ->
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
    val subtitle = buildList {
        if (model.provider.isNotBlank()) add(model.provider)
        addAll(badges)
    }.joinToString(" · ")
    ListRowItem(
        title = model.headline,
        subtitle = subtitle,
        selected = selected,
        selectable = true,
        onClick = onSelect,
        trailing = {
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
                    contentDescription = null,
                    modifier = Modifier.size(LocalAragentDimensTokens.current.iconButton),
                    tint = if (favorite) {
                        LocalStatusColors.current.warning
                    } else {
                        MaterialTheme.colorScheme.onSurfaceVariant
                    },
                )
            }
        },
    )
}
