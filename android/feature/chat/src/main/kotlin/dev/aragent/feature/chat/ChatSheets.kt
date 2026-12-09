package dev.aragent.feature.chat

import android.content.Context
import androidx.compose.foundation.background
import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.clickable
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.CheckCircle
import androidx.compose.material.icons.outlined.Close
import androidx.compose.material.icons.outlined.Refresh
import androidx.compose.material.icons.outlined.Search
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.FilledTonalButton
import androidx.compose.material3.FilterChip
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.ListItem
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.draw.clip
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.role
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.platform.LocalClipboardManager
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import dev.aragent.core.data.net.isSafeHttpsUrl
import dev.aragent.core.data.rpc.ExtensionUiRequest
import dev.aragent.core.data.rpc.SessionTreeEntry
import dev.aragent.core.data.rpc.nestSessionTree
import dev.aragent.core.ui.AragentDimensTokens
import dev.aragent.core.ui.AragentIcons
import dev.aragent.core.ui.AragentSpacingTokens
import dev.aragent.core.ui.AragentMono
import dev.aragent.core.ui.ErrorBannerCard
import dev.aragent.core.ui.LoadingRow
import dev.aragent.core.ui.MarkdownText
import dev.aragent.core.ui.formatCost
import dev.aragent.core.ui.formatElapsed
import dev.aragent.core.ui.formatTokens
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.contentOrNull
import kotlinx.serialization.json.jsonPrimitive

@OptIn(ExperimentalMaterial3Api::class)
@Composable
internal fun MessageActionSheet(
    message: ChatMessage,
    onCopy: () -> Unit,
    onBranch: () -> Unit,
    onFork: () -> Unit,
    onAskBtw: () -> Unit,
    onDismiss: () -> Unit,
) {
    ModalBottomSheet(onDismissRequest = onDismiss) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .padding(horizontal = 16.dp)
                .padding(bottom = 24.dp),
            verticalArrangement = Arrangement.spacedBy(4.dp),
        ) {
            Text(
                text = if (message.role == "user") "User message" else "Agent message",
                style = MaterialTheme.typography.titleSmall,
            )
            Text(
                text = message.text.replace('\n', ' ').trim().take(180),
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                maxLines = 2,
                overflow = TextOverflow.Ellipsis,
            )
            HorizontalDivider(modifier = Modifier.padding(vertical = 4.dp))
            SheetAction(stringResource(R.string.copy), onCopy)
            SheetAction(
                label = "Branch from here",
                onClick = onBranch,
                enabled = message.id.isNotBlank(),
            )
            SheetAction("Fork session", onFork)
            SheetAction("Ask /btw", onAskBtw)
        }
    }
}

