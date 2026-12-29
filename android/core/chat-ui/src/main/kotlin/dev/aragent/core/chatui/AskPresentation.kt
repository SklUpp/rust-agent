package dev.aragent.core.chatui

/*
 * Ask card and answer-formatting presentation extracted from
 * ToolPresentation.kt (Wave 3 decomposition slice K7a).
 */

/** Cancelled-ask signal shared by both body containers (raw output and
 *  numbered answers): suppresses rendering on cancel error codes, an
 *  error output mentioning "cancelled", or a benign skip. Keeping one
 *  predicate prevents the raw container from hiding an error while the
 *  answers container parses the same error prose into fake answers. */
internal fun isAskBodyCancelled(tool: ToolRun): Boolean =
    tool.errorCode.equals("cancelled", true) ||
        tool.errorCode.equals("canceled", true) ||
        tool.errorCode.equals("aborted", true) ||
        tool.errorCode.equals("interrupted", true) ||
        (tool.isError && tool.output.contains("cancelled", ignoreCase = true)) ||
        tool.isBenignSkip()

/** One ask option as parsed from args (label + optional description). */
internal data class AskOptionView(val label: String, val description: String? = null)

/** One ask question as parsed from args, with its optional `hint`. */
internal data class AskQuestionView(
    val text: String,
    val hint: String? = null,
    val id: String? = null,
    val options: List<AskOptionView> = emptyList(),
)

/** Questions parsed from ask args (`questions[]`, else the single
 *  `question` arg / streamed partial preview). Each question carries
 *  its optional `hint` field (Q6) when the engine supplied one. */
internal fun askQuestionsOf(args: Map<String, JsonValue>?, tool: ToolRun): List<AskQuestionView> {
    fun str(obj: JsonValue.Obj, key: String): String? =
        (obj.entries[key] as? JsonValue.Str)?.value?.trim()?.takeIf { it.isNotEmpty() }
    val out = ArrayList<AskQuestionView>()
    for (item in (args?.get("questions") as? JsonValue.Arr)?.items.orEmpty()) {
        val obj = item as? JsonValue.Obj ?: continue
        val question = str(obj, "question") ?: continue
        val options = (obj.entries["options"] as? JsonValue.Arr)?.items.orEmpty().mapNotNull { option ->
            when (option) {
                is JsonValue.Str -> option.value.trim().takeIf { it.isNotEmpty() }
                    ?.let { AskOptionView(it) }
                is JsonValue.Obj -> str(option, "label")?.let { label ->
                    AskOptionView(label = label, description = str(option, "description"))
                }
                else -> null
            }
        }
        out += AskQuestionView(
            text = question,
            hint = str(obj, "hint"),
            id = str(obj, "id"),
            options = options,
        )
    }
    if (out.isEmpty()) {
        val single = verbatimStringArg(args, "question")
            ?: partialStringField(tool.args, "question")
            ?: partialStringField(tool.argsPreview, "question")
        single?.trim()?.takeIf { it.isNotEmpty() }?.let { out += AskQuestionView(text = it) }
    }
    return out
}

/** Scalar text of an ask answer-ish value (string/scalar), trimmed. */
private fun askScalarText(value: JsonValue?): String? = when (value) {
    is JsonValue.Str -> value.value.trim().takeIf { it.isNotEmpty() }
    is JsonValue.Scalar -> value.value.trim().takeIf { it.isNotEmpty() }
    else -> null
}

/** Structured `details.answers[]` in question order: paired with
 *  `details.questions[]` by `id` (unkeyed entries fill in order,
 *  answers with no matching question keep arrival order at the
 *  end); id-less shapes keep arrival order. Shared by
 *  [askAnswersOf] and [askCardText] so both pair identically. */
private fun structuredAskAnswersInOrder(root: JsonValue.Obj?): List<JsonValue> {
    val items = (root?.entries?.get("answers") as? JsonValue.Arr)?.items.orEmpty()
    if (items.isEmpty()) return emptyList()
    val byId = LinkedHashMap<String, JsonValue>()
    val unkeyed = ArrayList<JsonValue>()
    for (item in items) {
        val id = (item as? JsonValue.Obj)?.entries?.get("id")?.let { askScalarText(it) }
        if (id != null) byId[id] = item else unkeyed += item
    }
    if (byId.isEmpty()) return unkeyed
    val questionItems = (root?.entries?.get("questions") as? JsonValue.Arr)?.items.orEmpty()
    val ordered = ArrayList<JsonValue>()
    val knownIds = HashSet<String>()
    var unkeyedIndex = 0
    for (question in questionItems) {
        val questionId = (question as? JsonValue.Obj)?.entries?.get("id")?.let { askScalarText(it) }
        if (questionId != null) knownIds += questionId
        val answer = questionId?.let { byId[it] }
            ?: unkeyed.getOrNull(unkeyedIndex)?.also { unkeyedIndex++ }
            ?: continue
        ordered += answer
    }
    for ((id, answer) in byId) {
        if (id !in knownIds) ordered += answer
    }
    return ordered
}

