package dev.aragent.app

import android.Manifest
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.net.Uri
import android.os.Build
import android.os.Environment
import android.provider.Settings
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.Delete
import androidx.compose.material.icons.outlined.Refresh
import androidx.compose.material.icons.outlined.Search
import androidx.compose.material.icons.outlined.Share
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.BottomSheetDefaults
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.FilledTonalButton
import androidx.compose.material3.FilterChip
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.PrimaryScrollableTabRow
import androidx.compose.material3.Surface
import androidx.compose.material3.Switch
import androidx.compose.material3.Tab
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.runtime.toMutableStateList
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.platform.LocalClipboardManager
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.pluralStringResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.input.PasswordVisualTransformation
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.core.content.ContextCompat
import dev.aragent.core.data.log.LogEntry
import dev.aragent.core.data.log.LogFilter
import dev.aragent.core.data.log.LogLevel
import dev.aragent.core.data.log.LogSnapshotRepository
import dev.aragent.core.data.log.LogSource
import dev.aragent.core.data.rpc.InspectorContextFile
import dev.aragent.core.data.rpc.InspectorMcpServer
import dev.aragent.core.data.rpc.InspectorMemoryEntry
import dev.aragent.core.data.rpc.InspectorSection
import dev.aragent.core.data.rpc.InspectorSkill
import dev.aragent.core.data.rpc.InspectorSnapshot
import dev.aragent.core.ui.ActionRow
import dev.aragent.core.ui.AragentIcons
import dev.aragent.core.ui.AragentMono
import dev.aragent.core.ui.AragentPill
import dev.aragent.core.ui.AragentSpacingTokens
import dev.aragent.core.ui.ErrorStateCard
import dev.aragent.core.ui.ListRowItem
import dev.aragent.core.ui.LoadingRow
import dev.aragent.core.ui.LocalStatusColors
import dev.aragent.core.ui.ScrollableChipRow
import dev.aragent.core.ui.SectionHeader
import dev.aragent.core.ui.StatusTone
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonNull
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.booleanOrNull
import kotlinx.serialization.json.contentOrNull
import java.text.SimpleDateFormat
import java.util.Date
import java.util.Locale
import kotlin.math.abs

private val APPROVAL_MODES = listOf(
    "yolo" to R.string.approval_yolo,
    "write" to R.string.approval_write,
    "ask" to R.string.approval_ask,
)

/**
 * Android settings categories, mirroring `omp`'s `TAB_METADATA` order and
 * `TAB_GROUPS` section order.
 */
private data class OmpTab(
    val id: String,
    val label: String,
    val icon: ImageVector,
    val groups: List<String>,
)

private val OMP_TABS = listOf(
    OmpTab(
        "appearance", "Appearance", AragentIcons.Outlined.AutoAwesome,
        listOf("Theme", "Composer", "Status Line", "Display", "Images"),
    ),
    OmpTab(
        "model", "Model", AragentIcons.Outlined.SmartToy,
        listOf("Thinking", "Sampling", "Prompt", "Retry & Fallback", "Advisor", "Prewalk", "Vision"),
    ),
    OmpTab(
        "interaction", "Interaction", AragentIcons.Outlined.Groups,
        listOf(
            "Input", "Approvals", "Notifications", "Speech", "Collab", "Magic Keywords",
            "Startup & Updates", "Power (macOS)", "Agent", "Git",
        ),
    ),
    OmpTab(
        "context", "Context", AragentIcons.Outlined.AccountTree,
        listOf("General", "Compaction", "Rules (TTSR)", "Experimental"),
    ),
    OmpTab(
        "memory", "Memory", AragentIcons.Outlined.Psychology,
        listOf("General", "Auto-Learn", "Mnemopi", "Hindsight"),
    ),
    OmpTab(
        "files", "Files", AragentIcons.Outlined.Folder,
        listOf("Editing", "Reading", "Read Summaries", "LSP"),
    ),
    OmpTab(
        "shell", "Shell", AragentIcons.Outlined.Terminal,
        listOf("Bash", "Eval & Runtimes"),
    ),
    OmpTab(
        "tools", "Tools", AragentIcons.Outlined.Code,
        listOf(
            "Available Tools", "Todos", "Grep & Browser", "Computer", "GitHub",
            "Output Limits", "Execution", "Discovery & MCP", "Extensions", "Developer",
        ),
    ),
    OmpTab(
        "tasks", "Tasks", AragentIcons.Outlined.Checklist,
        listOf("Modes", "Subagents", "Isolation", "Commands & Skills"),
    ),
    OmpTab(
        "providers", "Providers", AragentIcons.Outlined.Router,
        listOf("Services", "Fireworks", "Tiny Model", "Protocol", "Timeouts", "Privacy"),
    ),
)

private data class SheetTab(val id: String, val label: String, val icon: ImageVector)

private val SHEET_TABS: List<SheetTab> = buildList {
    add(SheetTab("agent", "Agent", AragentIcons.Outlined.Tune))
    OMP_TABS.forEach { add(SheetTab(it.id, it.label, it.icon)) }
    add(SheetTab("inspector", "Inspector", AragentIcons.Outlined.Security))
    add(SheetTab("storage", "Storage", AragentIcons.Outlined.Folder))
    add(SheetTab("diagnostics", "Diagnostics", AragentIcons.Outlined.BarChart))
}

/** Tabs backed by native state rather than the schema catalog. */
private val NATIVE_SHEET_TABS = setOf("agent", "inspector", "storage", "diagnostics")

/** Settings the Android runtime rejects or that only make sense on a desktop TUI. */
private val UNSUPPORTED_SETTINGS = setOf("temperature", "topP", "topK")
private val DESKTOP_ONLY_PREFIXES = listOf("terminal.", "power.")
private val DESKTOP_ONLY_PATHS = setOf("power.sleepPrevention", "terminal.showImages", "terminal.showProgress")

/** Duplicated by live Agent-tab controls; hidden from the schema tabs. */
private val AGENT_OWNED_SCHEMA_PATHS = setOf(
    "tools.approvalMode",
    "steeringMode",
    "followUpMode",
    "interruptMode",
    "compaction.enabled",
)

private data class CatalogSetting(
    val path: String,
    val type: String,
    val credential: Boolean,
    val values: List<String>,
    val defaultElement: JsonElement?,
    val effective: JsonElement?,
    val modified: Boolean,
    val redacted: Boolean,
    val tab: String,
    val group: String,
    val label: String,
    val description: String,
) {
    fun resolved(): JsonElement? = effective ?: defaultElement

    fun isDesktopOnly(): Boolean =
        path in DESKTOP_ONLY_PATHS || DESKTOP_ONLY_PREFIXES.any(path::startsWith)

    fun isUnsupported(): Boolean = path in UNSUPPORTED_SETTINGS
}

private fun parseCatalogSettings(catalog: JsonElement?): List<CatalogSetting> {
    val array = ((catalog as? JsonObject)?.get("settings") as? JsonArray) ?: return emptyList()
    return array.mapNotNull { element ->
        val obj = element as? JsonObject ?: return@mapNotNull null
        val ui = obj["ui"] as? JsonObject ?: return@mapNotNull null
        val path = obj.jsonString("path")?.takeIf { it.isNotBlank() } ?: return@mapNotNull null
        val tab = ui.jsonString("tab")?.takeIf { it.isNotBlank() } ?: return@mapNotNull null
        CatalogSetting(
            path = path,
            type = obj.jsonString("type") ?: "string",
            credential = obj.jsonBool("credential") == true,
            values = (obj["values"] as? JsonArray).orEmpty().mapNotNull { value ->
                (value as? JsonPrimitive)?.contentOrNull?.takeIf { it.isNotBlank() }
            },
            defaultElement = obj["default"]?.takeIf { it !is JsonNull },
            effective = obj["effectiveValue"]?.takeIf { it !is JsonNull },
            modified = obj.jsonBool("isModified") == true,
            redacted = obj.jsonBool("redacted") == true,
            tab = tab,
            group = ui.jsonString("group").orEmpty(),
            label = ui.jsonString("label") ?: path,
            description = ui.jsonString("description").orEmpty(),
        )
    }
}

private fun CatalogSetting.hiddenByCondition(values: Map<String, JsonElement?>): Boolean {
    fun text(path: String): String? =
        (values[path] as? JsonPrimitive)?.takeIf { it !is JsonNull }?.contentOrNull

    fun flag(path: String): Boolean =
        (values[path] as? JsonPrimitive)?.booleanOrNull == true

    return when {
        (path.startsWith("advisor.") && path != "advisor.enabled") || path == "tier.advisor" ->
            !flag("advisor.enabled")
        path.startsWith("autolearn.") && path != "autolearn.enabled" ->
            !flag("autolearn.enabled")
        (path.startsWith("hindsight.") || path.startsWith("memory.hindsight.")) &&
            path != "memory.backend" -> text("memory.backend") != "hindsight"
        (path.startsWith("mnemopi.") || path.startsWith("memory.mnemopi.")) &&
            path != "memory.backend" -> text("memory.backend") != "mnemopi"
        path == "retry.usageReservePct" || path == "retry.usageReservePolicy" ||
            path.startsWith("retry.usageAwareFallback.") -> !flag("retry.usageAwareFallback")
        path.startsWith("plan.") && path != "plan.enabled" -> !flag("plan.enabled")
        path.startsWith("providers.autoThinking") -> text("defaultThinkingLevel") != "auto"
        path == "providers.unexpectedStopModel" ->
            text("features.unexpectedStopDetection") != "smart"
        else -> false
    }
}

