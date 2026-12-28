package dev.aragent.agent

import android.app.Activity
import android.content.Context
import android.content.Intent
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.material3.Button
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableLongStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import dev.aragent.core.diagnostics.DiagLog
import java.io.File
import java.util.Locale
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext

private const val VERBOSE_DURATION_MS = 30L * 60L * 1_000L
private const val MILLIS_PER_MINUTE = 60_000L
private const val REMAINING_ROUNDING_MS = 59_999L
private const val TICK_INTERVAL_MS = 1_000L
private const val BYTES_PER_MB = 1024.0 * 1024.0
private const val PADDING_HORIZONTAL_DP = 16
private const val PADDING_VERTICAL_DP = 8
private const val SECTION_SPACING_DP = 12
private const val MIN_REMAINING_MINUTES = 1
private const val NO_CRASHES = 0

private class DiagnosticsUiState {
    var verboseUntil by mutableLongStateOf(DiagLog.verboseUntil())
    var nowMs by mutableLongStateOf(System.currentTimeMillis())
    var busy by mutableStateOf(false)
    var refreshToken by mutableIntStateOf(0)
    var totalBytes by mutableLongStateOf(0L)
    var crashes by mutableIntStateOf(NO_CRASHES)
}

/**
 * Minimal diagnostics screen: verbose-log toggle (30 minutes, with
 * remaining minutes), log-size row, export-share button and clear-logs
 * button. Exactly those four elements; all persistence and export work
 * stays off the main thread.
 */
@Composable
@Suppress("FunctionNaming")
internal fun AgentDiagnosticsScreen(
    activeModel: String?,
    modifier: Modifier = Modifier,
) {
    val context = LocalContext.current
    val preferences = remember(context) { AgentPreferences(context) }
    val filesDir = remember(context) { context.applicationContext.filesDir }
    val state = rememberDiagnosticsState(preferences, filesDir)
    DiagnosticsBody(state, preferences, activeModel, modifier)
}

@Composable
@Suppress("FunctionNaming")
private fun DiagnosticsBody(
    state: DiagnosticsUiState,
    preferences: AgentPreferences,
    activeModel: String?,
    modifier: Modifier,
) {
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    val verboseActive = state.verboseUntil > state.nowMs
    val remainingMinutes = computeRemainingMinutes(state.verboseUntil, state.nowMs)
    val sizeText = stringResource(
        R.string.diagnostics_size_format,
        formatMegabytes(state.totalBytes),
    )
    val crashesText = if (state.crashes > NO_CRASHES) {
        " | " + stringResource(R.string.diagnostics_crashes, state.crashes)
    } else {
        ""
    }
    Column(
        modifier = modifier.padding(
            horizontal = PADDING_HORIZONTAL_DP.dp,
            vertical = PADDING_VERTICAL_DP.dp,
        ),
        verticalArrangement = Arrangement.spacedBy(SECTION_SPACING_DP.dp),
    ) {
        VerboseLogsRow(
            verboseActive = verboseActive,
            remainingMinutes = remainingMinutes,
            onToggle = { enabled ->
                val deadline = if (enabled) {
                    System.currentTimeMillis() + VERBOSE_DURATION_MS
                } else {
                    0L
                }
                DiagLog.setVerboseUntil(deadline)
                state.nowMs = System.currentTimeMillis()
                state.verboseUntil = deadline
                scope.launch {
                    withContext(kotlinx.coroutines.NonCancellable) {
                        preferences.setVerboseUntilEpochMs(deadline)
                    }
                }
            },
        )
        Text(
            text = sizeText + crashesText,
            style = MaterialTheme.typography.bodyMedium,
        )
        DiagnosticsExportButton(
            context = context,
            activeModel = activeModel,
            busy = state.busy,
            onBusyChange = { state.busy = it },
            onDone = { state.refreshToken++ },
        )
        DiagnosticsClearButton(
            context = context,
            busy = state.busy,
            onBusyChange = { state.busy = it },
            onDone = { state.refreshToken++ },
        )
    }
}

