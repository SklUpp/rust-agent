package dev.aragent.feature.projects

import android.net.Uri
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Button
import androidx.compose.material3.HorizontalDivider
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
import java.io.File

@Composable
fun ProjectsScreen(
    state: ProjectUiState,
    onImport: (Uri, String) -> Unit,
    onSelect: (File) -> Unit,
    onOpenFile: (String) -> Unit,
    onExport: (Uri) -> Unit,
    onRefresh: () -> Unit,
    onDismissError: () -> Unit,
    modifier: Modifier = Modifier,
) {
    var projectName by remember { mutableStateOf("") }
    val picker = rememberLauncherForActivityResult(ActivityResultContracts.OpenDocumentTree()) { uri ->
        if (uri != null) onImport(uri, projectName)
    }
    val exporter = rememberLauncherForActivityResult(ActivityResultContracts.OpenDocumentTree()) { uri ->
        if (uri != null) onExport(uri)
    }

    Column(modifier = modifier.fillMaxSize()) {
        Row(
            modifier = Modifier.fillMaxWidth().padding(12.dp),
            horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            OutlinedTextField(
                value = projectName,
                onValueChange = { projectName = it },
                label = { Text("Project name") },
                modifier = Modifier.weight(1f),
                singleLine = true,
            )
            Button(onClick = { picker.launch(null) }, enabled = !state.busy) {
                Text("Import")
            }
        }

        state.status?.let { Text(it, modifier = Modifier.padding(horizontal = 12.dp)) }
        state.error?.let { message ->
            Row(
                modifier = Modifier.fillMaxWidth().padding(horizontal = 12.dp),
                horizontalArrangement = Arrangement.SpaceBetween,
            ) {
                Text(message, color = MaterialTheme.colorScheme.error)
                TextButton(onClick = onDismissError) { Text("Dismiss") }
            }
        }

        HorizontalDivider()
        Row(modifier = Modifier.weight(1f).fillMaxWidth()) {
            LazyColumn(modifier = Modifier.weight(1f)) {
                items(state.projects, key = { it.absolutePath }) { project ->
                    ListItem(
                        headlineContent = { Text(project.name) },
                        supportingContent = {
                            Text(if (state.selected == project) "Selected" else "Workspace")
                        },
                        modifier = Modifier.clickable { onSelect(project) },
                    )
                }
                item {
                    ListItem(
                        headlineContent = { Text("Refresh") },
                        modifier = Modifier.clickable(onClick = onRefresh),
                    )
                }
            }
            Column(modifier = Modifier.weight(1.4f).fillMaxSize()) {
                state.selected?.let { project ->
                    Text(
                        text = "${project.name} · ${state.branch ?: "no git branch"}",
                        style = MaterialTheme.typography.titleSmall,
                        modifier = Modifier.padding(12.dp),
                    )
                    LazyColumn(modifier = Modifier.weight(1f)) {
                        items(state.files, key = { it }) { path ->
                            ListItem(
                                headlineContent = {
                                    Text(path, fontFamily = FontFamily.Monospace)
                                },
                                modifier = Modifier.clickable { onOpenFile(path) },
                            )
                        }
                    }
                }
                if (state.preview.isNotEmpty()) {
                    HorizontalDivider()
                    TextButton(onClick = { exporter.launch(null) }) { Text("Export preview") }
                    Box(
                        modifier = Modifier
                            .fillMaxWidth()
                            .heightIn(max = 240.dp)
                            .verticalScroll(rememberScrollState()),
                    ) {
                        SelectionContainer {
                            Text(
                                text = state.preview,
                                fontFamily = FontFamily.Monospace,
                                style = MaterialTheme.typography.bodySmall,
                                modifier = Modifier.padding(12.dp),
                            )
                        }
                    }
                }
            }
        }
    }
}
