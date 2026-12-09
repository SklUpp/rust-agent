package dev.aragent.app

import android.Manifest
import android.content.Intent
import android.content.pm.PackageManager
import android.net.Uri
import android.os.Build
import android.os.Environment
import android.provider.Settings
import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.clickable
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.Refresh
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.FilterChip
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.ScrollableTabRow
import androidx.compose.material3.SegmentedButton
import androidx.compose.material3.SegmentedButtonDefaults
import androidx.compose.material3.SingleChoiceSegmentedButtonRow
import androidx.compose.material3.Surface
import androidx.compose.material3.Switch
import androidx.compose.material3.Tab
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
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
import dev.aragent.core.ui.AragentIcons
import dev.aragent.core.ui.StatusPill
import dev.aragent.core.ui.StatusTone
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonNull
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.booleanOrNull
import kotlinx.serialization.json.contentOrNull
import kotlinx.serialization.json.jsonPrimitive
import kotlin.math.abs

private val APPROVAL_MODES = listOf(
    "yolo" to "Yolo (auto-approve)",
    "write" to "Write (ask on shell/edit)",
    "ask" to "Ask (confirm every action)",
)

private enum class SettingsTab(val label: String) {
    AGENT("Agent"),
    SETTINGS("Settings"),
    STORAGE("Storage"),
    DIAGNOSTICS("Diagnostics"),
}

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
) {
    val context = LocalContext.current
    @Suppress("DEPRECATION")
    val clipboard = LocalClipboardManager.current
    var refreshTick by remember { mutableStateOf(0) }
    var selectedTab by remember { mutableIntStateOf(0) }
    val diagnostics = remember(approvalMode, serviceConnected, refreshTick) {
        diagnosticsProvider()
    }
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

    ModalBottomSheet(onDismissRequest = onDismiss) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .heightIn(max = 600.dp)
                .verticalScroll(rememberScrollState())
                .padding(horizontal = 16.dp)
                .padding(bottom = 24.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            Row(
                modifier = Modifier.fillMaxWidth(),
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
                    Text("Agent Settings & Diagnostics", style = MaterialTheme.typography.titleMedium)
                }
                IconButton(onClick = { refreshTick++ }) {
                    Icon(Icons.Outlined.Refresh, contentDescription = "Refresh diagnostics")
                }
            }
            SingleChoiceSegmentedButtonRow(modifier = Modifier.fillMaxWidth()) {
                SettingsTab.entries.forEachIndexed { index, tab ->
                    SegmentedButton(
                        selected = selectedTab == index,
                        onClick = { selectedTab = index },
                        shape = SegmentedButtonDefaults.itemShape(
                            index = index,
                            count = SettingsTab.entries.size,
                        ),
                        label = { Text(tab.label, maxLines = 1) },
                    )
                }
            }

            when (SettingsTab.entries[selectedTab]) {
                SettingsTab.AGENT -> {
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
                    Text("Appearance", style = MaterialTheme.typography.titleSmall)
                    QueueOptionRow(
                        label = "Theme",
                        options = listOf("system", "dark", "light"),
                        selected = themeMode,
                        enabled = true,
                        onSelect = onSelectThemeMode,
                    )
                }

                SettingsTab.SETTINGS -> SettingsCatalogPane(
                    catalog = settingsCatalog,
                    loading = settingsLoading,
                    onLoad = onLoadSettings,
                    onSet = onSetSetting,
                )

                SettingsTab.STORAGE -> {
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

                SettingsTab.DIAGNOSTICS -> {
                    Row(
                        modifier = Modifier.fillMaxWidth(),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.SpaceBetween,
                    ) {
                        Text("Runtime environment", style = MaterialTheme.typography.titleSmall)
                        Row {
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
                            TextButton(onClick = onRestartAgent) {
                                Text("Restart")
                            }
                        }
                    }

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
        }
    }
}

/**
 * Schema-driven pane: one compact row per setting, grouped per `TAB_GROUPS`.
 * Hidden/desktop-only entries surface only while searching, badged and
 * read-only.
 */
@Composable
private fun SettingsCatalogPane(
    catalog: JsonElement?,
    loading: Boolean,
    onLoad: () -> Unit,
    onSet: (String, String) -> Unit,
) {
    val settings = remember(catalog) { parseCatalogSettings(catalog) }
    val resolvedByPath = remember(settings) {
        settings.associate { it.path to it.resolved() }
    }
    var query by rememberSaveable { mutableStateOf("") }
    var selectedTab by rememberSaveable { mutableIntStateOf(0) }
    var editing by remember { mutableStateOf<CatalogSetting?>(null) }
    var details by remember { mutableStateOf<CatalogSetting?>(null) }

    Row(
        modifier = Modifier.fillMaxWidth(),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.SpaceBetween,
    ) {
        Column(modifier = Modifier.weight(1f)) {
            Text("Agent configuration", style = MaterialTheme.typography.titleSmall)
            Text(
                text = "Layered settings. Tap a row to edit; long-press for details.",
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
        }
        TextButton(onClick = onLoad, enabled = !loading) {
            Text(if (loading) "Loading…" else "Reload")
        }
    }

    OutlinedTextField(
        value = query,
        onValueChange = { query = it },
        modifier = Modifier.fillMaxWidth(),
        singleLine = true,
        label = { Text("Search settings") },
        placeholder = { Text("Also finds unsupported / desktop-only keys") },
        trailingIcon = {
            if (query.isNotEmpty()) {
                TextButton(onClick = { query = "" }) { Text("Clear") }
            }
        },
    )

    if (settings.isEmpty()) {
        Text(
            text = if (loading) "Loading configuration…" else "No configuration schema available.",
            style = MaterialTheme.typography.bodySmall,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
        )
        return
    }

    val searching = query.isNotBlank()
    val tabsWithSettings = OMP_TABS.filter { spec -> settings.any { it.tab == spec.id } }
    if (tabsWithSettings.isEmpty()) {
        Text(
            text = "No renderable settings in this catalog.",
            style = MaterialTheme.typography.bodySmall,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
        )
        return
    }
    val selectedSpec = tabsWithSettings.getOrNull(selectedTab.coerceIn(0, tabsWithSettings.lastIndex))
        ?: tabsWithSettings.first()
    val matches = remember(settings, query) {
        if (query.isBlank()) {
            emptyList()
        } else {
            settings.filter { setting ->
                setting.path !in AGENT_OWNED_SCHEMA_PATHS && setting.matches(query.trim())
            }
        }
    }

    if (!searching) {
        ScrollableTabRow(
            selectedTabIndex = tabsWithSettings.indexOf(selectedSpec).coerceAtLeast(0),
            modifier = Modifier.fillMaxWidth(),
            edgePadding = 0.dp,
        ) {
            tabsWithSettings.forEach { spec ->
                Tab(
                    selected = spec == selectedSpec,
                    onClick = { selectedTab = tabsWithSettings.indexOf(spec) },
                    text = { Text(spec.label, maxLines = 1) },
                    icon = {
                        Icon(
                            imageVector = spec.icon,
                            contentDescription = null,
                            modifier = Modifier.size(18.dp),
                        )
                    },
                )
            }
        }
        val visible = remember(settings, resolvedByPath, selectedSpec) {
            settings.filter { setting ->
                setting.tab == selectedSpec.id &&
                    !setting.isUnsupported() &&
                    !setting.isDesktopOnly() &&
                    setting.path !in AGENT_OWNED_SCHEMA_PATHS &&
                    !setting.hiddenByCondition(resolvedByPath)
            }
        }
        SettingsGroupList(
            tab = selectedSpec,
            settings = visible,
            onEdit = { editing = it },
            onDetails = { details = it },
            onSet = onSet,
        )
    } else {
        Text(
            text = "${matches.size} match${if (matches.size == 1) "" else "es"}",
            style = MaterialTheme.typography.labelLarge,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
        )
        OMP_TABS.forEach { spec ->
            val forTab = matches.filter { it.tab == spec.id }
            if (forTab.isNotEmpty()) {
                Text(spec.label, style = MaterialTheme.typography.titleSmall)
                SettingsGroupList(
                    tab = spec,
                    settings = forTab,
                    onEdit = { editing = it },
                    onDetails = { details = it },
                    onSet = onSet,
                )
            }
        }
        if (matches.isEmpty()) {
            Text(
                text = "No settings match \"$query\".",
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
        }
    }

    editing?.let { setting ->
        SettingEditDialog(
            setting = setting,
            onDismiss = { editing = null },
            onSave = { value ->
                onSet(setting.path, value)
                editing = null
            },
        )
    }
    details?.let { setting ->
        SettingDetailsDialog(
            setting = setting,
            onDismiss = { details = null },
            onReset = {
                onSet(setting.path, "null")
                details = null
            },
        )
    }
}

@Composable
private fun SettingsGroupList(
    tab: OmpTab,
    settings: List<CatalogSetting>,
    onEdit: (CatalogSetting) -> Unit,
    onDetails: (CatalogSetting) -> Unit,
    onSet: (String, String) -> Unit,
) {
    if (settings.isEmpty()) {
        Text(
            text = "No settings in this tab.",
            style = MaterialTheme.typography.bodySmall,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
        )
        return
    }
    val groups = remember(settings) { settings.map { it.group }.distinct() }
    val ordered = remember(groups, tab) {
        val ungrouped = groups.filter { it.isBlank() }
        val known = tab.groups.filter { it in groups }
        val extra = groups.filter { it.isNotBlank() && it !in tab.groups }.sorted()
        ungrouped + known + extra
    }
    Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
        ordered.forEach { group ->
            if (group.isNotBlank()) {
                Text(
                    text = group,
                    style = MaterialTheme.typography.labelLarge,
                    color = MaterialTheme.colorScheme.primary,
                    modifier = Modifier.padding(top = 8.dp, bottom = 2.dp),
                )
            }
            settings.filter { it.group == group }.forEach { setting ->
                CompactSettingRow(
                    setting = setting,
                    resolved = setting.resolved(),
                    onEdit = { onEdit(setting) },
                    onDetails = { onDetails(setting) },
                    onToggle = { checked -> onSet(setting.path, checked.toString()) },
                )
                HorizontalDivider(color = MaterialTheme.colorScheme.outlineVariant)
            }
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
    val items = remember(setting.path) { initial.toMutableList() }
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

@Composable
private fun SettingDetailsDialog(
    setting: CatalogSetting,
    onDismiss: () -> Unit,
    onReset: () -> Unit,
) {
    @Suppress("DEPRECATION")
    val clipboard = LocalClipboardManager.current
    val defaultLabel = setting.defaultElement?.toString() ?: "unset"
    val currentLabel = setting.effective?.toString() ?: "default"
    AlertDialog(
        onDismissRequest = onDismiss,
        title = { Text(setting.label) },
        text = {
            Column(
                modifier = Modifier
                    .heightIn(max = 420.dp)
                    .verticalScroll(rememberScrollState()),
                verticalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                Text(
                    text = setting.description.ifBlank { "No description." },
                    style = MaterialTheme.typography.bodySmall,
                )
                Text(
                    text = setting.path,
                    style = MaterialTheme.typography.bodySmall,
                    fontFamily = FontFamily.Monospace,
                    color = MaterialTheme.colorScheme.primary,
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
            }
        },
        confirmButton = {
            TextButton(onClick = onReset) { Text("Reset to default") }
        },
        dismissButton = {
            Row {
                TextButton(
                    onClick = { clipboard.setText(AnnotatedString(setting.path)) },
                ) { Text("Copy key") }
                TextButton(onClick = onDismiss) { Text("Close") }
            }
        },
    )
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
