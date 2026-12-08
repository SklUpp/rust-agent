package dev.aragent.feature.chat

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.clickable
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.ElevatedCard
import androidx.compose.material3.FilledTonalButton
import androidx.compose.material3.FilterChip
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedCard
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.unit.dp
import dev.aragent.core.data.rpc.ExtensionUiRequest

@Composable
fun ChatScreen(
    state: ChatUiState,
    onSend: (String) -> Unit,
    onSteer: (String) -> Unit,
    onAbort: () -> Unit,
    onAnswerConfirmed: (Boolean) -> Unit,
    onAnswerValue: (String) -> Unit,
    onCancelDialog: () -> Unit,
    onDismissError: () -> Unit,
    onDismissNotice: () -> Unit,
    modifier: Modifier = Modifier,
) {
    var draft by remember { mutableStateOf("") }

    Column(modifier = modifier.fillMaxSize()) {
        if (state.streaming) {
            LinearProgressIndicator(modifier = Modifier.fillMaxWidth())
        }

        state.notice?.let { message ->
            Row(
                modifier = Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 4.dp),
                horizontalArrangement = Arrangement.SpaceBetween,
            ) {
                Text(
                    text = message,
                    style = MaterialTheme.typography.bodySmall,
                    modifier = Modifier.weight(1f),
                )
                TextButton(onClick = onDismissNotice) { Text("Dismiss") }
            }
        }

        state.error?.let { message ->
            Row(
                modifier = Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 4.dp),
                horizontalArrangement = Arrangement.SpaceBetween,
            ) {
                Text(
                    text = message,
                    color = MaterialTheme.colorScheme.error,
                    style = MaterialTheme.typography.bodySmall,
                    modifier = Modifier.weight(1f),
                )
                TextButton(onClick = onDismissError) { Text("Dismiss") }
            }
        }

        LazyColumn(
            modifier = Modifier.weight(1f).fillMaxWidth(),
            contentPadding = PaddingValues(16.dp),
            verticalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            items(state.messages, key = { it.id }) { message ->
                MessageCard(message)
            }
            items(state.tools, key = { "tool-${it.id}" }) { tool ->
                ToolCard(tool)
            }
        }

        HorizontalDivider()
        Row(
            modifier = Modifier.fillMaxWidth().imePadding().padding(12.dp),
            horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            OutlinedTextField(
                value = draft,
                onValueChange = { draft = it },
                modifier = Modifier.weight(1f),
                label = { Text("Message") },
                maxLines = 4,
            )
            if (state.streaming) {
                FilledTonalButton(onClick = onAbort) { Text("Stop") }
                FilledTonalButton(
                    onClick = {
                        if (draft.isNotBlank()) {
                            onSteer(draft)
                            draft = ""
                        }
                    },
                ) { Text("Steer") }
            } else {
                FilledTonalButton(
                    onClick = {
                        if (draft.isNotBlank()) {
                            onSend(draft)
                            draft = ""
                        }
                    },
                ) { Text("Send") }
            }
        }
    }

    state.dialog?.let { dialog ->
        DialogPrompt(
            dialog = dialog,
            onAnswerConfirmed = onAnswerConfirmed,
            onAnswerValue = onAnswerValue,
            onCancel = onCancelDialog,
        )
    }
}

@Composable
private fun MessageCard(message: ChatMessage) {
    val cardModifier = Modifier.fillMaxWidth()
    if (message.role == "user") {
        ElevatedCard(modifier = cardModifier) {
            SelectionContainer {
                Text(
                    text = message.text,
                    style = MaterialTheme.typography.bodyMedium,
                    modifier = Modifier.padding(12.dp),
                )
            }
        }
    } else {
        OutlinedCard(modifier = cardModifier) {
            Column(modifier = Modifier.padding(12.dp)) {
                Text(
                    text = message.role.replaceFirstChar { it.uppercase() },
                    style = MaterialTheme.typography.labelMedium,
                )
                if (message.thinking.isNotEmpty()) {
                    Text(
                        text = message.thinking,
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                        modifier = Modifier.padding(top = 4.dp),
                    )
                }
                if (message.text.isNotEmpty()) {
                    SelectionContainer {
                        Text(
                            text = message.text,
                            style = MaterialTheme.typography.bodyMedium,
                            modifier = Modifier.padding(top = 4.dp),
                        )
                    }
                }
            }
        }
    }
}

@Composable
private fun ToolCard(tool: ToolRun) {
    var expanded by rememberSaveable(tool.id) { mutableStateOf(false) }
    OutlinedCard(modifier = Modifier.fillMaxWidth()) {
        Column(
            modifier = Modifier
                .clickable { expanded = !expanded }
                .padding(12.dp),
        ) {
            Text(
                text = if (tool.running) "${tool.name} running" else tool.name,
                style = MaterialTheme.typography.labelLarge,
                color = if (tool.isError) {
                    MaterialTheme.colorScheme.error
                } else {
                    MaterialTheme.colorScheme.onSurface
                },
            )
            if (expanded) {
                SelectionContainer {
                    Text(
                        text = tool.args,
                        style = MaterialTheme.typography.bodySmall,
                        fontFamily = FontFamily.Monospace,
                        modifier = Modifier.padding(top = 4.dp),
                    )
                }
                if (tool.output.isNotEmpty()) {
                    SelectionContainer {
                        Text(
                            text = tool.output,
                            style = MaterialTheme.typography.bodySmall,
                            fontFamily = FontFamily.Monospace,
                            modifier = Modifier.padding(top = 4.dp),
                        )
                    }
                }
            }
        }
    }
}

@Composable
private fun DialogPrompt(
    dialog: ExtensionUiRequest,
    onAnswerConfirmed: (Boolean) -> Unit,
    onAnswerValue: (String) -> Unit,
    onCancel: () -> Unit,
) {
    var input by remember(dialog.id) { mutableStateOf(dialog.placeholder.orEmpty()) }
    var selected by remember(dialog.id) { mutableStateOf<String?>(null) }

    val confirm: () -> Unit = {
        when (dialog.method) {
            "confirm" -> onAnswerConfirmed(true)
            "select" -> selected?.let(onAnswerValue)
            else -> onAnswerValue(input)
        }
    }
    val canConfirm = when (dialog.method) {
        "select" -> selected != null
        "input", "editor" -> input.isNotBlank()
        else -> true
    }

    AlertDialog(
        onDismissRequest = onCancel,
        title = { Text(dialog.title ?: "Agent needs input") },
        text = {
            Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                dialog.message?.let { Text(it) }
                when (dialog.method) {
                    "select" -> dialog.options.forEach { option ->
                        FilterChip(
                            selected = selected == option,
                            onClick = { selected = option },
                            label = { Text(option) },
                        )
                    }
                    "input", "editor", "confirm" -> if (dialog.method != "confirm") {
                        OutlinedTextField(
                            value = input,
                            onValueChange = { input = it },
                            modifier = Modifier.fillMaxWidth(),
                            label = { Text("Response") },
                        )
                    }
                }
            }
        },
        confirmButton = {
            TextButton(onClick = confirm, enabled = canConfirm) { Text("Confirm") }
        },
        dismissButton = {
            TextButton(onClick = onCancel) { Text("Cancel") }
        },
    )
}