@Composable
@Suppress("FunctionNaming")
private fun rememberDiagnosticsState(
    preferences: AgentPreferences,
    filesDir: File,
): DiagnosticsUiState {
    val state = remember { DiagnosticsUiState() }
    LaunchedEffect(preferences) {
        val persisted = preferences.verboseUntilEpochMs()
        val now = System.currentTimeMillis()
        val effective = if (persisted > now) persisted else 0L
        if (persisted != effective) {
            withContext(kotlinx.coroutines.NonCancellable) {
                preferences.setVerboseUntilEpochMs(effective)
            }
        }
        DiagLog.setVerboseUntil(effective)
        state.nowMs = now
        state.verboseUntil = effective
    }
    LaunchedEffect(state.verboseUntil) {
        while (state.verboseUntil > 0L) {
            val now = System.currentTimeMillis()
            state.nowMs = now
            if (now >= state.verboseUntil) {
                DiagLog.setVerboseUntil(0L)
                withContext(kotlinx.coroutines.NonCancellable) {
                    preferences.setVerboseUntilEpochMs(0L)
                }
                state.verboseUntil = 0L
                break
            }
            delay(TICK_INTERVAL_MS)
        }
    }
    LaunchedEffect(state.refreshToken) {
        val (bytes, crashCount) = withContext(Dispatchers.IO) {
            DiagnosticsExporter.totalLogsBytes(filesDir) to
                DiagnosticsExporter.crashesCount(filesDir)
        }
        state.totalBytes = bytes
        state.crashes = crashCount
    }
    return state
}

@Composable
@Suppress("FunctionNaming")
private fun VerboseLogsRow(
    verboseActive: Boolean,
    remainingMinutes: Int,
    onToggle: (Boolean) -> Unit,
) {
    Row(
        modifier = Modifier.fillMaxWidth(),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.SpaceBetween,
    ) {
        Column(modifier = Modifier.weight(1f)) {
            Text(
                text = stringResource(R.string.diagnostics_verbose),
                style = MaterialTheme.typography.bodyLarge,
            )
            if (verboseActive) {
                Text(
                    text = stringResource(R.string.diagnostics_verbose_remaining, remainingMinutes),
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }
        }
        Switch(
            checked = verboseActive,
            onCheckedChange = onToggle,
        )
    }
}

@Composable
@Suppress("FunctionNaming")
private fun DiagnosticsExportButton(
    context: Context,
    activeModel: String?,
    busy: Boolean,
    onBusyChange: (Boolean) -> Unit,
    onDone: () -> Unit,
) {
    val scope = rememberCoroutineScope()
    val shareTitle = stringResource(R.string.diagnostics_share_title)
    Button(
        onClick = {
            if (!busy) {
                onBusyChange(true)
                scope.launch {
                    val zip = DiagnosticsExporter.export(context, activeModel)
                    if (zip != null) {
                        runCatching {
                            val chooser = Intent.createChooser(
                                DiagnosticsExporter.shareIntent(context, zip),
                                shareTitle,
                            )
                            if (context !is Activity) {
                                chooser.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
                            }
                            context.startActivity(chooser)
                        }.onFailure { error ->
                            DiagLog.w(
                                "exporter",
                                "share_failed",
                                "diagnostics share failed",
                                mapOf("err" to error.javaClass.simpleName),
                                error,
                            )
                        }
                    }
                    onBusyChange(false)
                    onDone()
                }
            }
        },
        enabled = !busy,
        modifier = Modifier.fillMaxWidth(),
    ) {
        Text(
            text = if (busy) {
                stringResource(R.string.diagnostics_export_progress)
            } else {
                stringResource(R.string.diagnostics_export)
            },
        )
    }
}

@Composable
@Suppress("FunctionNaming")
private fun DiagnosticsClearButton(
    context: Context,
    busy: Boolean,
    onBusyChange: (Boolean) -> Unit,
    onDone: () -> Unit,
) {
    val scope = rememberCoroutineScope()
    OutlinedButton(
        onClick = {
            if (!busy) {
                onBusyChange(true)
                scope.launch {
                    DiagnosticsExporter.clearLogs(context)
                    onBusyChange(false)
                    onDone()
                }
            }
        },
        enabled = !busy,
        modifier = Modifier.fillMaxWidth(),
    ) {
        Text(text = stringResource(R.string.diagnostics_clear))
    }
}

private fun formatMegabytes(bytes: Long): String =
    String.format(Locale.US, "%.1f", bytes / BYTES_PER_MB)

private fun computeRemainingMinutes(verboseUntil: Long, nowMs: Long): Int =
    if (verboseUntil > nowMs) {
        (((verboseUntil - nowMs) + REMAINING_ROUNDING_MS) / MILLIS_PER_MINUTE)
            .toInt()
            .coerceAtLeast(MIN_REMAINING_MINUTES)
    } else {
        NO_CRASHES
    }