@Composable
private fun SheetAction(
    label: String,
    onClick: () -> Unit,
    enabled: Boolean = true,
) {
    TextButton(
        onClick = onClick,
        enabled = enabled,
        modifier = Modifier.fillMaxWidth(),
    ) {
        Text(label, modifier = Modifier.fillMaxWidth())
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
internal fun SubagentsHubSheet(
    subagents: List<SubagentItem>,
    onOpenTranscript: (String) -> Unit,
    onRefresh: () -> Unit,
    onDismiss: () -> Unit,
) {
    var filter by rememberSaveable { mutableStateOf("all") }
    val running = subagents.count { it.running }
    val done = subagents.size - running
    val filtered = remember(subagents, filter) {
        when (filter) {
            "running" -> subagents.filter { it.running }
            "finished" -> subagents.filterNot { it.running }
            else -> subagents
        }
    }
    ModalBottomSheet(onDismissRequest = onDismiss) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .padding(horizontal = 16.dp)
                .padding(bottom = 24.dp),
            verticalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.SpaceBetween,
            ) {
                Text(stringResource(R.string.subagents), style = MaterialTheme.typography.titleMedium)
                Row(verticalAlignment = Alignment.CenterVertically) {
                    IconButton(onClick = onRefresh) {
                        Icon(Icons.Outlined.Refresh, contentDescription = stringResource(R.string.refresh_subagents))
                    }
                    IconButton(onClick = onDismiss) {
                        Icon(Icons.Outlined.Close, contentDescription = stringResource(R.string.close_subagents))
                    }
                }
            }
            Row(
                horizontalArrangement = Arrangement.spacedBy(6.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                FilterChip(
                    selected = filter == "all",
                    onClick = { filter = "all" },
                    label = { Text(stringResource(R.string.all_count, subagents.size)) },
                )
                FilterChip(
                    selected = filter == "running",
                    onClick = { filter = "running" },
                    label = { Text(stringResource(R.string.running_count, running)) },
                )
                FilterChip(
                    selected = filter == "finished",
                    onClick = { filter = "finished" },
                    label = { Text(stringResource(R.string.finished_count, done)) },
                )
            }
            if (filtered.isEmpty()) {
                Text(
                    text = if (subagents.isEmpty()) {
                        "No subagents have been spawned in this session."
                    } else {
                        "No subagents match this filter."
                    },
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            } else {
                LazyColumn(
                    modifier = Modifier.heightIn(max = 420.dp),
                    verticalArrangement = Arrangement.spacedBy(4.dp),
                ) {
                    items(filtered, key = { it.id }, contentType = { "subagent-row" }) { subagent ->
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

private data class SessionTreeRow(val entry: SessionTreeEntry, val depth: Int, val index: Int) {
    /** Unique per DFS position; rows are stateless, so reordering only resets scroll state. */
    val rowKey: String get() = "$index:${entry.id}"
}

/** Flattens nested children so parent links can be rebuilt uniformly. */
private fun flattenTreeEntries(entries: List<SessionTreeEntry>): List<SessionTreeEntry> {
    val flat = mutableListOf<SessionTreeEntry>()
    fun visit(entry: SessionTreeEntry, parentId: String?) {
        flat += entry.copy(
            parentId = entry.parentId ?: parentId,
            children = emptyList(),
        )
        entry.children.forEach { child -> visit(child, entry.id) }
    }
    entries.forEach { visit(it, null) }
    return flat
}

/** Depth-first rows (entry + indentation depth) from flat or nested input. */
private fun buildSessionTreeRows(entries: List<SessionTreeEntry>): List<SessionTreeRow> {
    val roots = nestSessionTree(flattenTreeEntries(entries))
    val rows = mutableListOf<SessionTreeRow>()
    var index = 0
    fun visit(entry: SessionTreeEntry, depth: Int) {
        rows += SessionTreeRow(entry, depth, index++)
        entry.children.forEach { child -> visit(child, depth + 1) }
    }
    roots.forEach { visit(it, 0) }
    return rows
}

@OptIn(ExperimentalFoundationApi::class, ExperimentalMaterial3Api::class)
@Composable
internal fun SessionTreeSheet(
    entries: List<SessionTreeEntry>,
    loading: Boolean,
    onBranch: (String) -> Unit,
    onFork: (String) -> Unit,
    onRefresh: () -> Unit,
    onDismiss: () -> Unit,
) {
    val sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true)
    var filter by rememberSaveable { mutableStateOf("all") }
    var query by rememberSaveable { mutableStateOf("") }
    val rows = remember(entries) { buildSessionTreeRows(entries) }
    val activeIds = remember(rows) {
        val byId = rows.associateBy { it.entry.id }
        val ids = mutableSetOf<String>()
        rows.filter { it.entry.active }.forEach { row ->
            var current: SessionTreeEntry? = row.entry
            var guard = 0
            while (current != null && guard < 64) {
                ids += current.id
                current = current.parentId?.let { byId[it]?.entry }
                guard += 1
            }
        }
        ids
    }
    val userCount = rows.count { it.entry.role.equals("user", ignoreCase = true) }
    val activeCount = activeIds.size
    val filtered = remember(rows, filter, query, activeIds) {
        val search = query.trim()
        rows.filter { row ->
            val matchesFilter = when (filter) {
                "active" -> row.entry.id in activeIds
                "user" -> row.entry.role.equals("user", ignoreCase = true)
                else -> true
            }
            val matchesQuery = search.isEmpty() ||
                row.entry.label.contains(search, ignoreCase = true) ||
                row.entry.preview.contains(search, ignoreCase = true) ||
                row.entry.id.contains(search, ignoreCase = true)
            matchesFilter && matchesQuery
        }
    }
    ModalBottomSheet(onDismissRequest = onDismiss, sheetState = sheetState) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .padding(horizontal = 16.dp)
                .padding(bottom = 24.dp),
            verticalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.SpaceBetween,
            ) {
                Text(stringResource(R.string.session_tree), style = MaterialTheme.typography.titleMedium)
                Row(verticalAlignment = Alignment.CenterVertically) {
                    IconButton(onClick = onRefresh) {
                        Icon(Icons.Outlined.Refresh, contentDescription = stringResource(R.string.refresh_session_tree))
                    }
                    IconButton(onClick = onDismiss) {
                        Icon(Icons.Outlined.Close, contentDescription = stringResource(R.string.close_session_tree))
                    }
                }
            }
            Row(
                horizontalArrangement = Arrangement.spacedBy(6.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                FilterChip(
                    selected = filter == "all",
                    onClick = { filter = "all" },
                    label = { Text(stringResource(R.string.all_count, rows.size)) },
                )
                FilterChip(
                    selected = filter == "active",
                    onClick = { filter = "active" },
                    label = { Text(stringResource(R.string.active_count, activeCount)) },
                )
                FilterChip(
                    selected = filter == "user",
                    onClick = { filter = "user" },
                    label = { Text(stringResource(R.string.user_count, userCount)) },
                )
            }
            OutlinedTextField(
                value = query,
                onValueChange = { query = it },
                modifier = Modifier.fillMaxWidth(),
                singleLine = true,
                placeholder = { Text(stringResource(R.string.search_entries)) },
                leadingIcon = {
                    Icon(
                        imageVector = Icons.Outlined.Search,
                        contentDescription = null,
                        modifier = Modifier.size(18.dp),
                    )
                },
            )
            if (loading) {
                LinearProgressIndicator(modifier = Modifier.fillMaxWidth())
            }
            when {
                filtered.isEmpty() -> Text(
                    text = when {
                        loading -> "Loading branch tree…"
                        entries.isEmpty() -> "No branch tree available for this session."
                        else -> "No entries match this filter."
                    },
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
                else -> LazyColumn(
                    modifier = Modifier.heightIn(max = 440.dp),
                    verticalArrangement = Arrangement.spacedBy(2.dp),
                ) {
                    items(filtered, key = { it.rowKey }, contentType = { "tree-row" }) { row ->
                        SessionTreeRowItem(
                            row = row,
                            onBranch = onBranch,
                            onFork = onFork,
                        )
                    }
                }
            }
            Text(
                text = stringResource(R.string.session_tree_hint),
                style = MaterialTheme.typography.labelSmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
        }
    }
}

@OptIn(ExperimentalFoundationApi::class)
@Composable
private fun SessionTreeRowItem(
    row: SessionTreeRow,
    onBranch: (String) -> Unit,
    onFork: (String) -> Unit,
) {
    val entry = row.entry
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .heightIn(min = AragentDimensTokens.touchTarget)
            .semantics { role = Role.Button }
            .combinedClickable(
                onClick = { onBranch(entry.id) },
                onLongClick = { onFork(entry.id) },
            )
            .padding(
                start = (row.depth * 14).dp,
                top = 6.dp,
                bottom = 6.dp,
                end = 4.dp,
            ),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(6.dp),
    ) {
        Icon(
            imageVector = if (entry.children.isEmpty()) {
                AragentIcons.Outlined.Description
            } else {
                AragentIcons.Outlined.CallSplit
            },
            contentDescription = null,
            tint = if (entry.active) {
                MaterialTheme.colorScheme.primary
            } else {
                MaterialTheme.colorScheme.onSurfaceVariant
            },
            modifier = Modifier.size(14.dp),
        )
        Column(modifier = Modifier.weight(1f)) {
            Row(
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(6.dp),
            ) {
                Text(
                    text = entry.label.ifBlank { entry.id },
                    style = MaterialTheme.typography.labelMedium,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.weight(1f, fill = false),
                )
                if (entry.active) {
                    TreeBadge("active")
                }
                if (entry.active && entry.children.isEmpty()) {
                    TreeBadge("leaf")
                }
            }
            if (entry.preview.isNotBlank() && entry.preview != entry.label) {
                Text(
                    text = entry.preview.replace('\n', ' '),
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    maxLines = 2,
                    overflow = TextOverflow.Ellipsis,
                )
            }
        }
        Text(
            text = entry.role.orEmpty(),
            style = MaterialTheme.typography.labelSmall,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
            maxLines = 1,
        )
        IconButton(
            onClick = { onFork(entry.id) },
            modifier = Modifier.size(AragentDimensTokens.touchTarget),
        ) {
            Icon(
                imageVector = AragentIcons.Outlined.CallSplit,
                contentDescription = stringResource(R.string.session_tree_fork),
                tint = MaterialTheme.colorScheme.onSurfaceVariant,
                modifier = Modifier.size(16.dp),
            )
        }
    }
}

@Composable
private fun TreeBadge(text: String) {
    Surface(
        color = MaterialTheme.colorScheme.primaryContainer,
        shape = RoundedCornerShape(4.dp),
    ) {
        Text(
            text = text,
            style = MaterialTheme.typography.labelSmall,
            color = MaterialTheme.colorScheme.onPrimaryContainer,
            modifier = Modifier.padding(horizontal = 5.dp, vertical = 1.dp),
        )
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
internal fun ModelPickerSheet(
    models: List<ChatModelOption>,
    currentModel: String?,
    loading: Boolean = false,
    onRefresh: () -> Unit,
    onSelect: (ChatModelOption) -> Unit,
    onOpenRouter: () -> Unit,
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
                    model.provider.lowercase().contains(q)
            }
        }
    }

    ModalBottomSheet(onDismissRequest = onDismiss) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .padding(horizontal = 16.dp)
                .padding(bottom = 24.dp),
            verticalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.SpaceBetween,
            ) {
                Text(stringResource(R.string.select_model), style = MaterialTheme.typography.titleMedium)
                Row(
                    horizontalArrangement = Arrangement.spacedBy(4.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    IconButton(onClick = onRefresh, enabled = !loading) {
                        if (loading) {
                            CircularProgressIndicator(
                                modifier = Modifier.size(18.dp),
                                strokeWidth = 2.dp,
                            )
                        } else {
                            Icon(
                                Icons.Outlined.Refresh,
                                contentDescription = stringResource(R.string.models_refresh),
                            )
                        }
                    }
                    TextButton(onClick = onOpenRouter) {
                        Text(stringResource(R.string.router))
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
                        Icon(Icons.Outlined.Search, contentDescription = null, modifier = Modifier.size(18.dp))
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
                FilledTonalButton(onClick = onOpenRouter) {
                    Text(stringResource(R.string.open_router_panel))
                }
            } else if (models.isEmpty()) {
                Text(
                    text = stringResource(R.string.no_models_advertised_yet_ensure_the_router_is_ru),
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
                FilledTonalButton(onClick = onOpenRouter) {
                    Text(stringResource(R.string.open_router_panel))
                }
            } else if (filteredModels.isEmpty()) {
                Text(
                    text = stringResource(R.string.no_matching_models),
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            } else {
                LazyColumn(
                    modifier = Modifier.heightIn(max = 360.dp),
                    verticalArrangement = Arrangement.spacedBy(4.dp),
                ) {
                    items(filteredModels, key = { it.label }, contentType = { "model-row" }) { model ->
                        val selected = model.label == currentModel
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
                            ListItem(
                                headlineContent = { Text(model.modelId) },
                                supportingContent = { Text(model.provider) },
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

@OptIn(ExperimentalMaterial3Api::class)
@Composable
internal fun ThinkingLevelSheet(
    current: String?,
    onSelect: (String) -> Unit,
    onDismiss: () -> Unit,
) {
    val levels = listOf("off", "minimal", "low", "medium", "high")
    ModalBottomSheet(onDismissRequest = onDismiss) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .padding(horizontal = 16.dp)
                .padding(bottom = 24.dp),
            verticalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            Text(stringResource(R.string.thinking_level), style = MaterialTheme.typography.titleMedium)
            Text(
                text = stringResource(R.string.controls_how_much_reasoning_the_model_spends_bef),
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
            levels.forEach { level ->
                FilterChip(
                    selected = current == level,
                    onClick = { onSelect(level) },
                    label = { Text(level.replaceFirstChar { it.uppercase() }) },
                    leadingIcon = if (current == level) {
                        {
                            Icon(
                                imageVector = Icons.Outlined.CheckCircle,
                                contentDescription = null,
                                modifier = Modifier.size(16.dp),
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

@OptIn(ExperimentalMaterial3Api::class)
@Composable
internal fun StatsSheet(
    state: ChatUiState,
    onRefresh: () -> Unit,
    onCompactNow: (String?) -> Unit,
    onExportHtml: () -> Unit,
    onLoadNextMessagesPage: () -> Unit,
    onLoadFirstMessagesPage: () -> Unit,
    onLoadContextBreakdown: () -> Unit = {},
    onDismiss: () -> Unit,
) {
    val usage = state.contextUsage
    val stats = state.sessionStats
    val messageCount = stats?.totalMessages ?: state.totalMessagesCount
    LaunchedEffect(Unit) { onLoadContextBreakdown() }
    ModalBottomSheet(onDismissRequest = onDismiss) {
        LazyColumn(
            modifier = Modifier
                .fillMaxWidth()
                .padding(horizontal = 16.dp)
                .padding(bottom = 24.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            item(key = "stats-header", contentType = "sheet-header") {
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.SpaceBetween,
                ) {
                    Text(stringResource(R.string.stats_compaction), style = MaterialTheme.typography.titleMedium)
                    IconButton(onClick = onRefresh) {
                        Icon(Icons.Outlined.Refresh, contentDescription = stringResource(R.string.refresh_stats))
                    }
                }
            }

            item(key = "stats-context-usage", contentType = "stats-section") {
                Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    Text(stringResource(R.string.context_usage), style = MaterialTheme.typography.labelLarge)
                    if (usage != null) {
                        val percent = (usage.fraction * 100f).coerceIn(0f, 100f).toInt()
                        Text(
                            text = "${formatTokens(usage.usedTokens)} of " +
                                "${formatTokens(usage.maxTokens)} tokens ($percent%)",
                            style = MaterialTheme.typography.bodySmall,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                        )
                        LinearProgressIndicator(
                            progress = { usage.fraction },
                            modifier = Modifier.fillMaxWidth(),
                        )
                        if (usage.message.isNotBlank()) {
                            Text(
                                text = usage.message,
                                style = MaterialTheme.typography.bodySmall,
                                color = MaterialTheme.colorScheme.onSurfaceVariant,
                            )
                        }
                    } else {
                        Text(
                            text = stringResource(R.string.context_usage_is_not_reported_by_the_runtime),
                            style = MaterialTheme.typography.bodySmall,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                        )
                    }
                }
            }

            item(key = "stats-thresholds", contentType = "stats-section") {
                ContextThresholdBar(
                    fraction = usage?.fraction ?: ((state.contextBreakdown?.percent ?: 0f) / 100f),
                    tokens = state.contextBreakdown?.totalTokens ?: usage?.usedTokens ?: 0L,
                )
            }

            state.contextBreakdown?.let { breakdown ->
                item(key = "stats-breakdown-summary", contentType = "stats-section") {
                    Row(
                        modifier = Modifier.fillMaxWidth(),
                        horizontalArrangement = Arrangement.SpaceBetween,
                    ) {
                        Text(
                            text = "${formatTokens(breakdown.totalTokens)} / " +
                                "${formatTokens(breakdown.contextWindow)} tokens",
                            style = MaterialTheme.typography.bodySmall,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                        )
                        Text(
                            text = "${formatTokens(breakdown.freeTokens)} free · " +
                                "${formatTokens(breakdown.autoCompactBuffer)} buffer",
                            style = MaterialTheme.typography.bodySmall,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                        )
                    }
                }
                items(
                    items = breakdown.categories,
                    key = { it.key },
                    contentType = { "context-category" },
                ) { category ->
                    Column(verticalArrangement = Arrangement.spacedBy(2.dp)) {
                        Row(
                            modifier = Modifier.fillMaxWidth(),
                            horizontalArrangement = Arrangement.SpaceBetween,
                        ) {
                            Text(
                                text = category.label,
                                style = MaterialTheme.typography.labelMedium,
                            )
                            Text(
                                text = "${formatTokens(category.tokens)} · " +
                                    "%.0f%%".format(category.percent),
                                style = MaterialTheme.typography.labelSmall,
                                color = MaterialTheme.colorScheme.onSurfaceVariant,
                            )
                        }
                        LinearProgressIndicator(
                            progress = { (category.percent / 100f).coerceIn(0f, 1f) },
                            modifier = Modifier.fillMaxWidth(),
                        )
                    }
                }
            }

            item(key = "stats-session", contentType = "stats-section") {
                if (stats != null) {
                    Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
                        StatRow(
                            "Messages",
                            "${stats.totalMessages} (${stats.userMessages} user / " +
                                "${stats.assistantMessages} assistant)",
                        )
                        StatRow("Tool calls", stats.toolCalls.toString())
                        StatRow(
                            "Tokens",
                            "${formatTokens(stats.tokensIn)} in / " +
                                "${formatTokens(stats.tokensOut)} out",
                        )
                        StatRow("Cost", formatCost(stats.costUsd))
                        StatRow("Duration", formatElapsed(stats.durationMs))
                    }
                } else {
                    StatsSkeleton()
                }
            }

            if (state.messagesNextCursor != null || messageCount > 100) {
                item(key = "stats-paging", contentType = "stats-section") {
                    Row(
                        modifier = Modifier.fillMaxWidth(),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.SpaceBetween,
                    ) {
                        Column(modifier = Modifier.weight(1f)) {
                            Text(stringResource(R.string.message_paging), style = MaterialTheme.typography.labelLarge)
                            Text(
                                text = when {
                                    state.streaming || state.compacting ->
                                        "Paging is paused while the agent is running."
                                    state.messagesNextCursor != null -> "Browsing paged history."
                                    else -> "Load the conversation from the oldest message."
                                },
                                style = MaterialTheme.typography.bodySmall,
                                color = MaterialTheme.colorScheme.onSurfaceVariant,
                            )
                        }
                        val pagingEnabled =
                            !state.loadingMessagesPage && !state.streaming && !state.compacting
                        if (state.messagesNextCursor != null) {
                            FilledTonalButton(
                                onClick = onLoadNextMessagesPage,
                                enabled = pagingEnabled,
                            ) {
                                Text(if (state.loadingMessagesPage) "Loading…" else "Load next page")
                            }
                        } else {
                            FilledTonalButton(
                                onClick = onLoadFirstMessagesPage,
                                enabled = pagingEnabled,
                            ) {
                                Text(
                                    if (state.loadingMessagesPage) {
                                        "Loading…"
                                    } else {
                                        "Browse from start (paged)"
                                    },
                                )
                            }
                        }
                    }
                }
            }

            item(key = "stats-divider-compact", contentType = "stats-divider") {
                HorizontalDivider(color = MaterialTheme.colorScheme.outlineVariant.copy(alpha = 0.5f))
            }

            item(key = "stats-compact", contentType = "stats-section") {
                FilledTonalButton(
                    onClick = { onCompactNow(null) },
                    enabled = !state.compacting,
                ) {
                    if (state.compacting) {
                        CircularProgressIndicator(
                            modifier = Modifier.size(16.dp),
                            strokeWidth = 2.dp,
                        )
                        Spacer(Modifier.width(8.dp))
                        Text(stringResource(R.string.compacting))
                    } else {
                        Text(stringResource(R.string.compact_now))
                    }
                }
            }

            item(key = "stats-divider-export", contentType = "stats-divider") {
                HorizontalDivider(color = MaterialTheme.colorScheme.outlineVariant.copy(alpha = 0.5f))
            }

            item(key = "stats-export", contentType = "stats-section") {
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    FilledTonalButton(onClick = onExportHtml) {
                        Text(stringResource(R.string.export_html))
                    }
                }
            }
            state.exportedHtmlPath?.let { path ->
                item(key = "stats-export-path", contentType = "stats-section") {
                    Text(
                        text = stringResource(R.string.saved_path, path),
                        style = AragentMono.body,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                        maxLines = 2,
                        overflow = TextOverflow.Ellipsis,
                    )
                }
            }
        }
    }
}

/** Placeholder bars while the runtime has not answered stats yet. */
@Composable
private fun StatsSkeleton(modifier: Modifier = Modifier) {
    Column(
        modifier = modifier.fillMaxWidth(),
        verticalArrangement = Arrangement.spacedBy(AragentSpacingTokens.sm),
    ) {
        Spacer(
            Modifier
                .fillMaxWidth()
                .height(AragentSpacingTokens.md)
                .clip(MaterialTheme.shapes.small)
                .background(MaterialTheme.colorScheme.surfaceContainerHighest),
        )
        Spacer(
            Modifier
                .fillMaxWidth(0.85f)
                .height(AragentSpacingTokens.md)
                .clip(MaterialTheme.shapes.small)
                .background(MaterialTheme.colorScheme.surfaceContainerHighest),
        )
        Spacer(
            Modifier
                .fillMaxWidth(0.6f)
                .height(AragentSpacingTokens.md)
                .clip(MaterialTheme.shapes.small)
                .background(MaterialTheme.colorScheme.surfaceContainerHighest),
        )
    }
}

@Composable
private fun StatRow(label: String, value: String) {
    Row(
        modifier = Modifier.fillMaxWidth(),
        horizontalArrangement = Arrangement.SpaceBetween,
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Text(
            text = label,
            style = MaterialTheme.typography.bodySmall,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
        )
        Text(
            text = value,
            style = AragentMono.body,
        )
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
internal fun BranchPickerSheet(
    messages: List<BranchMessage>,
    onSelect: (String) -> Unit,
    onRefresh: () -> Unit,
    onDismiss: () -> Unit,
) {
    ModalBottomSheet(onDismissRequest = onDismiss) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .padding(horizontal = 16.dp)
                .padding(bottom = 24.dp),
            verticalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.SpaceBetween,
            ) {
                Text(stringResource(R.string.branch_from_a_message), style = MaterialTheme.typography.titleMedium)
                IconButton(onClick = onRefresh) {
                    Icon(Icons.Outlined.Refresh, contentDescription = stringResource(R.string.refresh_branch_points))
                }
            }
            Text(
                text = stringResource(R.string.select_a_user_message_to_rewind_the_conversation),
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
            if (messages.isEmpty()) {
                Text(
                    text = stringResource(R.string.no_branch_points_loaded_tap_refresh_to_load_them),
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            } else {
                LazyColumn(
                    modifier = Modifier.heightIn(max = 420.dp),
                    verticalArrangement = Arrangement.spacedBy(4.dp),
                ) {
                    items(messages, key = { it.entryId }, contentType = { "branch-row" }) { entry ->
                        Surface(
                            color = MaterialTheme.colorScheme.surfaceContainerLow,
                            shape = MaterialTheme.shapes.small,
                            modifier = Modifier
                                .fillMaxWidth()
                                .clickable { onSelect(entry.entryId) },
                        ) {
                            ListItem(
                                headlineContent = {
                                    Text(
                                        text = entry.text.ifBlank { "(empty message)" },
                                        maxLines = 2,
                                        overflow = TextOverflow.Ellipsis,
                                    )
                                },
                                supportingContent = {
                                    Text(
                                        text = entry.entryId,
                                        style = AragentMono.label,
                                        maxLines = 1,
                                        overflow = TextOverflow.Ellipsis,
                                    )
                                },
                            )
                        }
                    }
                }
            }
        }
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
internal fun SubagentTranscriptSheet(
    transcript: SubagentTranscript?,
    loading: Boolean,
    onClose: () -> Unit,
) {
    ModalBottomSheet(onDismissRequest = onClose) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .padding(horizontal = 16.dp)
                .padding(bottom = 24.dp),
            verticalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.SpaceBetween,
            ) {
                Text(stringResource(R.string.subagent_transcript), style = MaterialTheme.typography.titleMedium)
                Row(
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(4.dp),
                ) {
                    if (loading) {
                        CircularProgressIndicator(
                            modifier = Modifier.size(16.dp),
                            strokeWidth = 2.dp,
                        )
                    }
                    IconButton(onClick = onClose) {
                        Icon(Icons.Outlined.Close, contentDescription = stringResource(R.string.close_transcript))
                    }
                }
            }
            transcript?.let { item ->
                val label = item.subagentId?.takeIf { it.isNotBlank() }
                    ?: item.sessionFile.takeIf { it.isNotBlank() }
                label?.let {
                    Text(
                        text = it,
                        style = MaterialTheme.typography.labelMedium,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                }
                if (item.messages.isEmpty()) {
                    Text(
                        text = stringResource(R.string.no_messages_in_this_transcript_yet),
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                } else {
                    LazyColumn(
                        modifier = Modifier.heightIn(max = 420.dp),
                        verticalArrangement = Arrangement.spacedBy(8.dp),
                    ) {
                        itemsIndexed(
                            items = item.messages,
                            key = { index, message -> "transcript-$index-${message.id}" },
                            contentType = { _, message ->
                                if (message.customType == "advisor") {
                                    "transcript-advisor"
                                } else {
                                    "transcript-${message.role}"
                                }
                            },
                        ) { _, message ->
                            TranscriptMessageRow(message)
                        }
                    }
                }
            }
            if (transcript == null && loading) {
                Text(
                    text = stringResource(R.string.loading_transcript),
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }
        }
    }
}

@Composable
private fun TranscriptMessageRow(message: ChatMessage) {
    val advisor = message.customType == "advisor"
    Surface(
        color = if (advisor) {
            MaterialTheme.colorScheme.tertiaryContainer.copy(alpha = 0.4f)
        } else {
            MaterialTheme.colorScheme.surfaceContainerLow
        },
        shape = MaterialTheme.shapes.small,
        modifier = Modifier.fillMaxWidth(),
    ) {
        Column(
            modifier = Modifier.padding(10.dp),
            verticalArrangement = Arrangement.spacedBy(4.dp),
        ) {
            Text(
                text = when {
                    advisor -> "Advisor"
                    message.role == "user" -> "User"
                    message.role == "assistant" -> "Assistant"
                    else -> message.role.replaceFirstChar { it.uppercase() }
                },
                style = MaterialTheme.typography.labelSmall,
                color = if (advisor) {
                    MaterialTheme.colorScheme.tertiary
                } else {
                    MaterialTheme.colorScheme.primary
                },
            )
            if (message.thinking.isNotBlank()) {
                Text(
                    text = stringResource(R.string.thinking_chars, message.thinking.length),
                    style = MaterialTheme.typography.labelSmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }
            if (message.text.isNotBlank()) {
                SelectionContainer {
                    MarkdownText(
                        text = message.text,
                        modifier = Modifier.fillMaxWidth(),
                    )
                }
            }
        }
    }
}

@Composable
internal fun PendingOpenUrlDialog(url: String, onDismiss: () -> Unit) {
    val context = LocalContext.current
    @Suppress("DEPRECATION")
    val clipboard = LocalClipboardManager.current
    val safeUrl = url.trim()
    if (!isSafeHttpsUrl(safeUrl)) {
        LaunchedEffect(safeUrl) { onDismiss() }
        return
    }
    AlertDialog(
        onDismissRequest = onDismiss,
        title = { Text(stringResource(R.string.open_external_link)) },
        text = {
            Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                Text(
                    text = stringResource(R.string.the_runtime_wants_to_open_this_url),
                    style = MaterialTheme.typography.bodyMedium,
                )
                SelectionContainer {
                    Text(
                        text = safeUrl,
                        style = AragentMono.body,
                    )
                }
            }
        },
        confirmButton = {
            TextButton(
                onClick = {
                    launchCustomTabUrl(context, safeUrl)
                    onDismiss()
                },
            ) {
                Icon(
                    imageVector = AragentIcons.AutoMirrored.Outlined.OpenInNew,
                    contentDescription = null,
                    modifier = Modifier.size(16.dp),
                )
                Spacer(Modifier.width(6.dp))
                Text(stringResource(R.string.open))
            }
        },
        dismissButton = {
            Row {
                TextButton(
                    onClick = { clipboard.setText(AnnotatedString(safeUrl)) },
                ) {
                    Text(stringResource(R.string.copy))
                }
                TextButton(onClick = onDismiss) {
                    Text(stringResource(R.string.close))
                }
            }
        },
    )
}

@Composable
internal fun DialogPrompt(
    dialog: ExtensionUiRequest,
    onAnswerConfirmed: (Boolean) -> Unit,
    onAnswerValue: (String) -> Unit,
    onCancel: () -> Unit,
) {
    var input by remember(dialog.id) {
        mutableStateOf(dialog.prefill ?: dialog.default ?: "")
    }
    var selected by remember(dialog.id) {
        mutableStateOf(
            dialog.default?.takeIf { dialog.method == "select" && it in dialog.options },
        )
    }
    val otherOption = dialog.options.firstOrNull { it.startsWith("Other (type your own)") }
    var otherMode by remember(dialog.id) {
        mutableStateOf(selected != null && selected == otherOption)
    }
    var otherInput by remember(dialog.id) {
        mutableStateOf(dialog.prefill.orEmpty())
    }

    val confirm: () -> Unit = {
        when (dialog.method) {
            "confirm" -> onAnswerConfirmed(true)
            "select" -> if (otherMode) {
                otherInput.trim().takeIf { it.isNotEmpty() }?.let(onAnswerValue)
            } else {
                selected?.let(onAnswerValue)
            }
            else -> onAnswerValue(input)
        }
    }
    val canConfirm = when (dialog.method) {
        "select" -> if (otherMode) otherInput.isNotBlank() else selected != null
        "input", "editor" -> input.isNotBlank()
        else -> true
    }

    AlertDialog(
        onDismissRequest = onCancel,
        title = { Text(dialog.title ?: "Agent needs input") },
        text = {
            Column(
                modifier = Modifier.verticalScroll(rememberScrollState()),
                verticalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                dialog.message?.let { Text(it, style = MaterialTheme.typography.bodyMedium) }
                when (dialog.method) {
                    "select" -> {
                    dialog.options.forEachIndexed { index, option ->
                        val recommended = option.contains("recommended", ignoreCase = true)
                        val description = optionDescription(dialog.optionDetails.getOrNull(index))
                        val isOther = option == otherOption
                        Column(verticalArrangement = Arrangement.spacedBy(2.dp)) {
                            FilterChip(
                                selected = if (isOther) otherMode else selected == option,
                                onClick = {
                                    if (isOther) {
                                        otherMode = true
                                    } else {
                                        otherMode = false
                                        selected = option
                                    }
                                },
                                label = {
                                    Row(
                                        verticalAlignment = Alignment.CenterVertically,
                                        horizontalArrangement = Arrangement.spacedBy(4.dp),
                                    ) {
                                        Text(option)
                                        if (recommended) {
                                            Text(
                                                text = stringResource(R.string.recommended),
                                                style = MaterialTheme.typography.labelSmall,
                                                color = MaterialTheme.colorScheme.primary,
                                            )
                                        }
                                    }
                                },
                            )
                            description?.takeIf { it.isNotBlank() }?.let { hint ->
                                Text(
                                    text = hint,
                                    style = MaterialTheme.typography.bodySmall,
                                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                                    modifier = Modifier.padding(start = 8.dp),
                                )
                            }
                        }
                    }
                    if (dialog.method == "select" && otherMode) {
                        OutlinedTextField(
                            value = otherInput,
                            onValueChange = { otherInput = it },
                            modifier = Modifier.fillMaxWidth(),
                            label = { Text(stringResource(R.string.your_answer)) },
                            singleLine = true,
                        )
                    }
                    }
                    "input", "editor" -> OutlinedTextField(
                        value = input,
                        onValueChange = { input = it },
                        modifier = Modifier.fillMaxWidth(),
                        label = { Text(if (dialog.method == "editor") "Editor" else "Response") },
                        placeholder = dialog.placeholder?.let { hint ->
                            { Text(hint, style = MaterialTheme.typography.bodySmall) }
                        },
                        minLines = if (dialog.method == "editor") 4 else 1,
                        maxLines = if (dialog.method == "editor") 12 else 4,
                    )
                }
            }
        },
        confirmButton = {
            TextButton(onClick = confirm, enabled = canConfirm) { Text(stringResource(R.string.confirm)) }
        },
        dismissButton = {
            TextButton(onClick = onCancel) { Text(stringResource(R.string.cancel)) }
        },
    )
}

private fun optionDescription(element: JsonElement?): String? =
    (element as? JsonObject)?.get("description")?.jsonPrimitive?.contentOrNull

@OptIn(ExperimentalMaterial3Api::class)
@Composable
internal fun QueueSheet(
    steering: List<String>,
    followUp: List<String>,
    onRemoveQueued: (String, Int) -> Unit,
    onRefresh: () -> Unit,
    onDismiss: () -> Unit,
) {
    ModalBottomSheet(onDismissRequest = onDismiss) {
        LazyColumn(
            modifier = Modifier
                .fillMaxWidth()
                .padding(horizontal = 16.dp)
                .padding(bottom = 24.dp),
            verticalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            item(key = "queue-header", contentType = "sheet-header") {
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.SpaceBetween,
                ) {
                    Text(stringResource(R.string.queue_title), style = MaterialTheme.typography.titleMedium)
                    IconButton(onClick = onRefresh) {
                        Icon(Icons.Outlined.Refresh, contentDescription = stringResource(R.string.refresh_queue))
                    }
                }
            }
            if (steering.isEmpty() && followUp.isEmpty()) {
                item(key = "queue-empty", contentType = "sheet-empty") {
                    Text(
                        text = stringResource(R.string.queue_empty),
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                }
            }
            if (steering.isNotEmpty()) {
                item(key = "queue-steering", contentType = "sheet-section") {
                    Text(stringResource(R.string.queue_section_steering), style = MaterialTheme.typography.labelLarge)
                }
                itemsIndexed(
                    items = steering,
                    key = { index, entry -> "steering-$index-$entry" },
                    contentType = { _, _ -> "queue-row" },
                ) { index, entry ->
                    QueueRow(entry = entry, onRemove = { onRemoveQueued("steering", index) })
                }
            }
            if (followUp.isNotEmpty()) {
                item(key = "queue-follow-up", contentType = "sheet-section") {
                    Text(stringResource(R.string.queue_section_follow_up), style = MaterialTheme.typography.labelLarge)
                }
                itemsIndexed(
                    items = followUp,
                    key = { index, entry -> "follow-up-$index-$entry" },
                    contentType = { _, _ -> "queue-row" },
                ) { index, entry ->
                    QueueRow(entry = entry, onRemove = { onRemoveQueued("followUp", index) })
                }
            }
        }
    }
}

@Composable
private fun QueueRow(entry: String, onRemove: () -> Unit) {
    Surface(
        color = MaterialTheme.colorScheme.surfaceContainer,
        shape = MaterialTheme.shapes.small,
        modifier = Modifier.fillMaxWidth(),
    ) {
        Row(
            modifier = Modifier.padding(horizontal = 10.dp, vertical = 6.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            Text(
                text = entry,
                style = MaterialTheme.typography.bodySmall,
                maxLines = 2,
                overflow = TextOverflow.Ellipsis,
                modifier = Modifier.weight(1f),
            )
            TextButton(onClick = onRemove) { Text(stringResource(R.string.remove)) }
        }
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
internal fun PromptHistorySheet(
    history: List<String>,
    onPick: (String) -> Unit,
    onDismiss: () -> Unit,
) {
    var query by remember { mutableStateOf("") }
    val filtered = remember(history, query) {
        val needle = query.trim()
        if (needle.isEmpty()) history else history.filter { it.contains(needle, ignoreCase = true) }
    }
    ModalBottomSheet(onDismissRequest = onDismiss) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .padding(horizontal = 16.dp)
                .padding(bottom = 24.dp),
            verticalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            Text(stringResource(R.string.prompt_history), style = MaterialTheme.typography.titleMedium)
            OutlinedTextField(
                value = query,
                onValueChange = { query = it },
                singleLine = true,
                label = { Text(stringResource(R.string.search_prompts)) },
                modifier = Modifier.fillMaxWidth(),
            )
            LazyColumn(
                modifier = Modifier
                    .fillMaxWidth()
                    .heightIn(max = 360.dp),
                verticalArrangement = Arrangement.spacedBy(4.dp),
            ) {
                itemsIndexed(
                    items = filtered,
                    key = { index, prompt -> "history-$index-$prompt" },
                    contentType = { _, _ -> "history-row" },
                ) { _, prompt ->
                    Surface(
                        color = MaterialTheme.colorScheme.surfaceContainer,
                        shape = MaterialTheme.shapes.small,
                        modifier = Modifier
                            .fillMaxWidth()
                            .clickable { onPick(prompt) },
                    ) {
                        Text(
                            text = prompt,
                            style = MaterialTheme.typography.bodySmall,
                            maxLines = 3,
                            overflow = TextOverflow.Ellipsis,
                            modifier = Modifier.padding(horizontal = 10.dp, vertical = 8.dp),
                        )
                    }
                }
            }
        }
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
internal fun CopySheet(
    message: ChatMessage,
    allMessages: List<ChatMessage>,
    bashOutput: String?,
    onDismiss: () -> Unit,
) {
    @Suppress("DEPRECATION")
    val clipboard = LocalClipboardManager.current
    val options = remember(message, allMessages, bashOutput) {
        buildCopyOptions(message, allMessages, bashOutput)
    }
    ModalBottomSheet(onDismissRequest = onDismiss) {
        LazyColumn(
            modifier = Modifier
                .fillMaxWidth()
                .padding(horizontal = 16.dp)
                .padding(bottom = 24.dp),
            verticalArrangement = Arrangement.spacedBy(4.dp),
        ) {
            item(key = "copy-title", contentType = "sheet-header") {
                Text(stringResource(R.string.copy), style = MaterialTheme.typography.titleMedium)
            }
            items(
                items = options,
                key = { it.label },
                contentType = { "copy-option" },
            ) { option ->
                TextButton(
                    onClick = {
                        clipboard.setText(AnnotatedString(option.text))
                        onDismiss()
                    },
                    enabled = option.text.isNotBlank(),
                    modifier = Modifier.fillMaxWidth(),
                ) {
                    Text(option.label, modifier = Modifier.fillMaxWidth())
                }
            }
        }
    }
}

private data class CopyOption(val label: String, val text: String)

private fun buildCopyOptions(
    message: ChatMessage,
    allMessages: List<ChatMessage>,
    bashOutput: String?,
): List<CopyOption> {
    val codeBlocks = Regex("```[^\\n]*\\n([\\s\\S]*?)```")
        .findAll(message.text)
        .joinToString("\n\n") { it.groupValues[1].trimEnd() }
    val quotes = message.text.lines()
        .filter { it.trimStart().startsWith(">") }
        .joinToString("\n") { it.trimStart().removePrefix(">").trim() }
    val transcript = allMessages.joinToString("\n\n") { "${it.role}: ${it.text}" }
    return listOf(
        CopyOption("Full response", message.text),
        CopyOption("Code blocks", codeBlocks),
        CopyOption("Quotes", quotes),
        CopyOption("Whole conversation", transcript),
        CopyOption("Last bash output", bashOutput.orEmpty()),
    )
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
internal fun BtwSheet(
    ask: BtwAsk,
    onAsk: (String) -> Unit,
    onDismiss: () -> Unit,
) {
    var question by remember(ask.question) { mutableStateOf(ask.question) }
    ModalBottomSheet(onDismissRequest = onDismiss) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .verticalScroll(rememberScrollState())
                .padding(horizontal = 16.dp)
                .padding(bottom = 24.dp),
            verticalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            Text(stringResource(R.string.side_question), style = MaterialTheme.typography.titleMedium)
            Text(
                text = stringResource(R.string.uses_the_current_session_context_without_adding_),
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
            OutlinedTextField(
                value = question,
                onValueChange = { question = it },
                label = { Text(stringResource(R.string.question)) },
                minLines = 2,
                maxLines = 5,
                modifier = Modifier.fillMaxWidth(),
            )
            FilledTonalButton(
                onClick = { onAsk(question) },
                enabled = question.isNotBlank() && !ask.loading,
            ) {
                Text(if (ask.loading) "Asking…" else "Ask")
            }
            ask.error?.let { error ->
                ErrorBannerCard(errorText = error, onDismiss = {})
            }
            ask.answer?.let { answer ->
                SelectionContainer {
                    Text(answer, style = MaterialTheme.typography.bodyMedium)
                }
            }
            ask.usage?.takeIf { it.isNotBlank() }?.let { usage ->
                Text(
                    text = usage,
                    style = AragentMono.label,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }
        }
    }
}

@Composable
private fun ContextThresholdBar(fraction: Float, tokens: Long) {
    val clamped = fraction.coerceIn(0f, 1f)
    Column(verticalArrangement = Arrangement.spacedBy(2.dp)) {
        LinearProgressIndicator(
            progress = { clamped },
            modifier = Modifier.fillMaxWidth(),
        )
        Row(
            modifier = Modifier.fillMaxWidth(),
            horizontalArrangement = Arrangement.SpaceBetween,
        ) {
            listOf(
                Triple(50, 150_000L, "50% / 150k"),
                Triple(70, 270_000L, "70% / 270k"),
                Triple(90, 500_000L, "90% / 500k"),
            ).forEach { (percent, tokenLimit, label) ->
                val reached = clamped * 100f >= percent || tokens >= tokenLimit
                Text(
                    text = label,
                    style = MaterialTheme.typography.labelSmall,
                    color = if (reached) {
                        MaterialTheme.colorScheme.error
                    } else {
                        MaterialTheme.colorScheme.onSurfaceVariant
                    },
                )
            }
        }
    }
}