/** Single read-only ask card text (prototype): per question — text,
 *  hint (quiet line under the question), options marked `✓`/`○`
 *  from the structured answer (neutral `-` while unanswered or on
 *  the raw-output fallback), the localized custom-answer line, and
 *  `→ <answer>` for free-text answers. Never renders the raw
 *  engine output (`User selected: …`), so answers appear exactly
 *  once. Cancelled asks render questions/hints only. */
internal fun askCardText(
    tool: ToolRun,
    questions: List<AskQuestionView>,
    detailsRoot: JsonValue.Obj?,
    customAnswerLabel: (String) -> String = { text -> "✓ Custom answer: $text" },
    outputText: String = tool.output,
): String {
    val cancelled = isAskBodyCancelled(tool)
    if (questions.isEmpty()) {
        if (cancelled) return ""
        return askAnswersOf(tool, customAnswerLabel, detailsRoot)
            .joinToString("\n").ifBlank { outputText }
    }
    val structured = if (cancelled) emptyList() else structuredAskAnswersInOrder(detailsRoot)
    val byId = HashMap<String, JsonValue>()
    for (answer in structured) {
        val id = (answer as? JsonValue.Obj)?.entries?.get("id")?.let { askScalarText(it) }
        if (id != null) byId[id] = answer
    }
    // Raw engine output renders in its own verbatim container; only
    // recognized engine answer prose (`User answers:` / `User selected:`
    // / custom-input lines) may also feed the read-only card. Arbitrary
    // raw output stays verbatim there and leaves the card neutral.
    val trimmedRawOutput = outputText.trimStart()
    val engineAnswerProse =
        trimmedRawOutput.startsWith("User answers:", ignoreCase = true) ||
            trimmedRawOutput.startsWith("User selected:", ignoreCase = true) ||
            trimmedRawOutput.startsWith("User provided custom input:", ignoreCase = true)
    val rawAnswers = if (!cancelled && structured.isEmpty() && (outputText.isBlank() || engineAnswerProse)) {
        askAnswersOf(tool, customAnswerLabel, detailsRoot)
    } else {
        emptyList()
    }
    val lines = ArrayList<String>()
    for ((index, question) in questions.withIndex()) {
        if (index > 0) lines += ""
        lines += question.text
        question.hint?.let { lines += it }
        val answer = if (cancelled) {
            null
        } else {
            question.id?.let { byId[it] } ?: structured.getOrNull(index)
        }
        val answerObj = answer as? JsonValue.Obj
        val selected = (answerObj?.entries?.get("selected_options") as? JsonValue.Arr)
            ?.items?.mapNotNull { askScalarText(it) }.orEmpty()
        val custom = answerObj?.let { askScalarText(it.entries["custom_input"]) }
        val legacy = when (answer) {
            is JsonValue.Obj -> listOf("answer", "text", "value")
                .firstNotNullOfOrNull { key -> askScalarText(answer.entries[key]) }
            else -> askScalarText(answer)
        }
        val rawAnswer = rawAnswers.getOrNull(index)
            ?.replace(ASK_ANSWER_NUMBERING_REGEX, "")?.trim()?.takeIf { it.isNotEmpty() }
        val hasStructuredAnswer = selected.isNotEmpty() || custom != null || legacy != null
        for (option in question.options) {
            val marker = when {
                !hasStructuredAnswer -> "-"
                option.label in selected || option.label == legacy -> "✓"
                else -> "○"
            }
            val description = option.description
            lines += if (description != null) {
                "$marker ${option.label}: $description"
            } else {
                "$marker ${option.label}"
            }
        }
        if (!cancelled) {
            selected.filter { picked -> question.options.none { it.label == picked } }
                .forEach { lines += "✓ $it" }
            if (custom != null) lines += customAnswerLabel(custom)
            if (legacy != null && question.options.none { it.label == legacy }) {
                lines += "→ $legacy"
            }
            if (rawAnswer != null) lines += "→ $rawAnswer"
        }
    }
    return lines.joinToString("\n")
}

/** Numbered ask answers for the expanded second output container.
 *  Primary source is the backend details shape: `details.answers[]`
 *  objects `{id, selected_options[], custom_input?}` paired with
 *  `details.questions[]` by `id` (question order; unanswered
 *  questions drop). Answer text mirrors the engine formatter: ready
 *  options (`selected_options` joined with `, `) first, then a custom
 *  answer rendered via [customAnswerLabel] (`✓ Custom answer: …`
 *  by default) on its own following line when both exist, or as the
 *  whole answer when only the custom input exists (D-UI-10). Id-less
 *  answer entries pair by index with questions; plain string entries
 *  fall back to verbatim lines. Only when no structured details
 *  answers exist does the raw output fallback run (`User answers:`
 *  label and any pre-existing `1.` numbering stripped, so answers
 *  are never duplicated or double-numbered).
 *  Cancelled asks answer nothing. Formatted via [formatAskAnswers]. */