private fun CatalogSetting.matches(query: String): Boolean =
    label.contains(query, ignoreCase = true) ||
        path.contains(query, ignoreCase = true) ||
        description.contains(query, ignoreCase = true) ||
        group.contains(query, ignoreCase = true)

private fun orderedGroups(tab: OmpTab?, settings: List<CatalogSetting>): List<String> {
    val groups = settings.map { it.group }.distinct()
    val ungrouped = groups.filter { it.isBlank() }
    val known = tab?.groups.orEmpty().filter { it in groups }
    val extra = groups.filter { it.isNotBlank() && it !in known }.sorted()
    return ungrouped + known + extra
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun AgentSettingsSheet(
    approvalMode: String,
    serviceConnected: Boolean,
    diagnosticsProvider: () -> Map<String, String>,
    onSelectApprovalMode: (String) -> Unit,
    onRestartAgent: () -> Unit,
    onDismiss: () -> Unit,
    fastModeEnabled: Boolean = false,
    autoRetryEnabled: Boolean = false,
    autoCompactionEnabled: Boolean = true,
    steeringMode: String = "one-at-a-time",
    followUpMode: String = "one-at-a-time",
    interruptMode: String = "wait",
    subagentSubscription: String = "progress",
    advisorConfigured: Boolean = false,
    advisorStatus: String? = null,
    onLoadAdvisorStatus: () -> Unit = {},
    onToggleFastMode: (Boolean) -> Unit = {},
    onToggleAutoRetry: (Boolean) -> Unit = {},
    onToggleAutoCompaction: () -> Unit = {},
    onSetSteeringMode: (String) -> Unit = {},
    onSetFollowUpMode: (String) -> Unit = {},
    onSetInterruptMode: (String) -> Unit = {},
    onSetSubagentSubscription: (String) -> Unit = {},
    themeMode: String = "system",
    onSelectThemeMode: (String) -> Unit = {},
    settingsCatalog: JsonElement? = null,
    settingsLoading: Boolean = false,
    settingsError: String? = null,
    onLoadSettings: () -> Unit = {},
    onSetSetting: (String, String) -> Unit = { _, _ -> },
    blobGcResult: JsonElement? = null,
    blobGcLoading: Boolean = false,
    onRunBlobGc: (Boolean) -> Unit = {},
    initialTab: String? = null,
    initialInspectorSection: InspectorSection? = null,
    inspector: InspectorSnapshot = InspectorSnapshot(),
    inspectorLoading: Boolean = false,
    inspectorError: String? = null,
    mcpBusyServers: Set<String> = emptySet(),
    mcpErrors: Map<String, String> = emptyMap(),
    onRefreshInspector: () -> Unit = {},
    onMcpLogin: (String) -> Unit = {},
    onMcpLogout: (String) -> Unit = {},
) {
    var refreshTick by remember { mutableIntStateOf(0) }
    var selectedTab by remember(initialTab) {
        val index = initialTab?.let { id -> SHEET_TABS.indexOfFirst { it.id == id } } ?: -1
        mutableIntStateOf(index.coerceAtLeast(0))
    }
    var inspectorSectionName by remember(initialInspectorSection) {
        mutableStateOf((initialInspectorSection ?: InspectorSection.MCP).name)
    }
    val inspectorSection = InspectorSection.values()
        .firstOrNull { it.name == inspectorSectionName } ?: InspectorSection.MCP
    var query by rememberSaveable { mutableStateOf("") }
    var editing by remember { mutableStateOf<CatalogSetting?>(null) }
    var details by remember { mutableStateOf<CatalogSetting?>(null) }
    val diagnostics = remember(approvalMode, serviceConnected, refreshTick) {
        diagnosticsProvider()
    }
    val settings = remember(settingsCatalog) { parseCatalogSettings(settingsCatalog) }
    val resolvedByPath = remember(settings) { settings.associate { it.path to it.resolved() } }

    LaunchedEffect(selectedTab) {
        if (SHEET_TABS.getOrNull(selectedTab)?.id == "inspector") {
            onRefreshInspector()
        }
    }

    val sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true)
    // ModalBottomSheet caps its surface at 640 dp and centers it, so this is
    // full width on compact and width-capped on medium/expanded.
    ModalBottomSheet(
        onDismissRequest = onDismiss,
        sheetState = sheetState,
        sheetMaxWidth = BottomSheetDefaults.SheetMaxWidth,
    ) {
        Column(modifier = Modifier.fillMaxSize()) {
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .padding(
                        horizontal = AragentSpacingTokens.lg,
                        vertical = AragentSpacingTokens.sm,
                    ),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.SpaceBetween,
            ) {
                Row(
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(AragentSpacingTokens.sm),
                ) {
                    Icon(
                        imageVector = AragentIcons.Outlined.Security,
                        contentDescription = null,
                        tint = MaterialTheme.colorScheme.primary,
                    )
                    Text(
                        text = stringResource(R.string.settings_title),
                        style = MaterialTheme.typography.titleMedium,
                    )
                }
                Row(verticalAlignment = Alignment.CenterVertically) {
                    if (settingsLoading) {
                        Text(
                            text = stringResource(R.string.settings_loading),
                            style = MaterialTheme.typography.labelSmall,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                        )
                    }
                    TextButton(onClick = onLoadSettings, enabled = !settingsLoading) {
                        Text(stringResource(R.string.settings_reload))
                    }
                    IconButton(onClick = { refreshTick++ }) {
                        Icon(
                            imageVector = Icons.Outlined.Refresh,
                            contentDescription = stringResource(R.string.settings_refresh_diagnostics),
                        )
                    }
                }
            }

            PrimaryScrollableTabRow(
                selectedTabIndex = selectedTab.coerceIn(0, SHEET_TABS.lastIndex),
                modifier = Modifier.fillMaxWidth(),
                edgePadding = AragentSpacingTokens.lg,
            ) {
                SHEET_TABS.forEachIndexed { index, tab ->
                    Tab(
                        selected = selectedTab == index,
                        onClick = { selectedTab = index },
                        text = { Text(tab.label, maxLines = 1) },
                        icon = {
                            Icon(
                                imageVector = tab.icon,
                                contentDescription = null,
                                modifier = Modifier.size(18.dp),
                            )
                        },
                    )
                }
            }

            OutlinedTextField(
                value = query,
                onValueChange = { query = it },
                modifier = Modifier
                    .fillMaxWidth()
                    .padding(
                        horizontal = AragentSpacingTokens.lg,
                        vertical = AragentSpacingTokens.sm,
                    ),
                singleLine = true,
                label = { Text(stringResource(R.string.settings_search_label)) },
                placeholder = { Text(stringResource(R.string.settings_search_hint)) },
                trailingIcon = {
                    if (query.isNotEmpty()) {
                        TextButton(onClick = { query = "" }) {
                            Text(stringResource(R.string.settings_clear))
                        }
                    }
                },
            )

            val currentTab = SHEET_TABS[selectedTab.coerceIn(0, SHEET_TABS.lastIndex)]
            val matches = remember(settings, query) {
                if (query.isBlank()) {
                    emptyList()
                } else {
                    settings.filter { setting ->
                        setting.path !in AGENT_OWNED_SCHEMA_PATHS &&
                            setting.matches(query.trim())
                    }
                }
            }
            val scoped = remember(settings, resolvedByPath, currentTab.id) {
                settings.filter { setting ->
                    setting.tab == currentTab.id &&
                        !setting.isUnsupported() &&
                        !setting.isDesktopOnly() &&
                        setting.path !in AGENT_OWNED_SCHEMA_PATHS &&
                        !setting.hiddenByCondition(resolvedByPath)
                }
            }

            val showsCatalog = query.isNotBlank() || currentTab.id !in NATIVE_SHEET_TABS
            // Any tab can fail to load the catalog, so the error and its retry stay
            // above the pane switch instead of living inside the catalog branch.
            settingsError?.let { message ->
                ErrorStateCard(
                    title = stringResource(R.string.settings_error_title),
                    message = message,
                    actionLabel = stringResource(R.string.settings_retry),
                    onAction = onLoadSettings,
                    modifier = Modifier.padding(
                        horizontal = AragentSpacingTokens.lg,
                        vertical = AragentSpacingTokens.sm,
                    ),
                )
            }
            when {
                showsCatalog -> Column(
                    modifier = Modifier
                        .weight(1f)
                        .fillMaxWidth(),
                ) {
                    when {
                        settingsCatalog == null && settingsLoading -> LoadingRow(
                            label = stringResource(R.string.settings_loading),
                            modifier = Modifier.weight(1f),
                        )

                        settingsCatalog == null -> ActionRow(
                            icon = Icons.Outlined.Refresh,
                            label = stringResource(R.string.settings_load),
                            onClick = onLoadSettings,
                        )

                        query.isNotBlank() -> SchemaSettingsList(
                            settings = matches,
                            showTabHeaders = true,
                            modifier = Modifier.weight(1f),
                            onEdit = { editing = it },
                            onDetails = { details = it },
                            onToggle = { setting, checked ->
                                onSetSetting(setting.path, checked.toString())
                            },
                        )

                        else -> {
                            val spec = OMP_TABS.first { it.id == currentTab.id }
                            SchemaSettingsList(
                                settings = scoped,
                                showTabHeaders = false,
                                tab = spec,
                                modifier = Modifier.weight(1f),
                                onEdit = { editing = it },
                                onDetails = { details = it },
                                onToggle = { setting, checked ->
                                    onSetSetting(setting.path, checked.toString())
                                },
                            )
                        }
                    }
                }

                currentTab.id == "agent" -> AgentControlsPane(
                    modifier = Modifier.weight(1f),
                    approvalMode = approvalMode,
                    serviceConnected = serviceConnected,
                    fastModeEnabled = fastModeEnabled,
                    autoRetryEnabled = autoRetryEnabled,
                    autoCompactionEnabled = autoCompactionEnabled,
                    steeringMode = steeringMode,
                    followUpMode = followUpMode,
                    interruptMode = interruptMode,
                    subagentSubscription = subagentSubscription,
                    advisorConfigured = advisorConfigured,
                    advisorStatus = advisorStatus,
                    themeMode = themeMode,
                    onSelectApprovalMode = onSelectApprovalMode,
                    onToggleFastMode = onToggleFastMode,
                    onToggleAutoRetry = onToggleAutoRetry,
                    onToggleAutoCompaction = onToggleAutoCompaction,
                    onSetSteeringMode = onSetSteeringMode,
                    onSetFollowUpMode = onSetFollowUpMode,
                    onSetInterruptMode = onSetInterruptMode,
                    onSetSubagentSubscription = onSetSubagentSubscription,
                    onLoadAdvisorStatus = onLoadAdvisorStatus,
                    onSelectThemeMode = onSelectThemeMode,
                )

                currentTab.id == "inspector" -> InspectorPane(
                    modifier = Modifier.weight(1f),
                    inspector = inspector,
                    loading = inspectorLoading,
                    error = inspectorError,
                    selectedSection = inspectorSection,
                    onSelectSection = { inspectorSectionName = it.name },
                    mcpBusyServers = mcpBusyServers,
                    mcpErrors = mcpErrors,
                    onRefresh = onRefreshInspector,
                    onMcpLogin = onMcpLogin,
                    onMcpLogout = onMcpLogout,
                )

                currentTab.id == "storage" -> StoragePane(
                    modifier = Modifier.weight(1f),
                    refreshTick = refreshTick,
                    blobGcResult = blobGcResult,
                    blobGcLoading = blobGcLoading,
                    onRunBlobGc = onRunBlobGc,
                )

                currentTab.id == "diagnostics" -> DiagnosticsPane(
                    modifier = Modifier.weight(1f),
                    diagnostics = diagnostics,
                    onRestartAgent = onRestartAgent,
                )

                else -> Unit
            }
        }
    }

    editing?.let { setting ->
        SettingEditDialog(
            setting = setting,
            onDismiss = { editing = null },
            onSave = { value ->
                onSetSetting(setting.path, value)
                editing = null
            },
        )
    }
    details?.let { setting ->
        SettingDetailsSheet(
            setting = setting,
            onDismiss = { details = null },
            onReset = {
                onSetSetting(setting.path, "null")
                details = null
            },
        )
    }
}

