package dev.aragent.core.chatui

import androidx.compose.foundation.background
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.MaterialTheme
import androidx.compose.runtime.Composable
import androidx.compose.runtime.Immutable
import androidx.compose.runtime.remember
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.text.AnnotatedString
import dev.aragent.core.ui.LocalAragentSpacingTokens
import dev.aragent.core.ui.MarkdownText

/**
 * One standalone full-view body block (input above output, Step 2):
 * verbatim [content] rendered in its own tonal container below the
 * header — never as a tab and never inside the header title.
 * [input] blocks sit above the output body; [output] blocks (the
 * [tabs] body) below them.
 */
@Immutable
internal data class FullViewBlock(
    val content: String,
    val language: String = "",
    val startLine: Int = 1,
    val isDiff: Boolean = false,
    val defaultWrap: Boolean = true,
)

/** One standalone input block in its own tonal container (Step 2):
 *  same rounded `surfaceContainerLow` treatment as the chat input
 *  compartment, capped so a long command never crowds out output.
 *  The code body reuses the tab body's scroll mechanics (vertical
 *  lazy scroll, horizontal when nowrap) inside the cap, so long
 *  commands and long lines stay reachable instead of clipping. */
@Composable
@Suppress("FunctionNaming")
internal fun FullViewBlockContainer(
    block: FullViewBlock,
    wrap: Boolean,
    shape: RoundedCornerShape,
) {
    val spacing = LocalAragentSpacingTokens.current
    val lines = remember(block.content) { fullViewContentLines(block.content) }
    val markdown = block.language == FULLVIEW_MARKDOWN_LANGUAGE
    Column(
        modifier = Modifier
            .fillMaxWidth()
            .clip(shape)
            .background(MaterialTheme.colorScheme.surfaceContainerLow, shape)
            .padding(spacing.md),
        verticalArrangement = Arrangement.spacedBy(spacing.xs),
    ) {
        if (markdown) {
            SelectionContainer {
                Box(
                    modifier = Modifier
                        .heightIn(max = TOOL_INPUT_MAX_HEIGHT)
                        .verticalScroll(rememberScrollState()),
                ) {
                    MarkdownText(
                        text = block.content,
                        modifier = Modifier.fillMaxWidth(),
                    )
                }
            }
        } else {
            Box(modifier = Modifier.heightIn(max = TOOL_INPUT_MAX_HEIGHT)) {
                FullViewCodeBodyWrapped(
                    lines = lines,
                    content = block.content,
                    language = block.language,
                    startLine = block.startLine,
                    isDiff = block.isDiff,
                    wrap = wrap,
                )
            }
        }
    }
}

/** Non-lazy wrapped-height code body for short standalone input
 *  blocks: vertical scroll inside the caller's height cap without a
 *  lazy list filling the whole cap for a one-line command. */
@Composable
@Suppress("FunctionNaming", "LongParameterList")
internal fun FullViewCodeBodyWrapped(
    lines: List<String>,
    content: String,
    language: String,
    startLine: Int,
    isDiff: Boolean,
    wrap: Boolean,
    modifier: Modifier = Modifier,
) {
    val spacing = LocalAragentSpacingTokens.current
    val highlightedLines = rememberHighlightedLines(
        code = content,
        language = language,
        diffLines = isDiff,
    )
    val gutterWidth = rememberFullViewGutterWidth(startLine, lines.size)
    val hScroll = rememberScrollState()
    val vScroll = rememberScrollState()
    val nowrapContentWidth = rememberFullViewNowrapWidth(lines, gutterWidth, wrap)
    Box(
        modifier = modifier.then(
            if (wrap) Modifier else Modifier.horizontalScroll(hScroll),
        ),
    ) {
        SelectionContainer {
            Column(
                modifier = Modifier
                    .then(if (wrap) Modifier.fillMaxWidth() else Modifier.width(nowrapContentWidth))
                    .verticalScroll(vScroll)
                    .padding(horizontal = spacing.sm),
            ) {
                lines.forEachIndexed { index, line ->
                    FullViewLineRow(
                        number = startLine + index,
                        text = highlightedLines.getOrNull(index) ?: AnnotatedString(line),
                        wrap = wrap,
                        isDiff = isDiff,
                        gutterWidth = gutterWidth,
                    )
                }
            }
        }
    }
}