internal fun askAnswersOf(
    tool: ToolRun,
    customAnswerLabel: (String) -> String = { text -> "✓ Custom answer: $text" },
): List<String> = askAnswersOf(tool, customAnswerLabel, parseToolJsonObject(tool.detailsJson))

/** Root-taking overload for [askAnswersOf] (parse-once). */
internal fun askAnswersOf(
    tool: ToolRun,
    customAnswerLabel: (String) -> String,
    detailsRoot: JsonValue.Obj?,
): List<String> {
    if (isAskBodyCancelled(tool)) return emptyList()
    fun scalarText(value: JsonValue?): String? = askScalarText(value)
    fun structuredAnswerText(answer: JsonValue.Obj): String? {
        val custom = scalarText(answer.entries["custom_input"])
        val selected = (answer.entries["selected_options"] as? JsonValue.Arr)?.items
            ?.mapNotNull { scalarText(it) }.orEmpty()
        if (selected.isNotEmpty()) {
            val ready = selected.joinToString(", ")
            return if (custom != null) "$ready\n${customAnswerLabel(custom)}" else ready
        }
        if (custom != null) return customAnswerLabel(custom)
        // Legacy/generic shapes kept as a last structured resort.
        return listOf("answer", "text", "value")
            .firstNotNullOfOrNull { key -> scalarText(answer.entries[key]) }
    }
    val root = detailsRoot
    val structuredAnswers = structuredAskAnswersInOrder(root)
    if (structuredAnswers.isNotEmpty()) {
        val structured = structuredAnswers.mapNotNull { answer ->
            val text = when (answer) {
                is JsonValue.Obj -> structuredAnswerText(answer)
                else -> scalarText(answer)
            }
            text?.takeIf { it.isNotBlank() }
        }
        if (structured.isNotEmpty()) return formatAskAnswers(structured)
    }
    scalarText(root?.entries?.get("answer"))?.let { return formatAskAnswers(listOf(it)) }
    // Raw freeform fallback: strip the label line and any existing
    // `1.`/`1)` numbering so formatAskAnswers never double-numbers.
    // Engine single/multi format (`User selected: a, b` plus an
    // optional `User provided custom input: …` line) is normalized
    // to bare answer text / the localized custom label, so the
    // English leak never reaches the numbered answers either.
    fun stripEnginePrefix(line: String): String {
        val trimmed = line.trim()
        val selectedPrefix = "User selected:"
        val customPrefix = "User provided custom input:"
        return when {
            trimmed.startsWith(selectedPrefix, ignoreCase = true) ->
                trimmed.substring(selectedPrefix.length).trim()
            trimmed.startsWith(customPrefix, ignoreCase = true) ->
                customAnswerLabel(trimmed.substring(customPrefix.length).trim())
            else -> trimmed
        }
    }
    val rawLines = splitVerbatimLines(tool.output.trim())
        .dropWhile { it.isBlank() }
    val bodyLines = if (rawLines.firstOrNull()?.trim()?.startsWith("User answers:", ignoreCase = true) == true) {
        rawLines.drop(1).dropWhile { it.isBlank() }
    } else {
        rawLines
    }
    // A `User provided custom input:` line belongs to the preceding
    // selected-answers line (one answer, two lines).
    val normalizedLines = ArrayList<String>()
    for (line in bodyLines) {
        val trimmed = line.trim()
        val customPrefix = "User provided custom input:"
        if (trimmed.startsWith(customPrefix, ignoreCase = true) &&
            normalizedLines.isNotEmpty() && normalizedLines.last().isNotBlank()
        ) {
            normalizedLines[normalizedLines.lastIndex] =
                normalizedLines.last() + "\n" + stripEnginePrefix(line)
        } else {
            normalizedLines += line
        }
    }
    val paragraphs = ArrayList<String>()
    val current = StringBuilder()
    fun flush() {
        if (current.isNotBlank()) paragraphs += current.toString().trim()
        current.clear()
    }
    for (line in normalizedLines) {
        if (line.isBlank()) flush() else {
            if (current.isNotEmpty()) current.append('\n')
            current.append(stripEnginePrefix(line).replace(ASK_ANSWER_NUMBERING_REGEX, ""))
        }
    }
    flush()
    val answers = if (paragraphs.size > 1) {
        paragraphs
    } else {
        normalizedLines.map { stripEnginePrefix(it).replace(ASK_ANSWER_NUMBERING_REGEX, "") }
    }
    return formatAskAnswers(answers)
}

private val ASK_ANSWER_NUMBERING_REGEX = Regex("""^\s*\d+[.)]\s*""")