@Composable
private fun AgentControlsPane(
    modifier: Modifier,
    approvalMode: String,
    serviceConnected: Boolean,
    fastModeEnabled: Boolean,
    autoRetryEnabled: Boolean,
    autoCompactionEnabled: Boolean,
    steeringMode: String,
    followUpMode: String,
    interruptMode: String,
    subagentSubscription: String,
    advisorConfigured: Boolean,
    advisorStatus: String?,
    themeMode: String,
    onSelectApprovalMode: (String) -> Unit,
    onToggleFastMode: (Boolean) -> Unit,
    onToggleAutoRetry: (Boolean) -> Unit,
    onToggleAutoCompaction: () -> Unit,
    onSetSteeringMode: (String) -> Unit,
    onSetFollowUpMode: (String) -> Unit,
    onSetInterruptMode: (String) -> Unit,
    onSetSubagentSubscription: (String) -> Unit,
    onLoadAdvisorStatus: () -> Unit,
    onSelectThemeMode: (String) -> Unit,
) {
    Column(
        modifier = modifier
            .fillMaxSize()
            .verticalScroll(rememberScrollState())
            .padding(bottom = AragentSpacingTokens.xl),
        verticalArrangement = Arrangement.spacedBy(AragentSpacingTokens.xs),
    ) {
        SectionHeader(title = stringResource(R.string.section_approval))
        Text(
            text = stringResource(R.string.section_approval_hint),
            style = MaterialTheme.typography.bodySmall,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
            modifier = Modifier.padding(horizontal = AragentSpacingTokens.lg),
        )
        Column(
            modifier = Modifier.padding(horizontal = AragentSpacingTokens.lg),
            verticalArrangement = Arrangement.spacedBy(AragentSpacingTokens.xs),
        ) {
            APPROVAL_MODES.forEach { (mode, labelRes) ->
                FilterChip(
                    selected = approvalMode == mode,
                    onClick = { onSelectApprovalMode(mode) },
                    label = { Text(stringResource(labelRes)) },
                    modifier = Modifier.fillMaxWidth(),
                )
            }
        }

        SectionHeader(title = stringResource(R.string.section_execution))
        SettingsSwitchRow(
            title = stringResource(R.string.control_fast_mode),
            subtitle = stringResource(R.string.control_fast_mode_hint),
            checked = fastModeEnabled,
            enabled = serviceConnected,
            onCheckedChange = onToggleFastMode,
        )
        SettingsSwitchRow(
            title = stringResource(R.string.control_auto_retry),
            subtitle = stringResource(R.string.control_auto_retry_hint),
            checked = autoRetryEnabled,
            enabled = serviceConnected,
            onCheckedChange = onToggleAutoRetry,
        )
        SettingsSwitchRow(
            title = stringResource(R.string.control_auto_compaction),
            subtitle = stringResource(R.string.control_auto_compaction_hint),
            checked = autoCompactionEnabled,
            enabled = serviceConnected,
            onCheckedChange = { onToggleAutoCompaction() },
        )

        SectionHeader(title = stringResource(R.string.section_queue))
        QueueOptionRow(
            label = stringResource(R.string.queue_steering),
            options = listOf(
                "one-at-a-time" to stringResource(R.string.mode_one_at_a_time),
                "all" to stringResource(R.string.mode_all),
            ),
            selected = steeringMode,
            enabled = serviceConnected,
            onSelect = onSetSteeringMode,
        )
        QueueOptionRow(
            label = stringResource(R.string.queue_follow_up),
            options = listOf(
                "one-at-a-time" to stringResource(R.string.mode_one_at_a_time),
                "all" to stringResource(R.string.mode_all),
            ),
            selected = followUpMode,
            enabled = serviceConnected,
            onSelect = onSetFollowUpMode,
        )
        QueueOptionRow(
            label = stringResource(R.string.queue_interrupt),
            options = listOf(
                "wait" to stringResource(R.string.mode_wait),
                "immediate" to stringResource(R.string.mode_immediate),
            ),
            selected = interruptMode,
            enabled = serviceConnected,
            onSelect = onSetInterruptMode,
        )
        QueueOptionRow(
            label = stringResource(R.string.queue_subagent),
            options = listOf(
                "off" to stringResource(R.string.mode_off),
                "progress" to stringResource(R.string.mode_progress),
                "events" to stringResource(R.string.mode_events),
            ),
            selected = subagentSubscription,
            enabled = serviceConnected,
            onSelect = onSetSubagentSubscription,
        )

        SectionHeader(
            title = stringResource(R.string.section_advisor),
            actions = {
                IconButton(onClick = onLoadAdvisorStatus) {
                    Icon(
                        imageVector = Icons.Outlined.Refresh,
                        contentDescription = stringResource(R.string.advisor_refresh),
                    )
                }
            },
        )
        Text(
            text = when {
                !advisorConfigured -> stringResource(R.string.advisor_not_configured)
                !advisorStatus.isNullOrBlank() -> advisorStatus
                else -> stringResource(R.string.advisor_configured)
            },
            style = MaterialTheme.typography.bodySmall,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
            modifier = Modifier.padding(horizontal = AragentSpacingTokens.lg),
        )

        SectionHeader(title = stringResource(R.string.section_appearance))
        QueueOptionRow(
            label = stringResource(R.string.control_theme),
            options = listOf(
                "system" to stringResource(R.string.theme_system),
                "dark" to stringResource(R.string.theme_dark),
                "light" to stringResource(R.string.theme_light),
                "dynamic" to stringResource(R.string.theme_dynamic),
            ),
            selected = themeMode,
            enabled = true,
            onSelect = onSelectThemeMode,
        )
    }
}

