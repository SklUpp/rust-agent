package dev.aragent.app

import android.Manifest
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.net.Uri
import android.os.Build
import android.os.Environment
import android.provider.Settings
import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.clickable
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.Delete
import androidx.compose.material.icons.outlined.Refresh
import androidx.compose.material.icons.outlined.Search
import androidx.compose.material.icons.outlined.Share
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.FilledTonalButton
import androidx.compose.material3.FilterChip
import androidx.compose.material3.HorizontalDivider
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
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontFamily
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
import dev.aragent.core.ui.AragentIcons
import dev.aragent.core.ui.StatusPill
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
import java.io.File
import java.text.SimpleDateFormat
import java.util.Date
import java.util.Locale
import kotlin.math.abs

private val APPROVAL_MODES = listOf(
    "yolo" to "Yolo (auto-approve)",
    "write" to "Write (auto read/write, ask shell)",
    "ask" to "Ask (confirm every action)",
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
    onLoadSettings: () -> Unit = {},
    onSetSetting: (String, String) -> Unit = { _, _ -> },
    blobGcResult: JsonElement? = null,
    blobGcLoading: Boolean = false,
    onRunBlobGc: (Boolean) -> Unit = {},
    initialTab: String? = null,
    initialInspectorSection: InspectorSection? = null,
    inspector: InspectorSnapshot = InspectorSnapshot(),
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
    ModalBottomSheet(onDismissRequest = onDismiss, sheetState = sheetState) {
        Column(modifier = Modifier.fillMaxWidth().fillMaxHeight(0.92f)) {
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .padding(horizontal = 16.dp, vertical = 8.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.SpaceBetween,
            ) {
                Row(
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    Icon(
                        imageVector = AragentIcons.Outlined.Security,
                        contentDescription = null,
                        tint = MaterialTheme.colorScheme.primary,
                    )
                    Text("Agent settings", style = MaterialTheme.typography.titleMedium)
                }
                Row(verticalAlignment = Alignment.CenterVertically) {
                    if (settingsLoading) {
                        Text(
                            text = "Loading…",
                            style = MaterialTheme.typography.labelSmall,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                        )
                    }
                    TextButton(onClick = onLoadSettings, enabled = !settingsLoading) {
                        Text("Reload")
                    }
                    IconButton(onClick = { refreshTick++ }) {
                        Icon(Icons.Outlined.Refresh, contentDescription = "Refresh diagnostics")
                    }
                }
            }

            PrimaryScrollableTabRow(
                selectedTabIndex = selectedTab.coerceIn(0, SHEET_TABS.lastIndex),
                modifier = Modifier.fillMaxWidth(),
                edgePadding = 0.dp,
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
                    .padding(horizontal = 16.dp, vertical = 6.dp),
                singleLine = true,
                label = { Text("Search settings") },
                placeholder = { Text("All omp tabs, including unsupported/desktop-only keys") },
                trailingIcon = {
                    if (query.isNotEmpty()) {
                        TextButton(onClick = { query = "" }) { Text("Clear") }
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

            when {
                query.isNotBlank() -> SchemaSettingsList(
                    settings = matches,
                    showTabHeaders = true,
                    modifier = Modifier.weight(1f),
                    onEdit = { editing = it },
                    onDetails = { details = it },
                    onToggle = { setting, checked -> onSetSetting(setting.path, checked.toString()) },
                )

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

                else -> {
                    val spec = OMP_TABS.first { it.id == currentTab.id }
                    SchemaSettingsList(
                        settings = scoped,
                        showTabHeaders = false,
                        tab = spec,
                        modifier = Modifier.weight(1f),
                        onEdit = { editing = it },
                        onDetails = { details = it },
                        onToggle = { setting, checked -> onSetSetting(setting.path, checked.toString()) },
                    )
                }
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
            .padding(horizontal = 16.dp)
            .padding(bottom = 24.dp),
        verticalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        Text("Approval mode", style = MaterialTheme.typography.titleSmall)
        Text(
            text = "Switching approval mode restarts the runtime on the active workspace. Backgrounded prompts still fail closed.",
            style = MaterialTheme.typography.bodySmall,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
        )
        Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
            APPROVAL_MODES.forEach { (mode, label) ->
                FilterChip(
                    selected = approvalMode == mode,
                    onClick = { onSelectApprovalMode(mode) },
                    label = { Text(label) },
                    modifier = Modifier.fillMaxWidth(),
                )
            }
        }

        HorizontalDivider()
        Text("Execution", style = MaterialTheme.typography.titleSmall)
        SettingsSwitchRow(
            title = "Fast mode",
            subtitle = "Prefer low-latency fast decoding when supported",
            checked = fastModeEnabled,
            enabled = serviceConnected,
            onCheckedChange = onToggleFastMode,
        )
        SettingsSwitchRow(
            title = "Auto-retry",
            subtitle = "Retry transient provider rate-limit or network failures",
            checked = autoRetryEnabled,
            enabled = serviceConnected,
            onCheckedChange = onToggleAutoRetry,
        )
        SettingsSwitchRow(
            title = "Auto-compaction",
            subtitle = "Compact history automatically near context limit",
            checked = autoCompactionEnabled,
            enabled = serviceConnected,
            onCheckedChange = { onToggleAutoCompaction() },
        )

        HorizontalDivider()
        Text("Queue & interrupt", style = MaterialTheme.typography.titleSmall)
        QueueOptionRow(
            label = "Steering",
            options = listOf("one-at-a-time", "all"),
            selected = steeringMode,
            enabled = serviceConnected,
            onSelect = onSetSteeringMode,
        )
        QueueOptionRow(
            label = "Follow-up",
            options = listOf("one-at-a-time", "all"),
            selected = followUpMode,
            enabled = serviceConnected,
            onSelect = onSetFollowUpMode,
        )
        QueueOptionRow(
            label = "Interrupt",
            options = listOf("wait", "immediate"),
            selected = interruptMode,
            enabled = serviceConnected,
            onSelect = onSetInterruptMode,
        )
        QueueOptionRow(
            label = "Subagent updates",
            options = listOf("off", "progress", "events"),
            selected = subagentSubscription,
            enabled = serviceConnected,
            onSelect = onSetSubagentSubscription,
        )

        HorizontalDivider()
        Row(
            modifier = Modifier.fillMaxWidth(),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.SpaceBetween,
        ) {
            Text("Advisor", style = MaterialTheme.typography.titleSmall)
            IconButton(onClick = onLoadAdvisorStatus) {
                Icon(Icons.Outlined.Refresh, contentDescription = "Refresh advisor status")
            }
        }
        Text(
            text = when {
                !advisorConfigured -> "Advisor is not configured for this session."
                !advisorStatus.isNullOrBlank() -> advisorStatus
                else -> "Advisor is configured."
            },
            style = MaterialTheme.typography.bodySmall,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
        )

        HorizontalDivider()
        Text("Appearance", style = MaterialTheme.typography.titleSmall)
        QueueOptionRow(
            label = "Theme",
            options = listOf("system", "dark", "light"),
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
            .padding(horizontal = 16.dp)
            .padding(bottom = 24.dp),
        verticalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        Text("Storage & targetSdk 28", style = MaterialTheme.typography.titleSmall)
        Row(
            modifier = Modifier.fillMaxWidth(),
            horizontalArrangement = Arrangement.spacedBy(8.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            if (Build.VERSION.SDK_INT <= 32) {
                StatusPill(
                    label = if (legacyStorageGranted) "Storage granted" else "Storage denied",
                    tone = if (legacyStorageGranted) StatusTone.Success else StatusTone.Warning,
                )
            } else {
                StatusPill(label = "Scoped (API 33+)", tone = StatusTone.Neutral)
            }
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
                StatusPill(
                    label = if (allFilesGranted) "All files: ON" else "All files: OFF",
                    tone = if (allFilesGranted) StatusTone.Success else StatusTone.Neutral,
                )
            }
        }
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R && !allFilesGranted) {
            TextButton(
                onClick = {
                    val intent = Intent(
                        Settings.ACTION_MANAGE_APP_ALL_FILES_ACCESS_PERMISSION,
                        Uri.parse("package:${context.packageName}"),
                    )
                    runCatching { context.startActivity(intent) }
                },
            ) {
                Icon(AragentIcons.Outlined.FolderOpen, contentDescription = null, modifier = Modifier.size(16.dp))
                Spacer(Modifier.width(6.dp))
                Text("Grant All Files Access in Settings")
            }
        }
        Text(
            text = "OAuth provider accounts stay managed via the Router tab.",
            style = MaterialTheme.typography.bodySmall,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
        )

        HorizontalDivider()
        Text("Session blob GC", style = MaterialTheme.typography.titleSmall)
        Text(
            text = "Find unreferenced session blobs before deleting anything.",
            style = MaterialTheme.typography.bodySmall,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
        )
        Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            TextButton(
                onClick = { onRunBlobGc(false) },
                enabled = !blobGcLoading,
            ) { Text(if (blobGcLoading) "Scanning…" else "Dry run") }
            TextButton(
                onClick = { onRunBlobGc(true) },
                enabled = !blobGcLoading,
            ) { Text("Apply") }
        }
        (blobGcResult as? JsonObject)?.let { result ->
            val fields = listOf(
                "referenced" to "Referenced",
                "candidates" to "Candidates",
                "wouldDelete" to "Would delete",
                "deleted" to "Deleted",
                "bytes" to "Bytes",
            )
            Column(verticalArrangement = Arrangement.spacedBy(2.dp)) {
                fields.forEach { (key, label) ->
                    val value = result.jsonLong(key) ?: return@forEach
                    Text(
                        text = "$label: $value",
                        style = MaterialTheme.typography.bodySmall,
                    )
                }
                (result["errors"] as? JsonArray)?.takeIf { it.isNotEmpty() }?.let { errors ->
                    Text(
                        text = "Errors: ${errors.size}",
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
                .padding(horizontal = 16.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            FilterChip(
                selected = !showLogs,
                onClick = { showLogs = false },
                label = { Text("Runtime") },
            )
            FilterChip(
                selected = showLogs,
                onClick = { showLogs = true },
                label = { Text("Logs") },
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
    Column(
        modifier = modifier
            .fillMaxSize()
            .verticalScroll(rememberScrollState())
            .padding(horizontal = 16.dp)
            .padding(bottom = 24.dp),
        verticalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        Row(
            modifier = Modifier.fillMaxWidth(),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.SpaceBetween,
        ) {
            Text("Runtime environment", style = MaterialTheme.typography.titleSmall)
            TextButton(
                onClick = {
                    val text = diagnostics.entries.joinToString("\n") { "${it.key}=${it.value}" }
                    clipboard.setText(AnnotatedString(text))
                },
            ) {
                Icon(AragentIcons.Outlined.ContentCopy, contentDescription = null, modifier = Modifier.size(16.dp))
                Spacer(Modifier.width(4.dp))
                Text("Copy")
            }
        }
        OutlinedButton(onClick = onRestartAgent) { Text("Restart agent") }

        Surface(
            color = MaterialTheme.colorScheme.surfaceContainerLow,
            shape = MaterialTheme.shapes.medium,
            modifier = Modifier.fillMaxWidth(),
        ) {
            Column(
                modifier = Modifier.padding(12.dp),
                verticalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                diagnostics.forEach { (key, value) ->
                    Column(verticalArrangement = Arrangement.spacedBy(2.dp)) {
                        Text(
                            text = key,
                            style = MaterialTheme.typography.labelSmall,
                            color = MaterialTheme.colorScheme.primary,
                        )
                        Text(
                            text = value,
                            style = MaterialTheme.typography.bodySmall,
                            fontFamily = FontFamily.Monospace,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                        )
                    }
                }
            }
        }
    }
}

/** Source chips: Agent covers the native agent + its runtime, Router covers the :router process and Go router. */
private enum class LogSourceFilter(val label: String, val sources: Set<LogSource>) {
    ALL("All", emptySet()),
    APP("App", setOf(LogSource.APP)),
    AGENT("Agent", setOf(LogSource.AGENT, LogSource.NATIVE)),
    ROUTER("Router", setOf(LogSource.ROUTER, LogSource.ROUTER_SERVICE)),
}

private enum class LogLevelFilter(val label: String, val levels: Set<LogLevel>) {
    ALL("ALL", emptySet()),
    WARN_PLUS("WARN+", setOf(LogLevel.WARN, LogLevel.ERROR)),
    ERROR("ERROR", setOf(LogLevel.ERROR)),
}

@Composable
private fun LogsViewerPane(modifier: Modifier) {
    val context = LocalContext.current
    @Suppress("DEPRECATION")
    val clipboard = LocalClipboardManager.current
    val scope = rememberCoroutineScope()
    val filesDir = remember(context) { context.applicationContext.filesDir }
    val repository = remember(filesDir) { LogSnapshotRepository(filesDir) }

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

    // Poll while the viewer is composed so appended lines show up without
    // leaving the sheet; Refresh restarts the effect immediately.
    LaunchedEffect(filter, refreshTick) {
        while (true) {
            entries = withContext(Dispatchers.IO) { repository.recent(filter) }
            delay(3_000)
        }
    }

    val exportText = visibleEntries.joinToString("\n") { "${it.source.label}: ${it.line}" }

    Column(modifier = modifier.fillMaxSize()) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .padding(horizontal = 16.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.SpaceBetween,
        ) {
            Text("Logs (${visibleEntries.size})", style = MaterialTheme.typography.titleSmall)
            Row(verticalAlignment = Alignment.CenterVertically) {
                IconButton(onClick = { refreshTick++ }) {
                    Icon(Icons.Outlined.Refresh, contentDescription = "Refresh logs")
                }
                IconButton(
                    onClick = { clipboard.setText(AnnotatedString(exportText)) },
                    enabled = visibleEntries.isNotEmpty(),
                ) {
                    Icon(AragentIcons.Outlined.ContentCopy, contentDescription = "Copy logs")
                }
                IconButton(
                    onClick = { shareText(context, exportText) },
                    enabled = visibleEntries.isNotEmpty(),
                ) {
                    Icon(Icons.Outlined.Share, contentDescription = "Share logs")
                }
                IconButton(onClick = { confirmClear = true }) {
                    Icon(Icons.Outlined.Delete, contentDescription = "Clear logs")
                }
            }
        }

        Row(
            modifier = Modifier
                .fillMaxWidth()
                .horizontalScroll(rememberScrollState())
                .padding(horizontal = 16.dp),
            horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            LogSourceFilter.entries.forEach { option ->
                FilterChip(
                    selected = sourceFilter == option,
                    onClick = { sourceFilter = option },
                    label = { Text(option.label) },
                )
            }
        }
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .horizontalScroll(rememberScrollState())
                .padding(horizontal = 16.dp),
            horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            LogLevelFilter.entries.forEach { option ->
                FilterChip(
                    selected = levelFilter == option,
                    onClick = { levelFilter = option },
                    label = { Text(option.label) },
                )
            }
        }

        OutlinedTextField(
            value = search,
            onValueChange = { search = it },
            modifier = Modifier
                .fillMaxWidth()
                .padding(horizontal = 16.dp),
            singleLine = true,
            label = { Text("Search logs") },
            leadingIcon = { Icon(Icons.Outlined.Search, contentDescription = null) },
        )

        LazyColumn(
            modifier = Modifier
                .weight(1f)
                .fillMaxWidth(),
            contentPadding = PaddingValues(horizontal = 16.dp, vertical = 8.dp),
            verticalArrangement = Arrangement.spacedBy(2.dp),
        ) {
            if (visibleEntries.isEmpty()) {
                item {
                    Text(
                        text = "No log lines for this filter yet.",
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                }
            }
            items(visibleEntries) { entry ->
                Text(
                    text = "${entry.source.label}: ${entry.line}",
                    style = MaterialTheme.typography.bodySmall,
                    fontFamily = FontFamily.Monospace,
                    color = logLineColor(entry.level),
                )
            }
        }
    }

    if (confirmClear) {
        AlertDialog(
            onDismissRequest = { confirmClear = false },
            title = { Text("Clear logs?") },
            text = { Text("Deletes the app, agent, and router log files.") },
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
                ) { Text("Clear") }
            },
            dismissButton = {
                TextButton(onClick = { confirmClear = false }) { Text("Cancel") }
            },
        )
    }
}

@Composable
private fun logLineColor(level: LogLevel?) = when (level) {
    LogLevel.ERROR -> MaterialTheme.colorScheme.error
    LogLevel.WARN -> MaterialTheme.colorScheme.tertiary
    LogLevel.INFO -> MaterialTheme.colorScheme.onSurface
    LogLevel.DEBUG, null -> MaterialTheme.colorScheme.onSurfaceVariant
}

private fun shareText(context: Context, text: String) {
    if (text.isBlank()) return
    val intent = Intent(Intent.ACTION_SEND).apply {
        type = "text/plain"
        putExtra(Intent.EXTRA_TEXT, text)
    }
    runCatching { context.startActivity(Intent.createChooser(intent, "Share logs")) }
}

private val InspectorSection.label: String
    get() = when (this) {
        InspectorSection.MCP -> "MCP & OAuth"
        InspectorSection.SKILLS -> "Skills"
        InspectorSection.CONTEXT -> "Context files"
        InspectorSection.MEMORY -> "Memory"
    }

@Composable
private fun InspectorPane(
    modifier: Modifier,
    inspector: InspectorSnapshot,
    selectedSection: InspectorSection,
    onSelectSection: (InspectorSection) -> Unit,
    mcpBusyServers: Set<String>,
    mcpErrors: Map<String, String>,
    onRefresh: () -> Unit,
    onMcpLogin: (String) -> Unit,
    onMcpLogout: (String) -> Unit,
) {
    Column(modifier = modifier.fillMaxSize()) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .padding(horizontal = 16.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.SpaceBetween,
        ) {
            Column(verticalArrangement = Arrangement.spacedBy(2.dp)) {
                Text("Runtime inspector", style = MaterialTheme.typography.titleSmall)
                Text(
                    text = "${inspector.totalCount} entries · ${selectedSection.label}",
                    style = MaterialTheme.typography.labelSmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }
            IconButton(onClick = onRefresh) {
                Icon(Icons.Outlined.Refresh, contentDescription = "Refresh inspector")
            }
        }
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .horizontalScroll(rememberScrollState())
                .padding(horizontal = 16.dp, vertical = 4.dp),
            horizontalArrangement = Arrangement.spacedBy(6.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            InspectorSection.values().forEach { section ->
                FilterChip(
                    selected = section == selectedSection,
                    onClick = { onSelectSection(section) },
                    label = { Text("${section.label} ${inspector.count(section)}") },
                )
            }
        }
        LazyColumn(
            modifier = Modifier
                .fillMaxWidth()
                .weight(1f),
            contentPadding = PaddingValues(horizontal = 16.dp, vertical = 10.dp),
            verticalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            when (selectedSection) {
                InspectorSection.MCP -> if (inspector.mcpServers.isEmpty()) {
                    item { InspectorEmpty("No MCP servers configured.") }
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
                    item { InspectorEmpty("No skills discovered.") }
                } else {
                    items(inspector.skills, key = { "skill:${it.name}" }) { skill ->
                        InspectorSkillCard(skill)
                    }
                }

                InspectorSection.CONTEXT -> if (inspector.contextFiles.isEmpty()) {
                    item { InspectorEmpty("No context files attached.") }
                } else {
                    items(inspector.contextFiles, key = { "ctx:${it.path}" }) { file ->
                        InspectorContextFileCard(file)
                    }
                }

                InspectorSection.MEMORY -> if (inspector.memoryEntries.isEmpty()) {
                    item { InspectorEmpty("No memory entries stored.") }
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

@Composable
private fun InspectorEmpty(text: String) {
    Text(
        text = text,
        style = MaterialTheme.typography.bodySmall,
        color = MaterialTheme.colorScheme.onSurfaceVariant,
        modifier = Modifier.padding(vertical = 12.dp),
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
            modifier = Modifier.padding(12.dp),
            verticalArrangement = Arrangement.spacedBy(4.dp),
        ) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(6.dp),
            ) {
                Text(
                    text = server.name,
                    style = MaterialTheme.typography.labelLarge,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.weight(1f),
                )
                if (server.oauth) {
                    StatusPill(label = "OAuth", tone = StatusTone.Neutral)
                }
                StatusPill(
                    label = if (server.authenticated) "authenticated" else "auth required",
                    tone = if (server.authenticated) StatusTone.Success else StatusTone.Warning,
                )
            }
            val detail = listOfNotNull(
                server.status.ifBlank { "unknown" },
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
                    text = "${server.toolCount} tools",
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
                horizontalArrangement = Arrangement.spacedBy(6.dp),
            ) {
                if (busy) {
                    CircularProgressIndicator(
                        modifier = Modifier.size(14.dp),
                        strokeWidth = 2.dp,
                    )
                    Text(
                        text = "Working…",
                        style = MaterialTheme.typography.labelSmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                }
                TextButton(onClick = onLogin, enabled = !busy) { Text("Login") }
                TextButton(
                    onClick = onLogout,
                    enabled = !busy && server.authenticated,
                ) { Text("Logout") }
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
            modifier = Modifier.padding(12.dp),
            verticalArrangement = Arrangement.spacedBy(4.dp),
        ) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(6.dp),
            ) {
                Text(
                    text = skill.name,
                    style = MaterialTheme.typography.labelLarge,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.weight(1f),
                )
                StatusPill(
                    label = if (skill.enabled) "enabled" else "disabled",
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
                    style = MaterialTheme.typography.labelSmall,
                    fontFamily = FontFamily.Monospace,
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
            modifier = Modifier.padding(12.dp),
            verticalArrangement = Arrangement.spacedBy(4.dp),
        ) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(6.dp),
            ) {
                Text(
                    text = file.path,
                    style = MaterialTheme.typography.bodySmall,
                    fontFamily = FontFamily.Monospace,
                    maxLines = 2,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.weight(1f),
                )
                StatusPill(
                    label = if (file.exists) "present" else "missing",
                    tone = if (file.exists) StatusTone.Success else StatusTone.Warning,
                )
            }
            Text(
                text = listOfNotNull(
                    "${file.tokens} tokens",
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
            modifier = Modifier.padding(12.dp),
            verticalArrangement = Arrangement.spacedBy(4.dp),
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
            text = "No settings here.",
            style = MaterialTheme.typography.bodySmall,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
            modifier = modifier.padding(16.dp),
        )
        return
    }
    LazyColumn(
        modifier = modifier.fillMaxSize(),
        contentPadding = PaddingValues(horizontal = 16.dp, vertical = 8.dp),
        verticalArrangement = Arrangement.spacedBy(2.dp),
    ) {
        if (showTabHeaders) {
            OMP_TABS.forEach { spec ->
                val forTab = settings.filter { it.tab == spec.id }
                if (forTab.isNotEmpty()) {
                    item(key = "search-tab-${spec.id}", contentType = "tab") {
                        Text(
                            text = spec.label,
                            style = MaterialTheme.typography.titleSmall,
                            color = MaterialTheme.colorScheme.primary,
                            modifier = Modifier.padding(top = 10.dp, bottom = 2.dp),
                        )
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
            Spacer(Modifier.height(24.dp))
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
    orderedGroups(tab, settings).forEach { group ->
        if (group.isNotBlank()) {
            item(key = "$keyPrefix-group-$group", contentType = "group") {
                Text(
                    text = group,
                    style = MaterialTheme.typography.labelLarge,
                    color = MaterialTheme.colorScheme.primary,
                    modifier = Modifier.padding(top = 10.dp, bottom = 2.dp),
                )
            }
        }
        items(
            items = settings.filter { it.group == group },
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
            HorizontalDivider(color = MaterialTheme.colorScheme.outlineVariant)
        }
    }
}

@OptIn(ExperimentalFoundationApi::class)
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
        unsupported -> "Unsupported"
        desktopOnly -> "Desktop-only"
        else -> null
    }
    val checked = (resolved as? JsonPrimitive)?.booleanOrNull == true

    Row(
        modifier = Modifier
            .fillMaxWidth()
            .heightIn(min = 56.dp)
            .combinedClickable(
                onClick = {
                    if (editable) {
                        if (setting.type == "boolean") onToggle(!checked) else onEdit()
                    }
                },
                onLongClick = onDetails,
            )
            .padding(vertical = 6.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        Column(
            modifier = Modifier.weight(1f),
            verticalArrangement = Arrangement.spacedBy(2.dp),
        ) {
            Row(
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(6.dp),
            ) {
                Text(
                    text = setting.label,
                    style = MaterialTheme.typography.bodyMedium,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.weight(1f, fill = false),
                )
                if (setting.modified) {
                    Text(
                        text = "Modified",
                        style = MaterialTheme.typography.labelSmall,
                        color = MaterialTheme.colorScheme.primary,
                    )
                }
                badge?.let {
                    Text(
                        text = it,
                        style = MaterialTheme.typography.labelSmall,
                        color = MaterialTheme.colorScheme.error,
                    )
                }
            }
            Text(
                text = setting.description.replace('\n', ' ').trim().ifBlank { setting.path },
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
        }
        if (setting.type == "boolean") {
            Switch(
                checked = checked,
                enabled = editable,
                onCheckedChange = { onToggle(it) },
            )
        } else {
            SettingValuePill(label = valueLabel(setting, resolved))
        }
    }
}

@Composable
private fun SettingValuePill(label: String) {
    Surface(
        shape = MaterialTheme.shapes.small,
        color = MaterialTheme.colorScheme.surfaceContainerHigh,
    ) {
        Text(
            text = label,
            style = MaterialTheme.typography.labelMedium,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
            modifier = Modifier
                .widthIn(max = 150.dp)
                .padding(horizontal = 8.dp, vertical = 3.dp),
        )
    }
}

private fun valueLabel(setting: CatalogSetting, resolved: JsonElement?): String {
    if (setting.credential && setting.redacted) return "••••"
    if (resolved == null || resolved is JsonNull) return "Default"
    if (setting.type == "array") {
        return "${(resolved as? JsonArray)?.size ?: 0} items"
    }
    if (setting.type == "record") {
        return "${(resolved as? JsonObject)?.size ?: 0} keys"
    }
    val text = when (resolved) {
        is JsonPrimitive -> resolved.contentOrNull ?: resolved.toString()
        else -> resolved.toString()
    }
    return text.ifBlank { "Empty" }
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
                            .padding(vertical = 12.dp, horizontal = 4.dp),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                    ) {
                        StatusPill(
                            label = if (value == current) "Current" else "Choose",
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
            Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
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
                Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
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
            Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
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
            Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                Text(
                    text = setting.description,
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
                Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
                    items.forEach { item ->
                        Row(
                            modifier = Modifier.fillMaxWidth(),
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.SpaceBetween,
                        ) {
                            Text(
                                text = item,
                                style = MaterialTheme.typography.bodySmall,
                                fontFamily = FontFamily.Monospace,
                                maxLines = 1,
                                overflow = TextOverflow.Ellipsis,
                                modifier = Modifier.weight(1f),
                            )
                            TextButton(
                                onClick = { items.removeAll { it == item } },
                                contentPadding = PaddingValues(horizontal = 8.dp),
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
                Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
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
            Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                Text(
                    text = setting.description,
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
                OutlinedTextField(
                    value = text,
                    onValueChange = { text = it },
                    modifier = Modifier.heightIn(min = 140.dp),
                    textStyle = TextStyle(fontFamily = FontFamily.Monospace),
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
                .padding(horizontal = 16.dp)
                .padding(bottom = 24.dp),
            verticalArrangement = Arrangement.spacedBy(10.dp),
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
                style = MaterialTheme.typography.bodySmall,
                fontFamily = FontFamily.Monospace,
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
            Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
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
    Row(
        modifier = Modifier.fillMaxWidth(),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.SpaceBetween,
    ) {
        Column(
            modifier = Modifier.weight(1f).padding(end = 12.dp),
            verticalArrangement = Arrangement.spacedBy(2.dp),
        ) {
            Text(title, style = MaterialTheme.typography.bodyMedium)
            Text(
                text = subtitle,
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
        }
        Switch(
            checked = checked,
            onCheckedChange = onCheckedChange,
            enabled = enabled,
        )
    }
}

@Composable
private fun QueueOptionRow(
    label: String,
    options: List<String>,
    selected: String,
    enabled: Boolean,
    onSelect: (String) -> Unit,
) {
    Row(
        modifier = Modifier.fillMaxWidth(),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.SpaceBetween,
    ) {
        Text(
            text = label,
            style = MaterialTheme.typography.bodyMedium,
            modifier = Modifier.padding(end = 8.dp),
        )
        Row(horizontalArrangement = Arrangement.spacedBy(6.dp)) {
            options.forEach { option ->
                FilterChip(
                    selected = selected == option,
                    onClick = { onSelect(option) },
                    enabled = enabled,
                    label = { Text(option, maxLines = 1) },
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
