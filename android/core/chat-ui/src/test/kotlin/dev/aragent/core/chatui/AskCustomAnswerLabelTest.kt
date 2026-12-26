package dev.aragent.core.chatui

import org.junit.Assert.assertEquals
import org.junit.Test

/**
 * Localization plumbing for the ask "custom answer" label.
 *
 * The visible label comes from Android resources
 * (`R.string.tool_ask_custom_answer`: values/strings.xml "✓ Custom
 * answer:", values-ru/strings.xml "✓ Свой вариант:", passed in by
 * ChatToolCards). These JVM tests cannot load Android resources (no
 * Robolectric; chat-ui declares only junit for tests), so they guard
 * the pure plumbing that carries whatever prefix the resource layer
 * supplies: if the label were hardcoded to English anywhere along
 * askAnswersOf/buildToolPresentation, these fail. Resource parity
 * itself (values vs values-ru key presence) has no JVM-testable
 * surface and is verified by inspection only.
 */
class AskCustomAnswerLabelTest {

    private val ruCustomLabel: (String) -> String = { text -> "✓ Свой вариант: $text" }

    private fun askTool(detailsJson: String, output: String = "raw") = ToolRun(
        id = "a1",
        name = "ask",
        args = """{"questions":[{"question":"A?"}]}""",
        output = output,
        running = false,
        detailsJson = detailsJson,
    )

    @Test
    fun askAnswersUseInjectedLocalizedCustomLabel() {
        val tool = askTool(
            """{"questions":[{"id":"q1","question":"Pick?","multi":true},{"id":"q2","question":"Other?"}],""" +
                """"answers":[{"id":"q1","selected_options":["A","B"],"custom_input":"mine"},""" +
                """{"id":"q2","custom_input":"free text"}]}""",
        )
        // Ready options first, then the localized custom line, inside the
        // one numbered entry; custom-only renders the label as the answer.
        assertEquals(
            listOf("1. A, B\n✓ Свой вариант: mine", "2. ✓ Свой вариант: free text"),
            askAnswersOf(tool, customAnswerLabel = ruCustomLabel),
        )
    }

    @Test
    fun buildToolPresentationPlumbsCustomAnswerLabel() {
        val p = buildToolPresentation(
            askTool(
                """{"questions":[{"id":"q1"}],"answers":[{"id":"q1","custom_input":"mine"}]}""",
            ),
            customAnswerLabel = ruCustomLabel,
        )
        assertEquals(listOf("1. ✓ Свой вариант: mine"), p.askAnswers)
        assertEquals("raw", p.askRawOutput)
    }

    @Test
    fun askRawOutputWhitespaceOnlyBlankVerbatimPreservedAndInterruptedSuppressed() {
        val args = """{"questions":[{"question":"A?","options":[{"label":"x"}]}]}"""
        // Whitespace-only output is blank: no raw container, questions-only body.
        val blank = buildToolPresentation(
            ToolRun(id = "a2", name = "ask", args = args, output = "  \n  ", running = false),
        )
        assertEquals("", blank.askRawOutput)
        assertEquals("A?\n- x", blank.primaryText)
        assertEquals(emptyList<String>(), blank.askAnswers)
        // Non-blank raw output is verbatim — surrounding whitespace kept.
        val verbatim = buildToolPresentation(
            ToolRun(id = "a3", name = "ask", args = args, output = "  raw\nsecond  ", running = false),
        )
        assertEquals("  raw\nsecond  ", verbatim.askRawOutput)
        assertEquals("A?\n- x", verbatim.primaryText)
        // Interrupted asks suppress raw output and answers like cancelled ones.
        val interrupted = buildToolPresentation(
            askTool("", output = "raw").copy(isError = true, errorCode = "interrupted"),
        )
        assertEquals("", interrupted.askRawOutput)
        assertEquals(emptyList<String>(), interrupted.askAnswers)
    }
}