@Composable
private fun StoragePane(
    modifier: Modifier,
    refreshTick: Int,
    blobGcResult: JsonElement?,
    blobGcLoading: Boolean,
    onRunBlobGc: (Boolean) -> Unit,
) {
    val context = LocalContext.current
    val legacyStorageGranted = remember(refreshTick) {
        Build.VERSION.SDK_INT <= 32 &&
            ContextCompat.checkSelfPermission(
                context,
                Manifest.permission.WRITE_EXTERNAL_STORAGE,
            ) == PackageManager.PERMISSION_GRANTED
    }
    val allFilesGranted = remember(refreshTick) {
        Build.VERSION.SDK_INT < Build.VERSION_CODES.R || Environment.isExternalStorageManager()
    }
    Column(
        modifier = modifier
            .fillMaxSize()
            .verticalScroll(rememberScrollState())
            .padding(bottom = AragentSpacingTokens.xl),
        verticalArrangement = Arrangement.spacedBy(AragentSpacingTokens.xs),
    ) {
        SectionHeader(title = stringResource(R.string.storage_section))
        ScrollableChipRow {
            if (Build.VERSION.SDK_INT <= 32) {
                SettingsPill(
                    label = stringResource(
                        if (legacyStorageGranted) R.string.storage_granted else R.string.storage_denied,
                    ),
                    tone = if (legacyStorageGranted) StatusTone.Success else StatusTone.Warning,
                )
            } else {
                SettingsPill(
                    label = stringResource(R.string.storage_scoped),
                    tone = StatusTone.Neutral,
                )
            }
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
                SettingsPill(
                    label = stringResource(
                        if (allFilesGranted) R.string.storage_all_files_on else R.string.storage_all_files_off,
                    ),
                    tone = if (allFilesGranted) StatusTone.Success else StatusTone.Neutral,
                )
            }
        }
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R && !allFilesGranted) {
            ActionRow(
                icon = AragentIcons.Outlined.FolderOpen,
                label = stringResource(R.string.storage_grant_all_files),
                onClick = {
                    val intent = Intent(
                        Settings.ACTION_MANAGE_APP_ALL_FILES_ACCESS_PERMISSION,
                        Uri.parse("package:${context.packageName}"),
                    )
                    runCatching { context.startActivity(intent) }
                },
            )
        }
        Text(
            text = stringResource(R.string.storage_oauth_note),
            style = MaterialTheme.typography.bodySmall,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
            modifier = Modifier.padding(horizontal = AragentSpacingTokens.lg),
        )

        SectionHeader(title = stringResource(R.string.storage_gc_section))
        Text(
            text = stringResource(R.string.storage_gc_hint),
            style = MaterialTheme.typography.bodySmall,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
            modifier = Modifier.padding(horizontal = AragentSpacingTokens.lg),
        )
        Row(
            modifier = Modifier.padding(horizontal = AragentSpacingTokens.lg),
            horizontalArrangement = Arrangement.spacedBy(AragentSpacingTokens.sm),
        ) {
            TextButton(
                onClick = { onRunBlobGc(false) },
                enabled = !blobGcLoading,
            ) {
                Text(
                    stringResource(
                        if (blobGcLoading) R.string.storage_gc_scanning else R.string.storage_gc_dry_run,
                    ),
                )
            }
            TextButton(
                onClick = { onRunBlobGc(true) },
                enabled = !blobGcLoading,
            ) { Text(stringResource(R.string.storage_gc_apply)) }
        }
        (blobGcResult as? JsonObject)?.let { result ->
            val fields = listOf(
                "referenced" to R.string.blob_gc_referenced,
                "candidates" to R.string.blob_gc_candidates,
                "wouldDelete" to R.string.blob_gc_would_delete,
                "deleted" to R.string.blob_gc_deleted,
                "bytes" to R.string.blob_gc_bytes,
            )
            Column(
                modifier = Modifier.padding(horizontal = AragentSpacingTokens.lg),
                verticalArrangement = Arrangement.spacedBy(AragentSpacingTokens.xxs),
            ) {
                fields.forEach { (key, labelRes) ->
                    val value = result.jsonLong(key) ?: return@forEach
                    Text(
                        text = "${stringResource(labelRes)}: $value",
                        style = MaterialTheme.typography.bodySmall,
                    )
                }
                (result["errors"] as? JsonArray)?.takeIf { it.isNotEmpty() }?.let { errors ->
                    Text(
                        text = stringResource(R.string.blob_gc_errors, errors.size),
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.error,
                    )
                }
            }
        }
    }
}

@Composable
private fun DiagnosticsPane(
    modifier: Modifier,
    diagnostics: Map<String, String>,
    onRestartAgent: () -> Unit,
) {
    var showLogs by rememberSaveable { mutableStateOf(false) }
    Column(modifier = modifier.fillMaxSize()) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .padding(horizontal = AragentSpacingTokens.lg),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(AragentSpacingTokens.sm),
        ) {
            FilterChip(
                selected = !showLogs,
                onClick = { showLogs = false },
                label = { Text(stringResource(R.string.diagnostics_runtime)) },
            )
            FilterChip(
                selected = showLogs,
                onClick = { showLogs = true },
                label = { Text(stringResource(R.string.diagnostics_logs)) },
            )
        }
        if (showLogs) {
            LogsViewerPane(modifier = Modifier.weight(1f))
        } else {
            RuntimeEnvironmentPane(
                modifier = Modifier.weight(1f),
                diagnostics = diagnostics,
                onRestartAgent = onRestartAgent,
            )
        }
    }
}

@Composable
private fun RuntimeEnvironmentPane(
    modifier: Modifier,
    diagnostics: Map<String, String>,
    onRestartAgent: () -> Unit,
) {
    @Suppress("DEPRECATION")
    val clipboard = LocalClipboardManager.current
    val diagnosticsText = remember(diagnostics) {
        diagnostics.entries.joinToString("\n") { "${it.key}=${it.value}" }
    }
    Column(
        modifier = modifier
            .fillMaxSize()
            .verticalScroll(rememberScrollState())
            .padding(bottom = AragentSpacingTokens.xl),
        verticalArrangement = Arrangement.spacedBy(AragentSpacingTokens.xs),
    ) {
        SectionHeader(
            title = stringResource(R.string.runtime_section),
            actions = {
                IconButton(onClick = { clipboard.setText(AnnotatedString(diagnosticsText)) }) {
                    Icon(
                        imageVector = AragentIcons.Outlined.ContentCopy,
                        contentDescription = stringResource(R.string.runtime_copy),
                    )
                }
            },
        )
        OutlinedButton(
            onClick = onRestartAgent,
            modifier = Modifier.padding(horizontal = AragentSpacingTokens.lg),
        ) { Text(stringResource(R.string.runtime_restart)) }

        Surface(
            color = MaterialTheme.colorScheme.surfaceContainerLow,
            shape = MaterialTheme.shapes.medium,
            modifier = Modifier
                .fillMaxWidth()
                .padding(horizontal = AragentSpacingTokens.lg),
        ) {
            Column(
                modifier = Modifier.padding(AragentSpacingTokens.md),
                verticalArrangement = Arrangement.spacedBy(AragentSpacingTokens.sm),
            ) {
                diagnostics.forEach { (key, value) ->
                    Column(verticalArrangement = Arrangement.spacedBy(AragentSpacingTokens.xxs)) {
                        Text(
                            text = key,
                            style = MaterialTheme.typography.labelSmall,
                            color = MaterialTheme.colorScheme.primary,
                        )
                        Text(
                            text = value,
                            style = AragentMono.body,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                        )
                    }
                }
            }
        }
    }
}

/** Source chips: Agent covers the native agent + its runtime, Router covers the :router process and Go router. */
private enum class LogSourceFilter(val labelRes: Int, val sources: Set<LogSource>) {
    ALL(R.string.logs_filter_all, emptySet()),
    APP(R.string.logs_filter_app, setOf(LogSource.APP)),
    AGENT(R.string.logs_filter_agent, setOf(LogSource.AGENT, LogSource.NATIVE)),
    ROUTER(R.string.logs_filter_router, setOf(LogSource.ROUTER, LogSource.ROUTER_SERVICE)),
}

private enum class LogLevelFilter(val labelRes: Int, val levels: Set<LogLevel>) {
    ALL(R.string.logs_level_all, emptySet()),
    WARN_PLUS(R.string.logs_level_warn_plus, setOf(LogLevel.WARN, LogLevel.ERROR)),
    ERROR(R.string.logs_level_error, setOf(LogLevel.ERROR)),
}

