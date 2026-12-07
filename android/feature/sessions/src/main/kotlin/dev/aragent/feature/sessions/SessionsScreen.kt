package dev.aragent.feature.sessions

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.material3.Button
import androidx.compose.material3.ElevatedCard
import androidx.compose.material3.FilterChip
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.unit.dp

@Composable
fun SessionsScreen(
    state: SessionsUiState,
    onNewSession: () -> Unit,
    onSwitchSession: (String) -> Unit,
    onSetModel: (String, String) -> Unit,
    onBranch: (String) -> Unit,
    onRefresh: () -> Unit,
    onLoadModels: () -> Unit,
    onDismissError: () -> Unit,
    modifier: Modifier = Modifier,
) {
    var sessionPath by remember { mutableStateOf("") }
    var entryId by remember { mutableStateOf("") }
    var provider by remember { mutableStateOf("") }
    var modelId by remember { mutableStateOf("") }

    Column(modifier = modifier.fillMaxSize().padding(12.dp)) {
        ElevatedCard(modifier = Modifier.fillMaxWidth()) {
            Column(modifier = Modifier.padding(12.dp)) {
                Text("Current session", style = MaterialTheme.typography.titleMedium)
                Text(state.sessionName ?: state.sessionId ?: "No active session")
                Text(
                    text = state.sessionFile.orEmpty(),
                    fontFamily = FontFamily.Monospace,
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
                Text("Model: ${state.currentModel ?: "default"}")
            }
        }

        state.status?.let { Text(it, modifier = Modifier.padding(vertical = 4.dp)) }
        state.error?.let { message ->
            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.SpaceBetween,
            ) {
                Text(message, color = MaterialTheme.colorScheme.error)
                TextButton(onClick = onDismissError) { Text("Dismiss") }
            }
        }

        Row(
            modifier = Modifier.fillMaxWidth().padding(top = 8.dp),
            horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            Button(onClick = onNewSession) { Text("New session") }
            Button(onClick = onRefresh) { Text("Refresh") }
        }

        OutlinedTextField(
            value = sessionPath,
            onValueChange = { sessionPath = it },
            label = { Text("Session file path") },
            modifier = Modifier.fillMaxWidth().padding(top = 8.dp),
            singleLine = true,
        )
        Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            Button(
                onClick = {
                    onSwitchSession(sessionPath)
                    sessionPath = ""
                },
            ) { Text("Switch") }
        }

        OutlinedTextField(
            value = entryId,
            onValueChange = { entryId = it },
            label = { Text("Branch entry id") },
            modifier = Modifier.fillMaxWidth(),
            singleLine = true,
        )
        Button(
            onClick = {
                onBranch(entryId)
                entryId = ""
            },
        ) { Text("Branch") }

        Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            OutlinedTextField(
                value = provider,
                onValueChange = { provider = it },
                label = { Text("Provider") },
                modifier = Modifier.weight(1f),
                singleLine = true,
            )
            OutlinedTextField(
                value = modelId,
                onValueChange = { modelId = it },
                label = { Text("Model id") },
                modifier = Modifier.weight(1f),
                singleLine = true,
            )
        }
        Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            Button(onClick = { onSetModel(provider, modelId) }) { Text("Set model") }
            TextButton(onClick = onLoadModels) { Text("Load models") }
        }

        LazyColumn(modifier = Modifier.weight(1f).fillMaxWidth()) {
            items(state.models, key = { it.label }) { model ->
                FilterChip(
                    selected = state.currentModel == model.label,
                    onClick = {
                        provider = model.provider
                        modelId = model.modelId
                        onSetModel(model.provider, model.modelId)
                    },
                    label = { Text(model.label) },
                    modifier = Modifier.padding(vertical = 2.dp),
                )
            }
        }
    }
}
