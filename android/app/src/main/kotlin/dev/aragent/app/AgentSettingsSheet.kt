package dev.aragent.app

import dev.aragent.core.ui.AragentIcons

import android.Manifest
import android.content.Intent
import android.content.pm.PackageManager
import android.net.Uri
import android.os.Build
import android.os.Environment
import android.provider.Settings
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.Refresh
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.SegmentedButton
import androidx.compose.material3.SegmentedButtonDefaults
import androidx.compose.material3.SingleChoiceSegmentedButtonRow
import androidx.compose.material3.Switch
import androidx.compose.material3.FilterChip
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalClipboardManager
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.unit.dp
import androidx.core.content.ContextCompat
import dev.aragent.core.ui.StatusPill
import dev.aragent.core.ui.StatusTone
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonNull
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.booleanOrNull
import kotlinx.serialization.json.contentOrNull

private val APPROVAL_MODES = listOf(
    "yolo" to "Yolo (auto-approve)",
    "write" to "Write (ask on shell/edit)",
    "ask" to "Ask (confirm every action)",
)
private enum class SettingsTab(val label: String) {
    AGENT("Agent"),
    CONFIG("Config"),
    STORAGE("Storage"),
    DIAGNOSTICS("Diagnostics"),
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
    onToggleFastMode: (Boolean) -> Unit = {},
    onToggleAutoRetry: (Boolean) -> Unit = {},
    onToggleAutoCompaction: () -> Unit = {},
    onSetSteeringMode: (String) -> Unit = {},
    onSetFollowUpMode: (String) -> Unit = {},
    onSetInterruptMode: (String) -> Unit = {},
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
                .heightIn(max = 560.dp)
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

                SettingsTab.CONFIG -> {
                    Row(
                        modifier = Modifier.fillMaxWidth(),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.SpaceBetween,
                    ) {
                        Column(modifier = Modifier.weight(1f)) {
                            Text("Config schema", style = MaterialTheme.typography.titleSmall)
                            Text(
                                text = "Layered agent configuration exposed by the runtime.",
                                style = MaterialTheme.typography.bodySmall,
                                color = MaterialTheme.colorScheme.onSurfaceVariant,
                            )
                        }
                        TextButton(onClick = onLoadSettings, enabled = !settingsLoading) {
                            Text(if (settingsLoading) "Loading…" else "Reload")
                        }
                    }
                    val settings = ((settingsCatalog as? JsonObject)?.get("settings") as? JsonArray)
                        .orEmpty()
                        .mapNotNull { it as? JsonObject }
                    if (settings.isEmpty()) {
                        Text(
                            text = if (settingsLoading) {
                                "Loading configuration…"
                            } else {
                                "No configuration schema available."
                            },
                            style = MaterialTheme.typography.bodySmall,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                        )
                    } else {
                        val groups = settings.groupBy { setting ->
                            (setting["ui"] as? JsonObject)?.jsonString("tab") ?: "General"
                        }
                        groups.forEach { (group, entries) ->
                            Text(group, style = MaterialTheme.typography.labelLarge)
                            entries.forEach { setting ->
                                SchemaSettingRow(setting = setting, onSet = onSetSetting)
                            }
                        }
                    }
                }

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

@Composable
private fun SchemaSettingRow(
    setting: JsonObject,
    onSet: (String, String) -> Unit,
) {
    val path = setting.jsonString("path") ?: return
    val type = setting.jsonString("type") ?: "string"
    val ui = setting["ui"] as? JsonObject
    val label = ui?.jsonString("label") ?: path
    val description = ui?.jsonString("description")
    val credential = setting.jsonBool("credential") == true
    val modified = setting.jsonBool("isModified") == true
    val effective = setting["effectiveValue"]?.takeIf { it !is JsonNull }
    val values = (setting["values"] as? JsonArray)
        .orEmpty()
        .mapNotNull { (it as? JsonPrimitive)?.contentOrNull }
    var text by remember(path, effective?.toString(), credential) {
        mutableStateOf(if (credential) "" else effective?.asDisplayString().orEmpty())
    }
    val trimmed = text.trim()
    val sendable = trimmed.isNotEmpty() &&
        !(credential && (trimmed.equals("redacted", ignoreCase = true) || trimmed.all { it == '•' }))

    Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
        Row(
            modifier = Modifier.fillMaxWidth(),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            Text(
                text = label,
                style = MaterialTheme.typography.bodyMedium,
                modifier = Modifier.weight(1f),
            )
            if (modified) {
                StatusPill(label = "Modified", tone = StatusTone.Info)
            }
            if (credential) {
                StatusPill(label = "Secret", tone = StatusTone.Warning)
            }
        }
        description?.takeIf { it.isNotBlank() }?.let { hint ->
            Text(
                text = hint,
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
        }
        when {
            type == "boolean" -> {
                Switch(
                    checked = (effective as? JsonPrimitive)?.booleanOrNull ?: false,
                    onCheckedChange = { value -> onSet(path, value.toString()) },
                )
            }
            values.isNotEmpty() -> {
                Row(horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                    values.forEach { value ->
                        FilterChip(
                            selected = (effective as? JsonPrimitive)?.contentOrNull == value,
                            onClick = {
                                onSet(path, JsonPrimitive(value).toString())
                            },
                            label = { Text(value, maxLines = 1) },
                        )
                    }
                }
            }
            else -> {
                Row(
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(6.dp),
                ) {
                    OutlinedTextField(
                        value = text,
                        onValueChange = { text = it },
                        modifier = Modifier.weight(1f),
                        singleLine = true,
                        label = {
                            Text(
                                when {
                                    credential -> "New value"
                                    effective != null -> "Value"
                                    else -> "Unset"
                                },
                            )
                        },
                        placeholder = if (credential) {
                            { Text("Redacted", style = MaterialTheme.typography.bodySmall) }
                        } else {
                            null
                        },
                    )
                    TextButton(
                        onClick = {
                            if (sendable) {
                                onSet(path, JsonPrimitive(trimmed).toString())
                                text = ""
                            }
                        },
                        enabled = sendable,
                    ) { Text("Set") }
                }
            }
        }
    }
}

private fun JsonElement.asDisplayString(): String? = when (this) {
    is JsonPrimitive -> contentOrNull
    is JsonNull -> null
    else -> toString()
}

private fun JsonObject.jsonString(key: String): String? =
    (this[key] as? JsonPrimitive)?.contentOrNull

private fun JsonObject.jsonBool(key: String): Boolean? =
    (this[key] as? JsonPrimitive)?.booleanOrNull

private fun JsonObject.jsonLong(key: String): Long? =
    (this[key] as? JsonPrimitive)?.contentOrNull?.toLongOrNull()