@Composable
private fun LogsViewerPane(modifier: Modifier) {
    val context = LocalContext.current
    @Suppress("DEPRECATION")
    val clipboard = LocalClipboardManager.current
    val scope = rememberCoroutineScope()
    val filesDir = remember(context) { context.applicationContext.filesDir }
    val repository = remember(filesDir) { LogSnapshotRepository(filesDir) }
    val shareChooserTitle = stringResource(R.string.logs_share_chooser)

    var sourceFilter by rememberSaveable { mutableStateOf(LogSourceFilter.ALL) }
    var levelFilter by rememberSaveable { mutableStateOf(LogLevelFilter.ALL) }
    var search by rememberSaveable { mutableStateOf("") }
    var entries by remember { mutableStateOf<List<LogEntry>>(emptyList()) }
    var refreshTick by remember { mutableIntStateOf(0) }
    var confirmClear by remember { mutableStateOf(false) }
    val filter = remember(sourceFilter, levelFilter) {
        LogFilter(
            sources = sourceFilter.sources,
            levels = levelFilter.levels,
            limit = 500,
        )
    }
    // Search only filters the loaded page, so typing never re-reads files.
    val visibleEntries = remember(entries, search) {
        if (search.isBlank()) {
            entries
        } else {
            entries.filter { it.line.contains(search, ignoreCase = true) }
        }
    }

    // Expansion is hoisted here (not per-row remember) and keyed by
    // source+timestamp+line hash, so a tapped row stays open across the
    // 3s re-poll even as new lines shift its index. Identical lines share
    // one expansion key and expand together.
    var expandedKeys by remember { mutableStateOf<Set<String>>(emptySet()) }

    // LazyColumn item keys: the stable expansion key plus an occurrence
    // counter so duplicate identical lines still get unique item keys.
    val entryKeys = remember(visibleEntries) {
        val seen = HashMap<String, Int>()
        visibleEntries.map { entry ->
            val base = "${entry.source.name}:${entry.timestamp.orEmpty()}:${entry.line.hashCode()}"
            val occurrence = seen.getOrPut(base) { 0 }
            seen[base] = occurrence + 1
            base to "$base#$occurrence"
        }
    }


    // Poll while the viewer is composed so appended lines show up without
    // leaving the sheet; Refresh restarts the effect immediately.
    LaunchedEffect(filter, refreshTick) {
        while (true) {
            entries = withContext(Dispatchers.IO) { repository.recent(filter) }
            delay(3_000)
        }
    }

    // Joining up to 500 lines must not run on every recomposition.
    val exportText = remember(visibleEntries) {
        visibleEntries.joinToString("\n") { "${it.source.label}: ${it.line}" }
    }

    Column(modifier = modifier.fillMaxSize()) {
        SectionHeader(
            title = stringResource(R.string.logs_title, visibleEntries.size),
            actions = {
                val hasEntries = visibleEntries.isNotEmpty()
                IconButton(onClick = { refreshTick++ }) {
                    Icon(
                        imageVector = Icons.Outlined.Refresh,
                        contentDescription = stringResource(R.string.logs_refresh),
                    )
                }
                IconButton(
                    onClick = { clipboard.setText(AnnotatedString(exportText)) },
                    enabled = hasEntries,
                ) {
                    Icon(
                        imageVector = AragentIcons.Outlined.ContentCopy,
                        contentDescription = stringResource(R.string.logs_copy),
                    )
                }
                IconButton(
                    onClick = { shareText(context, exportText, shareChooserTitle) },
                    enabled = hasEntries,
                ) {
                    Icon(
                        imageVector = Icons.Outlined.Share,
                        contentDescription = stringResource(R.string.logs_share),
                    )
                }
                IconButton(onClick = { confirmClear = true }) {
                    Icon(
                        imageVector = Icons.Outlined.Delete,
                        contentDescription = stringResource(R.string.logs_clear),
                    )
                }
            },
        )

        ScrollableChipRow(modifier = Modifier.padding(vertical = AragentSpacingTokens.xxs)) {
            LogSourceFilter.entries.forEach { option ->
                FilterChip(
                    selected = sourceFilter == option,
                    onClick = { sourceFilter = option },
                    label = { Text(stringResource(option.labelRes)) },
                )
            }
        }
        ScrollableChipRow(modifier = Modifier.padding(vertical = AragentSpacingTokens.xxs)) {
            LogLevelFilter.entries.forEach { option ->
                FilterChip(
                    selected = levelFilter == option,
                    onClick = { levelFilter = option },
                    label = { Text(stringResource(option.labelRes)) },
                )
            }
        }

        OutlinedTextField(
            value = search,
            onValueChange = { search = it },
            modifier = Modifier
                .fillMaxWidth()
                .padding(
                    horizontal = AragentSpacingTokens.lg,
                    vertical = AragentSpacingTokens.sm,
                ),
            singleLine = true,
            label = { Text(stringResource(R.string.logs_search)) },
            leadingIcon = { Icon(Icons.Outlined.Search, contentDescription = null) },
        )

        LazyColumn(
            modifier = Modifier
                .weight(1f)
                .fillMaxWidth(),
            contentPadding = PaddingValues(
                horizontal = AragentSpacingTokens.lg,
                vertical = AragentSpacingTokens.sm,
            ),
            verticalArrangement = Arrangement.spacedBy(AragentSpacingTokens.xxs),
        ) {
            if (visibleEntries.isEmpty()) {
                item(key = "logs-empty", contentType = "empty") {
                    Text(
                        text = stringResource(R.string.logs_empty),
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                }
            }
            itemsIndexed(
                items = visibleEntries,
                key = { index, _ -> entryKeys[index].second },
                contentType = { _, entry -> "line:${entry.level?.name ?: "none"}" },
            ) { index, entry ->
                val expansionKey = entryKeys[index].first
                val expanded = expansionKey in expandedKeys
                SelectionContainer {
                    Text(
                        text = "${entry.source.label}: ${entry.line}",
                        style = AragentMono.body,
                        color = logLineColor(entry.level),
                        maxLines = if (expanded) Int.MAX_VALUE else 2,
                        overflow = TextOverflow.Ellipsis,
                        modifier = Modifier.clickable {
                            expandedKeys = if (expanded) expandedKeys - expansionKey else expandedKeys + expansionKey
                        },
                    )
                }
            }
        }
    }

    if (confirmClear) {
        AlertDialog(
            onDismissRequest = { confirmClear = false },
            title = { Text(stringResource(R.string.logs_clear_title)) },
            text = { Text(stringResource(R.string.logs_clear_body)) },
            confirmButton = {
                TextButton(
                    onClick = {
                        confirmClear = false
                        entries = emptyList()
                        scope.launch {
                            withContext(Dispatchers.IO) { repository.clear() }
                            refreshTick++
                        }
                    },
                ) { Text(stringResource(R.string.logs_clear_confirm)) }
            },
            dismissButton = {
                TextButton(onClick = { confirmClear = false }) {
                    Text(stringResource(R.string.settings_clear))
                }
            },
        )
    }
}

@Composable
private fun logLineColor(level: LogLevel?) = when (level) {
    LogLevel.ERROR -> MaterialTheme.colorScheme.error
    LogLevel.WARN -> LocalStatusColors.current.warning
    LogLevel.INFO -> MaterialTheme.colorScheme.onSurface
    LogLevel.DEBUG, null -> MaterialTheme.colorScheme.onSurfaceVariant
}

private fun shareText(context: Context, text: String, chooserTitle: String) {
    if (text.isBlank()) return
    val intent = Intent(Intent.ACTION_SEND).apply {
        type = "text/plain"
        putExtra(Intent.EXTRA_TEXT, text)
    }
    runCatching { context.startActivity(Intent.createChooser(intent, chooserTitle)) }
}

private val InspectorSection.labelRes: Int
    get() = when (this) {
        InspectorSection.MCP -> R.string.inspector_section_mcp
        InspectorSection.SKILLS -> R.string.inspector_section_skills
        InspectorSection.CONTEXT -> R.string.inspector_section_context
        InspectorSection.MEMORY -> R.string.inspector_section_memory
    }

@Composable
private fun InspectorPane(
    modifier: Modifier,
    inspector: InspectorSnapshot,
    loading: Boolean,
    error: String?,
    selectedSection: InspectorSection,
    onSelectSection: (InspectorSection) -> Unit,
    mcpBusyServers: Set<String>,
    mcpErrors: Map<String, String>,
    onRefresh: () -> Unit,
    onMcpLogin: (String) -> Unit,
    onMcpLogout: (String) -> Unit,
) {
    Column(modifier = modifier.fillMaxSize()) {
        SectionHeader(
            title = stringResource(R.string.inspector_title),
            subtitle = pluralStringResource(
                R.plurals.inspector_summary,
                inspector.totalCount,
                inspector.totalCount,
                stringResource(selectedSection.labelRes),
            ),
            actions = {
                IconButton(onClick = onRefresh, enabled = !loading) {
                    Icon(
                        imageVector = Icons.Outlined.Refresh,
                        contentDescription = stringResource(R.string.inspector_refresh),
                    )
                }
            },
        )
        ScrollableChipRow {
            InspectorSection.values().forEach { section ->
                FilterChip(
                    selected = section == selectedSection,
                    onClick = { onSelectSection(section) },
                    label = {
                        Text(
                            text = "${stringResource(section.labelRes)} ${inspector.count(section)}",
                            maxLines = 1,
                        )
                    },
                )
            }
        }
        when {
            error != null -> Column(
                modifier = Modifier
                    .weight(1f)
                    .fillMaxWidth()
                    .padding(AragentSpacingTokens.lg),
            ) {
                ErrorStateCard(
                    title = stringResource(R.string.inspector_error_title),
                    message = error,
                    actionLabel = stringResource(R.string.settings_retry),
                    onAction = onRefresh,
                )
            }

            loading && inspector.totalCount == 0 -> LoadingRow(
                label = stringResource(R.string.inspector_loading),
                modifier = Modifier.weight(1f),
            )

            else -> LazyColumn(
                modifier = Modifier
                    .fillMaxWidth()
                    .weight(1f),
                contentPadding = PaddingValues(
                    horizontal = AragentSpacingTokens.lg,
                    vertical = AragentSpacingTokens.sm,
                ),
                verticalArrangement = Arrangement.spacedBy(AragentSpacingTokens.sm),
            ) {
                when (selectedSection) {
                    InspectorSection.MCP -> if (inspector.mcpServers.isEmpty()) {
                        item(key = "mcp-empty", contentType = "empty") {
                            InspectorEmpty(stringResource(R.string.inspector_empty_mcp))
                        }
                    } else {
                        items(inspector.mcpServers, key = { "mcp:${it.name}" }) { server ->
                            McpServerCard(
                                server = server,
                                busy = server.name in mcpBusyServers,
                                error = mcpErrors[server.name],
                                onLogin = { onMcpLogin(server.name) },
                                onLogout = { onMcpLogout(server.name) },
                            )
                        }
                    }

                    InspectorSection.SKILLS -> if (inspector.skills.isEmpty()) {
                        item(key = "skills-empty", contentType = "empty") {
                            InspectorEmpty(stringResource(R.string.inspector_empty_skills))
                        }
                    } else {
                        items(inspector.skills, key = { "skill:${it.name}" }) { skill ->
                            InspectorSkillCard(skill)
                        }
                    }

                    InspectorSection.CONTEXT -> if (inspector.contextFiles.isEmpty()) {
                        item(key = "ctx-empty", contentType = "empty") {
                            InspectorEmpty(stringResource(R.string.inspector_empty_context))
                        }
                    } else {
                        items(inspector.contextFiles, key = { "ctx:${it.path}" }) { file ->
                            InspectorContextFileCard(file)
                        }
                    }

                    InspectorSection.MEMORY -> if (inspector.memoryEntries.isEmpty()) {
                        item(key = "mem-empty", contentType = "empty") {
                            InspectorEmpty(stringResource(R.string.inspector_empty_memory))
                        }
                    } else {
                        items(
                            inspector.memoryEntries,
                            key = { "mem:${it.id.ifBlank { it.text }}" },
                        ) { entry ->
                            InspectorMemoryCard(entry)
                        }
                    }
                }
            }
        }
    }
}

@Composable
private fun InspectorEmpty(text: String) {
    Text(
        text = text,
        style = MaterialTheme.typography.bodySmall,
        color = MaterialTheme.colorScheme.onSurfaceVariant,
        modifier = Modifier.padding(vertical = AragentSpacingTokens.md),
    )
}

@Composable
private fun McpServerCard(
    server: InspectorMcpServer,
    busy: Boolean,
    error: String?,
    onLogin: () -> Unit,
    onLogout: () -> Unit,
) {
    Surface(
        color = MaterialTheme.colorScheme.surfaceContainerLow,
        shape = MaterialTheme.shapes.medium,
        modifier = Modifier.fillMaxWidth(),
    ) {
        Column(
            modifier = Modifier.padding(AragentSpacingTokens.md),
            verticalArrangement = Arrangement.spacedBy(AragentSpacingTokens.xs),
        ) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(AragentSpacingTokens.sm),
            ) {
                Text(
                    text = server.name,
                    style = MaterialTheme.typography.labelLarge,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.weight(1f),
                )
                if (server.oauth) {
                    SettingsPill(
                        label = stringResource(R.string.inspector_oauth),
                        tone = StatusTone.Neutral,
                    )
                }
                SettingsPill(
                    label = stringResource(
                        if (server.authenticated) {
                            R.string.inspector_authenticated
                        } else {
                            R.string.inspector_auth_required
                        },
                    ),
                    tone = if (server.authenticated) StatusTone.Success else StatusTone.Warning,
                )
            }
            val detail = listOfNotNull(
                server.status.ifBlank { stringResource(R.string.inspector_unknown) },
                server.transport,
                server.url,
            ).joinToString(" · ")
            Text(
                text = detail,
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                maxLines = 2,
                overflow = TextOverflow.Ellipsis,
            )
            if (server.toolCount > 0) {
                Text(
                    text = pluralStringResource(
                        R.plurals.inspector_tools,
                        server.toolCount,
                        server.toolCount,
                    ),
                    style = MaterialTheme.typography.labelSmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }
            error?.let { message ->
                Text(
                    text = message,
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.error,
                )
            }
            Row(
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(AragentSpacingTokens.sm),
            ) {
                if (busy) {
                    CircularProgressIndicator(
                        modifier = Modifier.size(14.dp),
                        strokeWidth = 2.dp,
                    )
                    Text(
                        text = stringResource(R.string.inspector_working),
                        style = MaterialTheme.typography.labelSmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                }
                TextButton(onClick = onLogin, enabled = !busy) {
                    Text(stringResource(R.string.inspector_login))
                }
                TextButton(
                    onClick = onLogout,
                    enabled = !busy && server.authenticated,
                ) { Text(stringResource(R.string.inspector_logout)) }
            }
        }
    }
}

@Composable
private fun InspectorSkillCard(skill: InspectorSkill) {
    Surface(
        color = MaterialTheme.colorScheme.surfaceContainerLow,
        shape = MaterialTheme.shapes.medium,
        modifier = Modifier.fillMaxWidth(),
    ) {
        Column(
            modifier = Modifier.padding(AragentSpacingTokens.md),
            verticalArrangement = Arrangement.spacedBy(AragentSpacingTokens.xs),
        ) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(AragentSpacingTokens.sm),
            ) {
                Text(
                    text = skill.name,
                    style = MaterialTheme.typography.labelLarge,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.weight(1f),
                )
                SettingsPill(
                    label = stringResource(
                        if (skill.enabled) R.string.inspector_enabled else R.string.inspector_disabled,
                    ),
                    tone = if (skill.enabled) StatusTone.Success else StatusTone.Neutral,
                )
            }
            if (skill.description.isNotBlank()) {
                Text(
                    text = skill.description,
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    maxLines = 3,
                    overflow = TextOverflow.Ellipsis,
                )
            }
            skill.source?.takeIf { it.isNotBlank() }?.let { source ->
                Text(
                    text = source,
                    style = AragentMono.label,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
            }
        }
    }
}

