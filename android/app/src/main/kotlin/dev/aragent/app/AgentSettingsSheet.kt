package dev.aragent.app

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
import androidx.compose.material.icons.outlined.ContentCopy
import androidx.compose.material.icons.outlined.FolderOpen
import androidx.compose.material.icons.outlined.Refresh
import androidx.compose.material.icons.outlined.Security
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.FilterChip
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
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

private val APPROVAL_MODES = listOf(
    "yolo" to "Yolo (auto-approve)",
    "write" to "Write (ask on shell/edit)",
    "ask" to "Ask (confirm every action)",
)

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun AgentSettingsSheet(
    approvalMode: String,
    serviceConnected: Boolean,
    diagnosticsProvider: () -> Map<String, String>,
    onSelectApprovalMode: (String) -> Unit,
    onRestartAgent: () -> Unit,
    onDismiss: () -> Unit,
) {
    val context = LocalContext.current
    @Suppress("DEPRECATION")
    val clipboard = LocalClipboardManager.current
    var refreshTick by remember { mutableStateOf(0) }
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
                        imageVector = Icons.Outlined.Security,
                        contentDescription = null,
                        tint = MaterialTheme.colorScheme.primary,
                    )
                    Text("Agent Settings & Diagnostics", style = MaterialTheme.typography.titleMedium)
                }
                IconButton(onClick = { refreshTick++ }) {
                    Icon(Icons.Outlined.Refresh, contentDescription = "Refresh diagnostics")
                }
            }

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
                    Icon(Icons.Outlined.FolderOpen, contentDescription = null, modifier = Modifier.size(16.dp))
                    Spacer(Modifier.width(6.dp))
                    Text("Grant All Files Access in Settings")
                }
            }

            HorizontalDivider()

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
                        Icon(Icons.Outlined.ContentCopy, contentDescription = null, modifier = Modifier.size(16.dp))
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
