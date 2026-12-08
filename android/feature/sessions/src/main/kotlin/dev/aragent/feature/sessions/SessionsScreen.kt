package dev.aragent.feature.sessions

import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.material3.Button
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.ElevatedCard
import androidx.compose.material3.ExposedDropdownMenu
import androidx.compose.material3.ExposedDropdownMenuAnchorType
import androidx.compose.material3.ExposedDropdownMenuBox
import androidx.compose.material3.ExposedDropdownMenuDefaults
import androidx.compose.material3.FilterChip
import androidx.compose.material3.ListItem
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
    onSelectSession: (String) -> Unit,
    onResumeSelected: () -> Unit,
    onForkSelected: () -> Unit,
    onDismissError: () -> Unit,
    modifier: Modifier = Modifier,
) {
    var sessionPath by remember { mutableStateOf("") }
    var entryId by remember { mutableStateOf("") }
    var modelExpanded by remember { mutableStateOf(false) }
    var selectedModel by remember(state.currentModel) {
        mutableStateOf(state.currentModel.orEmpty())
    }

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

        ExposedDropdownMenuBox(
            expanded = modelExpanded,
            onExpandedChange = { modelExpanded = !modelExpanded },
            modifier = Modifier.fillMaxWidth(),
        ) {
            OutlinedTextField(
                value = selectedModel.ifBlank { "Default model" },
                onValueChange = {},
                readOnly = true,
                label = { Text("Model") },
                trailingIcon = {
                    ExposedDropdownMenuDefaults.TrailingIcon(expanded = modelExpanded)
                },
                modifier = Modifier
                    .menuAnchor(ExposedDropdownMenuAnchorType.PrimaryNotEditable)
                    .fillMaxWidth(),
            )
            ExposedDropdownMenu(
                expanded = modelExpanded,
                onDismissRequest = { modelExpanded = false },
            ) {
                state.models.forEach { model ->
                    DropdownMenuItem(
                        text = { Text(model.label) },
                        onClick = {
                            selectedModel = model.label
                            modelExpanded = false
                            onSetModel(model.provider, model.modelId)
                        },
                    )
                }
            }
        }
        Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            TextButton(onClick = onLoadModels) { Text("Refresh models") }
        }

        Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            Button(onClick = onResumeSelected) { Text("Resume selected") }
            Button(onClick = onForkSelected) { Text("Fork selected") }
        }

        LazyColumn(modifier = Modifier.weight(1f).fillMaxWidth()) {
            item { Text("Sessions", style = MaterialTheme.typography.titleSmall) }
            items(state.sessions, key = { it.path }) { session ->
                ListItem(
                    headlineContent = { Text(session.name) },
                    supportingContent = { Text(session.path, fontFamily = FontFamily.Monospace) },
                    modifier = Modifier.clickable { onSelectSession(session.path) },
                )
                if (state.selectedSessionPath == session.path) {
                    Text(
                        "Selected",
                        style = MaterialTheme.typography.labelSmall,
                        modifier = Modifier.padding(horizontal = 16.dp),
                    )
                }
            }
            item { Text("Models", style = MaterialTheme.typography.titleSmall) }
            items(state.models, key = { it.label }) { model ->
                FilterChip(
                    selected = state.currentModel == model.label,
                    onClick = {
                        selectedModel = model.label
                        onSetModel(model.provider, model.modelId)
                    },
                    label = { Text(model.label) },
                    modifier = Modifier.padding(vertical = 2.dp),
                )
            }
        }
    }
}