@Composable
private fun InspectorContextFileCard(file: InspectorContextFile) {
    Surface(
        color = MaterialTheme.colorScheme.surfaceContainerLow,
        shape = MaterialTheme.shapes.medium,
        modifier = Modifier.fillMaxWidth(),
    ) {
        Column(
            modifier = Modifier.padding(AragentSpacingTokens.md),
            verticalArrangement = Arrangement.spacedBy(AragentSpacingTokens.xs),
        ) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(AragentSpacingTokens.sm),
            ) {
                Text(
                    text = file.path,
                    style = AragentMono.body,
                    maxLines = 2,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.weight(1f),
                )
                SettingsPill(
                    label = stringResource(
                        if (file.exists) R.string.inspector_present else R.string.inspector_missing,
                    ),
                    tone = if (file.exists) StatusTone.Success else StatusTone.Warning,
                )
            }
            Text(
                text = listOfNotNull(
                    pluralStringResource(R.plurals.inspector_tokens, file.tokens.toInt(), file.tokens),
                    file.kind,
                ).joinToString(" · "),
                style = MaterialTheme.typography.labelSmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
        }
    }
}

@Composable
private fun InspectorMemoryCard(entry: InspectorMemoryEntry) {
    Surface(
        color = MaterialTheme.colorScheme.surfaceContainerLow,
        shape = MaterialTheme.shapes.medium,
        modifier = Modifier.fillMaxWidth(),
    ) {
        Column(
            modifier = Modifier.padding(AragentSpacingTokens.md),
            verticalArrangement = Arrangement.spacedBy(AragentSpacingTokens.xs),
        ) {
            Text(
                text = entry.text.ifBlank { entry.id },
                style = MaterialTheme.typography.bodySmall,
            )
            Text(
                text = listOfNotNull(
                    entry.scope,
                    formatInspectorTimestamp(entry.createdAt),
                ).joinToString(" · "),
                style = MaterialTheme.typography.labelSmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
        }
    }
}

private fun formatInspectorTimestamp(value: Long?): String? {
    if (value == null || value <= 0L) return null
    val millis = if (value < 1_000_000_000_000L) value * 1_000L else value
    return runCatching {
        SimpleDateFormat("yyyy-MM-dd HH:mm", Locale.getDefault()).format(Date(millis))
    }.getOrNull()
}

/**
 * Schema-driven list: compact rows with key/contentType, grouped per
 * `TAB_GROUPS`. Hidden/desktop-only entries surface only while searching.
 */
@Composable
private fun SchemaSettingsList(
    settings: List<CatalogSetting>,
    showTabHeaders: Boolean,
    modifier: Modifier = Modifier,
    tab: OmpTab? = null,
    onEdit: (CatalogSetting) -> Unit,
    onDetails: (CatalogSetting) -> Unit,
    onToggle: (CatalogSetting, Boolean) -> Unit,
) {
    if (settings.isEmpty()) {
        Text(
            text = stringResource(R.string.settings_empty),
            style = MaterialTheme.typography.bodySmall,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
            modifier = modifier.padding(AragentSpacingTokens.lg),
        )
        return
    }
    LazyColumn(
        modifier = modifier.fillMaxSize(),
        contentPadding = PaddingValues(vertical = AragentSpacingTokens.sm),
        verticalArrangement = Arrangement.spacedBy(AragentSpacingTokens.xxs),
    ) {
        if (showTabHeaders) {
            OMP_TABS.forEach { spec ->
                val forTab = settings.filter { it.tab == spec.id }
                if (forTab.isNotEmpty()) {
                    item(key = "search-tab-${spec.id}", contentType = "tab") {
                        SectionHeader(title = spec.label)
                    }
                    settingsGroups(
                        tab = spec,
                        settings = forTab,
                        keyPrefix = "search-${spec.id}",
                        onEdit = onEdit,
                        onDetails = onDetails,
                        onToggle = onToggle,
                    )
                }
            }
        } else {
            settingsGroups(
                tab = tab,
                settings = settings,
                keyPrefix = tab?.id ?: "settings",
                onEdit = onEdit,
                onDetails = onDetails,
                onToggle = onToggle,
            )
        }
        item(key = "settings-bottom-spacer", contentType = "spacer") {
            Spacer(Modifier.height(AragentSpacingTokens.xl))
        }
    }
}

private fun androidx.compose.foundation.lazy.LazyListScope.settingsGroups(
    tab: OmpTab?,
    settings: List<CatalogSetting>,
    keyPrefix: String,
    onEdit: (CatalogSetting) -> Unit,
    onDetails: (CatalogSetting) -> Unit,
    onToggle: (CatalogSetting, Boolean) -> Unit,
) {
    val byGroup = settings.groupBy { it.group }
    orderedGroups(tab, settings).forEach { group ->
        if (group.isNotBlank()) {
            item(key = "$keyPrefix-group-$group", contentType = "group") {
                SectionHeader(title = group)
            }
        }
        items(
            items = byGroup[group].orEmpty(),
            key = { it.path },
            contentType = { it.type },
        ) { setting ->
            CompactSettingRow(
                setting = setting,
                resolved = setting.resolved(),
                onEdit = { onEdit(setting) },
                onDetails = { onDetails(setting) },
                onToggle = { checked -> onToggle(setting, checked) },
            )
        }
    }
}

@Composable
private fun CompactSettingRow(
    setting: CatalogSetting,
    resolved: JsonElement?,
    onEdit: () -> Unit,
    onDetails: () -> Unit,
    onToggle: (Boolean) -> Unit,
) {
    val unsupported = setting.isUnsupported()
    val desktopOnly = setting.isDesktopOnly()
    val editable = !unsupported && !desktopOnly
    val badge = when {
        unsupported -> stringResource(R.string.settings_unsupported)
        desktopOnly -> stringResource(R.string.settings_desktop_only)
        else -> null
    }
    val checked = (resolved as? JsonPrimitive)?.booleanOrNull == true
    val meta = listOfNotNull(
        if (setting.modified) stringResource(R.string.settings_modified) else null,
        badge,
    ).joinToString(" · ").ifBlank { null }
    ListRowItem(
        title = setting.label,
        subtitle = setting.description.replace('\n', ' ').trim().ifBlank { setting.path },
        meta = meta,
        onClick = {
            if (editable) {
                if (setting.type == "boolean") onToggle(!checked) else onEdit()
            }
        },
        onLongClick = onDetails,
        trailing = {
            if (setting.type == "boolean") {
                Switch(
                    checked = checked,
                    enabled = editable,
                    onCheckedChange = onToggle,
                )
            } else {
                SettingValuePill(label = valueLabel(setting, resolved))
            }
        },
    )
}

@Composable
private fun SettingValuePill(label: String) {
    AragentPill(
        text = label,
        modifier = Modifier.widthIn(max = 150.dp),
        container = MaterialTheme.colorScheme.surfaceContainerHigh,
        contentColor = MaterialTheme.colorScheme.onSurfaceVariant,
    )
}

/** Status pill built from the frozen [AragentPill], toned by semantic status roles. */
@Composable
private fun SettingsPill(
    label: String,
    tone: StatusTone = StatusTone.Neutral,
    modifier: Modifier = Modifier,
) {
    val status = LocalStatusColors.current
    val container = when (tone) {
        StatusTone.Success -> status.successContainer
        StatusTone.Warning -> status.warningContainer
        StatusTone.Error -> MaterialTheme.colorScheme.errorContainer
        StatusTone.Info -> status.infoContainer
        StatusTone.Neutral -> MaterialTheme.colorScheme.surfaceContainerHighest
    }
    val content = when (tone) {
        StatusTone.Success -> status.onSuccessContainer
        StatusTone.Warning -> status.onWarningContainer
        StatusTone.Error -> MaterialTheme.colorScheme.onErrorContainer
        StatusTone.Info -> status.onInfoContainer
        StatusTone.Neutral -> MaterialTheme.colorScheme.onSurfaceVariant
    }
    AragentPill(
        text = label,
        modifier = modifier,
        container = container,
        contentColor = content,
    )
}

@Composable
private fun valueLabel(setting: CatalogSetting, resolved: JsonElement?): String {
    if (setting.credential && setting.redacted) return stringResource(R.string.value_redacted)
    if (resolved == null || resolved is JsonNull) return stringResource(R.string.value_default)
    if (setting.type == "array") {
        val count = (resolved as? JsonArray)?.size ?: 0
        return pluralStringResource(R.plurals.value_items, count, count)
    }
    if (setting.type == "record") {
        val count = (resolved as? JsonObject)?.size ?: 0
        return pluralStringResource(R.plurals.value_keys, count, count)
    }
    val text = when (resolved) {
        is JsonPrimitive -> resolved.contentOrNull ?: resolved.toString()
        else -> resolved.toString()
    }
    return text.ifBlank { stringResource(R.string.value_empty) }
}

@Composable
private fun SettingEditDialog(
    setting: CatalogSetting,
    onDismiss: () -> Unit,
    onSave: (String) -> Unit,
) {
    when (setting.type) {
        "enum" -> if (setting.values.isNotEmpty()) {
            EnumSettingDialog(setting, onDismiss, onSave)
        } else {
            TextSettingDialog(setting, onDismiss, onSave)
        }
        "number" -> NumberSettingDialog(setting, onDismiss, onSave)
        "array" -> ArraySettingDialog(setting, onDismiss, onSave)
        "record" -> RecordSettingDialog(setting, onDismiss, onSave)
        else -> TextSettingDialog(setting, onDismiss, onSave)
    }
}

@Composable
private fun EnumSettingDialog(
    setting: CatalogSetting,
    onDismiss: () -> Unit,
    onSave: (String) -> Unit,
) {
    val current = (setting.resolved() as? JsonPrimitive)?.contentOrNull
    AlertDialog(
        onDismissRequest = onDismiss,
        title = { Text(setting.label) },
        text = {
            Column(
                modifier = Modifier
                    .heightIn(max = 340.dp)
                    .verticalScroll(rememberScrollState()),
            ) {
                setting.values.forEach { value ->
                    Row(
                        modifier = Modifier
                            .fillMaxWidth()
                            .clickable { onSave(JsonPrimitive(value).toString()) }
                            .padding(vertical = AragentSpacingTokens.md, horizontal = AragentSpacingTokens.xs),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(AragentSpacingTokens.sm),
                    ) {
                        SettingsPill(
                            label = stringResource(
                                if (value == current) R.string.pill_current else R.string.pill_choose,
                            ),
                            tone = if (value == current) StatusTone.Info else StatusTone.Neutral,
                        )
                        Text(value, style = MaterialTheme.typography.bodyMedium)
                    }
                }
            }
        },
        confirmButton = {},
        dismissButton = {
            TextButton(onClick = onDismiss) { Text("Cancel") }
        },
    )
}

@Composable
private fun NumberSettingDialog(
    setting: CatalogSetting,
    onDismiss: () -> Unit,
    onSave: (String) -> Unit,
) {
    val initial = (setting.resolved() as? JsonPrimitive)?.contentOrNull.orEmpty()
    var text by remember(setting.path) { mutableStateOf(initial) }
    val number = text.trim().toDoubleOrNull()
    AlertDialog(
        onDismissRequest = onDismiss,
        title = { Text(setting.label) },
        text = {
            Column(verticalArrangement = Arrangement.spacedBy(AragentSpacingTokens.sm)) {
                Text(
                    text = setting.description,
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
                OutlinedTextField(
                    value = text,
                    onValueChange = { text = it },
                    singleLine = true,
                    label = { Text("Value") },
                    keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Number),
                )
                Row(horizontalArrangement = Arrangement.spacedBy(AragentSpacingTokens.sm)) {
                    TextButton(
                        onClick = {
                            text = formatNumber((text.trim().toDoubleOrNull() ?: 0.0) - 1.0)
                        },
                    ) { Text("−1") }
                    TextButton(
                        onClick = {
                            text = formatNumber((text.trim().toDoubleOrNull() ?: 0.0) + 1.0)
                        },
                    ) { Text("+1") }
                }
            }
        },
        confirmButton = {
            TextButton(
                onClick = { number?.let { onSave(formatNumber(it)) } },
                enabled = number != null,
            ) { Text("Save") }
        },
        dismissButton = { TextButton(onClick = onDismiss) { Text("Cancel") } },
    )
}

private fun formatNumber(value: Double): String =
    if (abs(value % 1.0) < 0.000_000_1) value.toLong().toString() else value.toString()

@Composable
private fun TextSettingDialog(
    setting: CatalogSetting,
    onDismiss: () -> Unit,
    onSave: (String) -> Unit,
) {
    val initial = if (setting.credential) "" else {
        (setting.resolved() as? JsonPrimitive)?.contentOrNull.orEmpty()
    }
    var text by remember(setting.path) { mutableStateOf(initial) }
    val sendable = text.isNotEmpty() || !setting.credential
    AlertDialog(
        onDismissRequest = onDismiss,
        title = { Text(setting.label) },
        text = {
            Column(verticalArrangement = Arrangement.spacedBy(AragentSpacingTokens.sm)) {
                Text(
                    text = setting.description,
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
                OutlinedTextField(
                    value = text,
                    onValueChange = { text = it },
                    singleLine = true,
                    label = { Text(if (setting.credential) "New secret" else "Value") },
                    placeholder = {
                        if (setting.credential && setting.redacted) {
                            Text("Stored secret is never shown")
                        }
                    },
                    visualTransformation = if (setting.credential) {
                        PasswordVisualTransformation()
                    } else {
                        androidx.compose.ui.text.input.VisualTransformation.None
                    },
                )
            }
        },
        confirmButton = {
            TextButton(
                onClick = { onSave(JsonPrimitive(text).toString()) },
                enabled = sendable,
            ) { Text("Save") }
        },
        dismissButton = { TextButton(onClick = onDismiss) { Text("Cancel") } },
    )
}

@Composable
private fun ArraySettingDialog(
    setting: CatalogSetting,
    onDismiss: () -> Unit,
    onSave: (String) -> Unit,
) {
    val initial = ((setting.resolved() as? JsonArray) ?: JsonArray(emptyList()))
        .mapNotNull { (it as? JsonPrimitive)?.contentOrNull }
    val items = remember(setting.path, setting.effective) { initial.toMutableStateList() }
    var entry by remember(setting.path) { mutableStateOf("") }
    AlertDialog(
        onDismissRequest = onDismiss,
        title = { Text(setting.label) },
        text = {
            Column(verticalArrangement = Arrangement.spacedBy(AragentSpacingTokens.sm)) {
                Text(
                    text = setting.description,
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
                Column(verticalArrangement = Arrangement.spacedBy(AragentSpacingTokens.xs)) {
                    items.forEach { item ->
                        Row(
                            modifier = Modifier.fillMaxWidth(),
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.SpaceBetween,
                        ) {
                            Text(
                                text = item,
                                style = AragentMono.body,
                                maxLines = 1,
                                overflow = TextOverflow.Ellipsis,
                                modifier = Modifier.weight(1f),
                            )
                            TextButton(
                                onClick = { items.removeAll { it == item } },
                                contentPadding = PaddingValues(horizontal = AragentSpacingTokens.sm),
                            ) { Text("Remove") }
                        }
                    }
                    if (items.isEmpty()) {
                        Text(
                            text = "No entries",
                            style = MaterialTheme.typography.bodySmall,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                        )
                    }
                }
                Row(horizontalArrangement = Arrangement.spacedBy(AragentSpacingTokens.sm)) {
                    OutlinedTextField(
                        value = entry,
                        onValueChange = { entry = it },
                        modifier = Modifier.weight(1f),
                        singleLine = true,
                        label = { Text("Add entry") },
                    )
                    TextButton(
                        onClick = {
                            val trimmed = entry.trim()
                            if (trimmed.isNotEmpty()) {
                                items.add(trimmed)
                                entry = ""
                            }
                        },
                        enabled = entry.trim().isNotEmpty(),
                    ) { Text("Add") }
                }
            }
        },
        confirmButton = {
            TextButton(
                onClick = {
                    onSave(JsonArray(items.map { JsonPrimitive(it) }).toString())
                },
            ) { Text("Save") }
        },
        dismissButton = { TextButton(onClick = onDismiss) { Text("Cancel") } },
    )
}

@Composable
private fun RecordSettingDialog(
    setting: CatalogSetting,
    onDismiss: () -> Unit,
    onSave: (String) -> Unit,
) {
    val pretty = remember { Json { prettyPrint = true } }
    val initial = setting.resolved()?.let { element ->
        runCatching { pretty.encodeToString(JsonElement.serializer(), element) }.getOrNull()
    }.orEmpty()
    var text by remember(setting.path) { mutableStateOf(initial) }
    val parsed = runCatching { Json.parseToJsonElement(text.trim()) }.getOrNull()
    val valid = parsed is JsonObject
    AlertDialog(
        onDismissRequest = onDismiss,
        title = { Text(setting.label) },
        text = {
            Column(verticalArrangement = Arrangement.spacedBy(AragentSpacingTokens.sm)) {
                Text(
                    text = setting.description,
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
                OutlinedTextField(
                    value = text,
                    onValueChange = { text = it },
                    modifier = Modifier.heightIn(min = 140.dp),
                    textStyle = AragentMono.body,
                    label = { Text("JSON object") },
                    isError = !valid && text.isNotBlank(),
                )
            }
        },
        confirmButton = {
            TextButton(
                onClick = { if (parsed != null) onSave(parsed.toString()) },
                enabled = valid,
            ) { Text("Save") }
        },
        dismissButton = { TextButton(onClick = onDismiss) { Text("Cancel") } },
    )
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun SettingDetailsSheet(
    setting: CatalogSetting,
    onDismiss: () -> Unit,
    onReset: () -> Unit,
) {
    @Suppress("DEPRECATION")
    val clipboard = LocalClipboardManager.current
    val defaultLabel = setting.defaultElement?.toString() ?: "unset"
    val currentLabel = setting.effective?.toString() ?: "default"
    ModalBottomSheet(onDismissRequest = onDismiss) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .padding(horizontal = AragentSpacingTokens.lg)
                .padding(bottom = AragentSpacingTokens.xl),
            verticalArrangement = Arrangement.spacedBy(AragentSpacingTokens.md),
        ) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.SpaceBetween,
            ) {
                Text(setting.label, style = MaterialTheme.typography.titleMedium, modifier = Modifier.weight(1f))
                TextButton(onClick = onDismiss) { Text("Close") }
            }
            Text(
                text = setting.path,
                style = AragentMono.body,
                color = MaterialTheme.colorScheme.primary,
            )
            Text(
                text = setting.description.ifBlank { "No description." },
                style = MaterialTheme.typography.bodySmall,
            )
            Text("Type: ${setting.type}", style = MaterialTheme.typography.bodySmall)
            Text("Default: $defaultLabel", style = MaterialTheme.typography.bodySmall)
            Text("Current: $currentLabel", style = MaterialTheme.typography.bodySmall)
            if (setting.isUnsupported()) {
                Text(
                    text = "This runtime ignores this setting.",
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.error,
                )
            }
            if (setting.isDesktopOnly()) {
                Text(
                    text = "Desktop terminal only; not available on Android.",
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.error,
                )
            }
            Row(horizontalArrangement = Arrangement.spacedBy(AragentSpacingTokens.sm)) {
                FilledTonalButton(onClick = onReset) { Text("Reset to default") }
                OutlinedButton(
                    onClick = { clipboard.setText(AnnotatedString(setting.path)) },
                ) { Text("Copy setting path") }
            }
        }
    }
}

@Composable
private fun SettingsSwitchRow(
    title: String,
    subtitle: String,
    checked: Boolean,
    enabled: Boolean,
    onCheckedChange: (Boolean) -> Unit,
) {
    ListRowItem(
        title = title,
        subtitle = subtitle,
        enabled = enabled,
        onClick = { onCheckedChange(!checked) },
        trailing = {
            Switch(
                checked = checked,
                onCheckedChange = onCheckedChange,
                enabled = enabled,
            )
        },
    )
}

@Composable
private fun QueueOptionRow(
    label: String,
    options: List<Pair<String, String>>,
    selected: String,
    enabled: Boolean,
    onSelect: (String) -> Unit,
) {
    Column(verticalArrangement = Arrangement.spacedBy(AragentSpacingTokens.xs)) {
        Text(
            text = label,
            style = MaterialTheme.typography.bodyMedium,
            modifier = Modifier.padding(horizontal = AragentSpacingTokens.lg),
        )
        ScrollableChipRow {
            options.forEach { (value, optionLabel) ->
                FilterChip(
                    selected = selected == value,
                    onClick = { onSelect(value) },
                    enabled = enabled,
                    label = { Text(optionLabel, maxLines = 1) },
                )
            }
        }
    }
}

private fun JsonObject.jsonString(key: String): String? =
    (this[key] as? JsonPrimitive)?.contentOrNull

private fun JsonObject.jsonBool(key: String): Boolean? =
    (this[key] as? JsonPrimitive)?.booleanOrNull

private fun JsonObject.jsonLong(key: String): Long? =
    (this[key] as? JsonPrimitive)?.contentOrNull?.toLongOrNull()
