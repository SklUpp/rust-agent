package dev.aragent.core.chatui

import androidx.compose.foundation.clickable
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
import androidx.compose.material.icons.outlined.CheckCircle
import androidx.compose.material.icons.outlined.Close
import androidx.compose.material.icons.outlined.Refresh
import androidx.compose.material.icons.outlined.Search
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
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import dev.aragent.core.ui.LoadingRow
import dev.aragent.core.ui.LocalAragentDimensTokens
import dev.aragent.core.ui.LocalAragentSpacingTokens
import dev.aragent.core.ui.formatTokens

@OptIn(ExperimentalMaterial3Api::class)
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
    val filteredModels = remember(models, query) {
        val q = query.trim().lowercase()
        if (q.isEmpty()) {
            models
        } else {
            models.filter { model ->
                model.modelId.lowercase().contains(q) ||
                    model.provider.lowercase().contains(q) ||
                    model.displayName.lowercase().contains(q)
            }
        }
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
                LaunchedEffect(currentModel) {
                    val selectedIndex = filteredModels.indexOfFirst {
                        it.modelId == currentModel || it.label == currentModel
                    }
                    if (selectedIndex > 0) pickerListState.scrollToItem(selectedIndex)
                }
                LazyColumn(
                    state = pickerListState,
                    modifier = Modifier.heightIn(max = 360.dp),
                    verticalArrangement = Arrangement.spacedBy(LocalAragentSpacingTokens.current.xs),
                ) {
                    itemsIndexed(
                        items = filteredModels,
                        key = { index, model -> "${model.provider}\u0000${model.modelId}\u0000$index" },
                        contentType = { _, _ -> "model-row" },
                    ) { _, model ->
                        val selected = model.modelId == currentModel || model.label == currentModel
                        Surface(
                            color = if (selected) {
                                MaterialTheme.colorScheme.secondaryContainer
                            } else {
                                MaterialTheme.colorScheme.surfaceContainerLow
                            },
                            shape = MaterialTheme.shapes.small,
                            modifier = Modifier
                                .fillMaxWidth()
                                .clickable { onSelect(model) },
                        ) {
                            // Badges only for metadata the upstream actually
                            // sent; absent metadata keeps the plain provider line.
                            val visionBadge = stringResource(R.string.model_badge_vision)
                            val contextBadge = model.contextWindow?.takeIf { it > 0L }?.let {
                                stringResource(R.string.model_badge_context, formatTokens(it))
                            }
                            val badges = buildList {
                                if (model.reasoning == true) add("◆")
                                if (model.supportsVision) add(visionBadge)
                                contextBadge?.let { add(it) }
                            }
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
                                trailingContent = if (selected) {
                                    {
                                        Icon(
                                            imageVector = Icons.Outlined.CheckCircle,
                                            contentDescription = stringResource(R.string.active),
                                            tint = MaterialTheme.colorScheme.primary,
                                        )
                                    }
                                } else {
                                    null
                                },
                            )
                    }
                }
            }
        }
    }
}
}
