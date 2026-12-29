package dev.aragent.core.chatui

import androidx.compose.runtime.Immutable

/** Stable same-target key for a finished todo call: `op` (+`phase`) and
 *  the targeted task/item texts from its args (singular `task`/`item`,
 *  `items`/`list`/`tasks` entries, string or content-bearing objects).
 *  Todo's collapsed header input is blank by design, so digest failure
 *  matching cannot reuse it; texts are whitespace-collapsed and bounded
 *  so retries of the same operation match while different tasks do not.
 *  Falls back to the bounded raw args when nothing structured parses. */
internal fun todoFailureTarget(tool: ToolRun): String {
    val args = parseToolArgs(tool.args)
    fun bounded(raw: String?): String? =
        raw?.replace(WHITESPACE_RUN_REGEX, " ")?.trim()?.take(120)?.takeIf { it.isNotEmpty() }
    val op = bounded(
        verbatimStringArg(args, "op")
            ?: partialStringField(tool.args, "op")
            ?: partialStringField(tool.argsPreview, "op"),
    )
    val phase = bounded(verbatimStringArg(args, "phase"))
    val texts = ArrayList<String>()
    fun collect(value: JsonValue?) {
        when (value) {
            is JsonValue.Str -> bounded(value.value)?.let { texts += it }
            is JsonValue.Arr -> value.items.forEach { collect(it) }
            is JsonValue.Obj -> {
                val direct = listOf("content", "item")
                    .firstNotNullOfOrNull { key -> (value.entries[key] as? JsonValue.Str)?.value }
                if (direct != null) {
                    bounded(direct)?.let { texts += it }
                } else {
                    collect(value.entries["items"])
                    collect(value.entries["list"])
                    collect(value.entries["tasks"])
                }
            }
            else -> Unit
        }
    }
    bounded(verbatimStringArg(args, "task") ?: partialStringField(tool.args, "task"))
        ?.let { texts += it }
    bounded(verbatimStringArg(args, "item"))?.let { texts += it }
    collect(args?.get("items"))
    collect(args?.get("list"))
    collect(args?.get("tasks"))
    val parts = listOfNotNull(op?.let { "op:$it" }, phase?.let { "phase:$it" }) + texts
    val target = parts.joinToString("|").take(240)
    return target.ifEmpty { tool.args.trim().take(200) }
}


private data class TodoTaskView(val content: String, val status: String, val blocker: String?)
private data class TodoPhaseView(val name: String, val tasks: List<TodoTaskView>)

private val TODO_TRAILING_STATUS_REGEX =
    Regex("""\s*\[(completed|in_progress|pending|blocked)\]\s*(\([^)]*\))?\s*$""")
private val TODO_TRAILING_PAREN_REGEX =
    Regex("""\s*\((in progress|pending|blocked[^)]*|dropped)\)\s*$""")
private val TODO_BLOCKED_PAREN_NOTE_REGEX = Regex("""\s*\(blocked:\s*([^)]+)\)\s*$""")
private val TODO_BLOCKED_BRACKET_NOTE_REGEX = Regex("""\s*\[blocked\]\s*\(([^)]+)\)\s*$""")
private val TODO_STATUS_TAG_REGEX = Regex("""\s*\[(completed|in_progress|pending|blocked)\]""")
private val ROMAN_ITEM_PREFIX_REGEX = Regex("""^[IVXLCDM]+\.\s""")
/** Header of the raw-engine `Remaining items (7):` summary section. */
private val TODO_REMAINING_ITEMS_HEADER_REGEX = Regex("""^\s*Remaining items(\s*\(\d+\))?\s*:.*$""")

/** [text] without the `Remaining items …:` section that precedes the
 *  phase list in raw engine todo output: its item rows duplicate the
 *  phase rows below, so counting/rendering both sets double-counts
 *  every remaining task. The section runs from its header until the
 *  first blank or non-item line (a progress/phase header). Used when
 *  `details.phases` is absent (see [todoCountsOf]). */
internal fun withoutTodoRemainingItemsSection(text: String): String {
    if (text.isEmpty()) return text
    val kept = ArrayList<String>()
    var inRemaining = false
    var droppedAny = false
    for (line in splitVerbatimLines(text)) {
        if (TODO_REMAINING_ITEMS_HEADER_REGEX.matches(line)) {
            inRemaining = true
            droppedAny = true
            continue
        }
        if (inRemaining) {
            val trimmed = line.trim()
            val isItemRow = trimmed.isNotEmpty() && (
                todoLineState(line, emptySet()) != TodoLineState.Normal ||
                    trimmed.startsWith("- ") || trimmed.startsWith("-\t") ||
                    trimmed.startsWith("├─") || trimmed.startsWith("└─")
                )
            if (isItemRow) {
                droppedAny = true
                continue
            }
            inRemaining = false
        }
        kept += line
    }
    return if (droppedAny) kept.joinToString("\n") else text
}

/** Whole-line patterns of todo rows that only repeat progress
 *  counters (`Overall: 1/8 done…`, `Active phase 1/2 … (1/8)`,
 *  `Remaining items (7):`, a bare `Todo 1/8` / `1/8` line). The
 *  pinned todo bar already shows progress, so the expanded body
 *  hides these rows; item rows (prefixed task lines) never match. */
private val TODO_PROGRESS_ONLY_LINE_REGEXES = listOf(
    Regex("""^\s*Overall:\s*\d+/\d+\b.*$"""),
    Regex("""^\s*Active phase\s+\d+/\d+\b.*$"""),
    TODO_REMAINING_ITEMS_HEADER_REGEX,
    Regex("""^\s*(Todo\s+)?\d+/\d+(\s+(done|completed))?\.?\s*$""", RegexOption.IGNORE_CASE),
)

/** [text] without progress-only todo rows (see
 *  [TODO_PROGRESS_ONLY_LINE_REGEXES]) and without the duplicate
 *  `Remaining items` section rows (see
 *  [withoutTodoRemainingItemsSection]); unchanged when none match. */
internal fun withoutTodoProgressOnlyLines(text: String): String {
    if (text.isEmpty()) return text
    val source = withoutTodoRemainingItemsSection(text)
    val kept = ArrayList<String>()
    var droppedAny = source != text
    for (line in splitVerbatimLines(source)) {
        if (TODO_PROGRESS_ONLY_LINE_REGEXES.any { it.matches(line) }) {
            droppedAny = true
        } else {
            kept += line
        }
    }
    return if (droppedAny) kept.joinToString("\n") else text
}

/** State of one todo expanded-body line (see [todoLineState]). */
internal enum class TodoLineState { DoneBefore, DoneJustNow, InProgress, Pending, Normal }

/** Normalized todo title used for before/just-now comparison. */
internal fun normalizeTodoTitle(raw: String): String =
    raw.replace(WHITESPACE_RUN_REGEX, " ").trim().lowercase()

/** Extractable task title from a todo body [line]: tree branch, status
 *  glyph, checkbox, bracket status, phase/blocker/dropped suffixes are
 *  stripped; "" for non-item lines. */
internal fun todoLineTitle(line: String): String {
    var text = line.trim()
    if (text.startsWith("├─") || text.startsWith("└─")) {
        text = text.drop(2).trim()
        val glyph = text.firstOrNull()
        if (glyph != null && glyph in "✓●!—○") text = text.drop(1).trim()
    }
    val checkboxMatch = TODO_CHECKBOX_REGEX.find(text)
    if (checkboxMatch != null) {
        text = text.substring(checkboxMatch.range.last + 1).trim()
    } else if (text.startsWith("- ")) {
        text = text.drop(2).trim()
    }
    text = text.replace(TODO_TRAILING_STATUS_REGEX, "")
    text = text.replace(TODO_TRAILING_PAREN_REGEX, "")
    text = text.substringBefore(" — ").trim()
    return text
}

/** Whether [line] is a todo error line (`error: ...`, from details). */
internal fun isTodoErrorLine(line: String): Boolean =
    line.trim().startsWith("error:", ignoreCase = true)

private fun todoCompletedGlyph(line: String): Boolean {
    val trimmed = line.trim()
    if (trimmed.startsWith("├─") || trimmed.startsWith("└─")) {
        val glyph = trimmed.drop(2).trim().firstOrNull() ?: return false
        return glyph == '✓' || glyph == '—'
    }
    return false
}

/** Classify a todo expanded-body [line] against [beforeDoneTitles]
 *  (normalized titles already done before this call; see
 *  [ToolPresentation.todoBeforeDoneTitles]): completed-before renders
 *  dimmed, completed-just-now renders success+strikethrough, in-progress
 *  (●/! glyphs, `[in_progress]`/`[blocked]`, `(in progress)` tags) renders
 *  normal, pending (○, unchecked, `[pending]`) renders dimmed, and
 *  everything else (phase headers, error lines) is [TodoLineState.Normal]
 *  — callers keep error-color precedence for error lines. Covers
 *  structured lines (`├─ ✓ done`, `└─ ○ open`) and raw engine lines
 *  (`- [X] done`, `- [ ] open (in progress)`, `(dropped)` counts done). */
internal fun todoLineState(line: String, beforeDoneTitles: Set<String>): TodoLineState {
    if (isTodoErrorLine(line)) return TodoLineState.Normal
    val trimmed = line.trim()
    val dropped = trimmed.contains("(dropped)")
    val completed = todoCompletedGlyph(trimmed) || dropped ||
        trimmed.contains("[completed]") ||
        (TODO_CHECKBOX_REGEX.find(trimmed)?.groupValues?.get(1)?.equals("x", ignoreCase = true) == true)
    if (completed) {
        val title = normalizeTodoTitle(todoLineTitle(trimmed))
        return if (title.isNotEmpty() && title in beforeDoneTitles) {
            TodoLineState.DoneBefore
        } else {
            TodoLineState.DoneJustNow
        }
    }
    if (trimmed.startsWith("├─") || trimmed.startsWith("└─")) {
        val glyph = trimmed.drop(2).trim().firstOrNull()
        return when (glyph) {
            '●', '!' -> TodoLineState.InProgress
            '○' -> TodoLineState.Pending
            else -> TodoLineState.Normal
        }
    }
    if (trimmed.contains("[in_progress]") || trimmed.contains("[blocked]") ||
        trimmed.contains("(in progress)") || TODO_BLOCKED_REGEX.containsMatchIn(trimmed)
    ) {
        return TodoLineState.InProgress
    }
    if (TODO_CHECKBOX_REGEX.find(trimmed) != null || trimmed.contains("[pending]")) {
        return TodoLineState.Pending
    }
    return TodoLineState.Normal
}

/** `(blocked:` / `(blocked)` marker, shared by [todoLineState] and
 *  [todoIconStatus] so both classify blocked rows identically. */
private val TODO_BLOCKED_REGEX = Regex("""\(blocked[:)]""")


private val TODO_CHECKBOX_REGEX = Regex("""-\s*\[([ Xx])\]""")

/** Strip per-line leading whitespace from a todo body so item lines align
 *  with the left edge of other tools' bodies (raw engine lines carry
 *  2–4 leading spaces; structured lines carry none). */
internal fun dedentTodoLines(text: String): String {
    if (text.isEmpty()) return text
    val lines = splitVerbatimLines(text)
    return if (lines.any { it.startsWith(" ") || it.startsWith("\t") }) {
        lines.joinToString("\n") { it.trimStart() }
    } else {
        text
    }
}

/** Todo counts: [active] mirrors [inProgress] only (blocked is NOT
 *  active), [done] = completed + abandoned + skipped,
 *  [inProgress] = current in-progress tasks, [blocked] = blocked
 *  tasks (exposed separately for the header and the body counter),
 *  [upcoming] = pending (and, for now, any future `failed` status),
 *  [total] = every counted task. Future split: `skipped` already
 *  folds into [done]; a dedicated `failed` field is future work. */
@Immutable
internal data class TodoCounts(
    val active: Int,
    val upcoming: Int,
    val done: Int,
    val inProgress: Int = 0,
    val blocked: Int = 0,
    val total: Int = 0,
)

/** Header progress `done/total` (done = completed + abandoned/skipped
 *  + just-completed; in-progress and blocked count only in the
 *  denominator, matching the status-row counter). Null when nothing
 *  is countable. Pure (unit-tested). */
internal fun todoHeaderProgress(counts: TodoCounts?): String? {
    val total = counts?.total ?: 0
    if (counts == null || total <= 0) return null
    return "${counts.done}/$total"
}

/** Blocked header segment (`N blocked`), only when blocked > 0. */
internal fun todoBlockedLabel(counts: TodoCounts?): String? =
    counts?.blocked?.takeIf { it > 0 }?.let { "$it blocked" }

/** [TodoCounts] for the todo body counter line: `details.phases`
 *  statuses when countable, else body-line states via [todoLineState]
 *  over ONE source only — the `Remaining items` summary section rows
 *  are ignored (they duplicate the phase rows below). Blocked rows
 *  split out of in-progress via [todoIconStatus] in the body path.
 *  Null when nothing is countable. */
internal fun todoCountsOf(
    detailsJson: String,
    bodyText: String,
    beforeDoneTitles: Set<String>,
): TodoCounts? = todoCountsOf(parseToolJsonObject(detailsJson), bodyText, beforeDoneTitles)

/** Root-taking overload for [todoCountsOf] (parse-once). */
internal fun todoCountsOf(
    root: JsonValue.Obj?,
    bodyText: String,
    beforeDoneTitles: Set<String>,
): TodoCounts? {
    if (root != null) {
        val phases = (root.entries["phases"] as? JsonValue.Arr)?.items
        if (phases != null) {
            var inProgress = 0
            var blocked = 0
            var upcoming = 0
            var done = 0
            var total = 0
            for (phaseValue in phases) {
                val phase = phaseValue as? JsonValue.Obj ?: continue
                val tasks = (phase.entries["tasks"] as? JsonValue.Arr)?.items.orEmpty()
                for (taskValue in tasks) {
                    val task = taskValue as? JsonValue.Obj ?: continue
                    (task.entries["content"] as? JsonValue.Str)?.value?.takeIf { it.isNotBlank() } ?: continue
                    total++
                    when ((task.entries["status"] as? JsonValue.Str)?.value) {
                        "completed", "abandoned", "skipped" -> done++
                        "in_progress" -> inProgress++
                        "blocked" -> blocked++
                        else -> upcoming++
                    }
                }
            }
            if (total > 0) {
                return TodoCounts(
                    active = inProgress,
                    upcoming = upcoming,
                    done = done,
                    inProgress = inProgress,
                    blocked = blocked,
                    total = total,
                )
            }
        }
    }
    var inProgress = 0
    var blocked = 0
    var upcoming = 0
    var done = 0
    var total = 0
    for (line in splitVerbatimLines(withoutTodoRemainingItemsSection(bodyText))) {
        val state = todoLineState(line, beforeDoneTitles)
        when (state) {
            TodoLineState.InProgress -> {
                total++
                if (todoIconStatus(line, state) == "blocked") blocked++ else inProgress++
            }
            TodoLineState.Pending -> { upcoming++; total++ }
            TodoLineState.DoneBefore, TodoLineState.DoneJustNow -> { done++; total++ }
            TodoLineState.Normal -> Unit
        }
    }
    return if (total > 0) {
        TodoCounts(
            active = inProgress,
            upcoming = upcoming,
            done = done,
            inProgress = inProgress,
            blocked = blocked,
            total = total,
        )
    } else {
        null
    }
}

/** Todo body line with tree glyphs (`├─`/`└─`), a leading checkbox
 *  (`[ ]`/`[x]`), a leading state glyph and any textual status
 *  marker (`[in_progress]`, `(in progress)`, …) removed: the body
 *  renders [TodoStatusIcon] per row (icons only), so status words
 *  would duplicate it. A blocked note survives as `— <note>`.
 *  Roman phase numbers and the remaining text stay verbatim. */
internal fun todoDisplayLine(line: String): String {
    var text = line.trim()
    val hadTreePrefix = text.startsWith("├─") || text.startsWith("└─")
    if (hadTreePrefix) text = text.drop(2).trim()
    // Markdown fallback lines carry a "- "/"* " bullet before the
    // checkbox ("- [X] …") — drop it or the raw marker duplicates
    // the status icon.
    if (text.startsWith("- ") || text.startsWith("* ")) text = text.drop(2).trimStart()
    text = when {
        text.startsWith("[ ]") -> text.drop(3)
        text.startsWith("[x]") || text.startsWith("[X]") -> text.drop(3)
        else -> text
    }.trimStart()
    val glyphs = if (hadTreePrefix) "●○■□☑☒✓✔!—" else "●○■□☑☒✓✔—"
    val first = text.firstOrNull()
    if (first != null && first in glyphs) text = text.drop(1).trimStart()
    TODO_BLOCKED_BRACKET_NOTE_REGEX.replace(text) { " — ${it.groupValues[1].trim()}" }.let { text = it }
    TODO_BLOCKED_PAREN_NOTE_REGEX.replace(text) { " — ${it.groupValues[1].trim()}" }.let { text = it }
    text = text.replace(TODO_TRAILING_STATUS_REGEX, "")
    text = text.replace(TODO_TRAILING_PAREN_REGEX, "")
    return text.replace(TODO_STATUS_TAG_REGEX, "").trim()
}

/** [todoDisplayLine] with a leading workspace root stripped (boundary
 *  only, via [withoutWorkspaceRoot]); blank results render as a space. */
internal fun todoDisplayText(line: String, workspaceRoot: String): String =
    todoDisplayLine(line).withoutWorkspaceRoot(workspaceRoot).ifEmpty { " " }

/** Icon status for a todo body row, or null for phase-header rows
 *  (rendered as plain text without a checkbox). Blocked/abandoned
 *  tree glyphs (`!`/`—`) outrank the generic in-progress mapping —
 *  [todoLineState] classifies `!` as InProgress, which would
 *  otherwise render a neutral checked box for a blocked task. */
internal fun todoIconStatus(line: String, state: TodoLineState): String? {
    if (isTodoErrorLine(line)) return "blocked"
    val trimmed = line.trim()
    val body = if (trimmed.startsWith("├─") || trimmed.startsWith("└─")) {
        trimmed.drop(2).trim()
    } else {
        trimmed
    }
    return when {
        body.firstOrNull() == '—' -> "abandoned"
        state == TodoLineState.DoneBefore || state == TodoLineState.DoneJustNow -> "completed"
        body.firstOrNull() == '!' -> "blocked"
        body.contains("[blocked]") || TODO_BLOCKED_REGEX.containsMatchIn(body) -> "blocked"
        state == TodoLineState.InProgress -> "in_progress"
        state == TodoLineState.Pending -> "pending"
        else -> null
    }
}

/** Indent depth of a todo body line: task rows (tree-prefixed or
 *  state-bearing) sit one level under their phase header; phase/error
 *  lines sit at the left edge. */
internal fun todoLineDepth(line: String, beforeDoneTitles: Set<String> = emptySet()): Int {
    val trimmed = line.trim()
    if (trimmed.startsWith("├─") || trimmed.startsWith("└─")) return 1
    if (ROMAN_ITEM_PREFIX_REGEX.containsMatchIn(trimmed)) return 0
    if (isTodoErrorLine(trimmed)) return 0
    return when (todoLineState(line, beforeDoneTitles)) {
        TodoLineState.Normal -> 0
        else -> 1
    }
}

/** Titles completed by THIS todo call: engine `details.completedTasks`
 *  contents, plus the `task`/`item` target of a `done` op — but only
 *  when neither `completedTasks` nor a `phases` snapshot is present.
 *  A `phases` array is an authoritative post-state snapshot: just-now
 *  derives solely from `completedTasks` transitions (engines omit the
 *  key when the transition list is empty, e.g. re-done of an already
 *  completed task), so the args target must not fall back in. */
private fun todoJustCompletedTitles(
    tool: ToolRun,
    args: Map<String, JsonValue>?,
    detailsRoot: JsonValue.Obj?,
): Set<String> {
    val titles = HashSet<String>()
    var hasCompletedTasks = false
    var hasPhases = false
    if (detailsRoot != null) {
        val root = detailsRoot
        hasPhases = root.entries["phases"] is JsonValue.Arr
        val completedTasks = root.entries["completedTasks"] as? JsonValue.Arr
        if (completedTasks != null) {
            hasCompletedTasks = true
            completedTasks.items.forEach { entry ->
                val obj = entry as? JsonValue.Obj ?: return@forEach
                (obj.entries["content"] as? JsonValue.Str)?.value?.let { titles += normalizeTodoTitle(it) }
            }
        }
    }
    val op = verbatimStringArg(args, "op") ?: partialStringField(tool.args, "op")
    if (!hasCompletedTasks && !hasPhases && op.equals("done", ignoreCase = true)) {
        verbatimStringArg(args, "task", "item")?.let { titles += normalizeTodoTitle(it) }
    }
    return titles
}

/** Normalized titles that were already completed before this todo call:
 *  completed titles visible in the post-state body minus the titles
 *  this call completed (see [todoJustCompletedTitles]). */
internal fun computeTodoBeforeDoneTitles(
    tool: ToolRun,
    args: Map<String, JsonValue>?,
    bodyText: String,
): Set<String> = computeTodoBeforeDoneTitles(
    tool, args, bodyText, parseToolJsonObject(tool.detailsJson),
)

/** Root-taking overload for [computeTodoBeforeDoneTitles]
 *  (parse-once). */
internal fun computeTodoBeforeDoneTitles(
    tool: ToolRun,
    args: Map<String, JsonValue>?,
    bodyText: String,
    detailsRoot: JsonValue.Obj?,
): Set<String> {
    val justNow = todoJustCompletedTitles(tool, args, detailsRoot)
    val completed = HashSet<String>()
    for (line in splitVerbatimLines(bodyText)) {
        val state = todoLineState(line, emptySet())
        if (state == TodoLineState.DoneJustNow) {
            normalizeTodoTitle(todoLineTitle(line)).takeIf { it.isNotEmpty() }?.let { completed += it }
        }
    }
    return completed - justNow
}

/**
 * Expanded todo: ONLY the target edit zone of this call fully expanded —
 * every phase header (`IX. Name`, counter suffix omitted — the
 * pinned bar shows progress) always shows; under a phase, only
 * changed items show; unaffected leaf items are hidden.
 *
 * Derivation (prior list state is not carried on [ToolRun], so the zone is
 * derived from this call's args + the post-state in `details.phases`):
 * engine `details.completedTasks` (phase+content transitions, todo.rs:789)
 * plus args targets — init: every `list`/`items` entry (all new);
 * append: `items`; start/done/block/unblock/rm/drop: `task` (and its
 * `phase`); plus post-state active items (`in_progress`/`blocked`, which
 * covers engine auto-start normalization after done/block/rm).
 */
internal fun todoExpandedText(
    root: JsonValue.Obj?,
    args: Map<String, JsonValue>?,
    rawArgs: String,
): String? {
    if (root == null) return structuredTodoText(root)
    val phaseValues = (root.entries["phases"] as? JsonValue.Arr)?.items ?: return structuredTodoText(root)
    val phases = phaseValues.mapNotNull { phaseValue ->
        val phase = phaseValue as? JsonValue.Obj ?: return@mapNotNull null
        val name = (phase.entries["name"] as? JsonValue.Str)?.value.orEmpty()
        val tasks = ((phase.entries["tasks"] as? JsonValue.Arr)?.items.orEmpty()).mapNotNull { taskValue ->
            val task = taskValue as? JsonValue.Obj ?: return@mapNotNull null
            val content = (task.entries["content"] as? JsonValue.Str)?.value?.takeIf { it.isNotBlank() } ?: return@mapNotNull null
            TodoTaskView(
                content = content,
                status = (task.entries["status"] as? JsonValue.Str)?.value ?: "pending",
                blocker = (task.entries["blocker"] as? JsonValue.Str)?.value?.takeIf { it.isNotBlank() },
            )
        }
        TodoPhaseView(name, tasks)
    }
    val parsedArgs = args ?: parseToolArgs(rawArgs)
    val changedContents = HashSet<String>()
    val changedPhases = HashSet<String>()
    (root.entries["completedTasks"] as? JsonValue.Arr)?.items?.forEach { entry ->
        val obj = entry as? JsonValue.Obj ?: return@forEach
        (obj.entries["content"] as? JsonValue.Str)?.value?.let { changedContents += it }
        (obj.entries["phase"] as? JsonValue.Str)?.value?.let { changedPhases += it }
    }
    val op = (root.entries["op"] as? JsonValue.Str)?.value?.trim()
        ?: parsedArgs?.let { verbatimStringArg(it, "op")?.trim() }
    val argPhase = parsedArgs?.let { verbatimStringArg(it, "phase")?.trim()?.takeIf { p -> p.isNotEmpty() } }
    when (op) {
        "init" -> {
            ((parsedArgs?.get("list") as? JsonValue.Arr)?.items.orEmpty()).forEach { entry ->
                val obj = entry as? JsonValue.Obj ?: return@forEach
                (obj.entries["phase"] as? JsonValue.Str)?.value?.let { changedPhases += it }
                ((obj.entries["items"] as? JsonValue.Arr)?.items.orEmpty()).forEach { item ->
                    (item as? JsonValue.Str)?.value?.let { changedContents += it }
                }
            }
            ((parsedArgs?.get("items") as? JsonValue.Arr)?.items.orEmpty()).forEach { item ->
                (item as? JsonValue.Str)?.value?.let { changedContents += it }
            }
            argPhase?.let { changedPhases += it }
        }
        "append" -> {
            ((parsedArgs?.get("items") as? JsonValue.Arr)?.items.orEmpty()).forEach { item ->
                (item as? JsonValue.Str)?.value?.let { changedContents += it }
            }
            argPhase?.let { changedPhases += it }
        }
        "start", "done", "block", "unblock", "rm", "drop" -> {
            parsedArgs?.let { verbatimStringArg(it, "task") }?.let { changedContents += it }
            argPhase?.let { changedPhases += it }
        }
        else -> Unit
    }
    phases.forEach { phase ->
        phase.tasks.forEach { task ->
            if (task.status == "in_progress" || task.status == "blocked") {
                changedContents += task.content
                changedPhases += phase.name
            }
        }
    }
    val errorText = (root.entries["error"] as? JsonValue.Str)?.value?.takeIf { it.isNotBlank() }
    val lines = ArrayList<String>()
    if (errorText != null) lines += "error: $errorText"
    phases.forEachIndexed { phaseIndex, phase ->
        if (phase.name.isNotBlank()) {
            lines += "${romanPhaseLabel(phaseIndex + 1)}. ${phase.name}"
        }
        val shown = phase.tasks.filter { it.content in changedContents }
        shown.forEachIndexed { taskIndex, task ->
            val glyph = when (task.status) {
                "completed" -> "✓"
                "in_progress" -> "●"
                "blocked" -> "!"
                "abandoned" -> "—"
                else -> "○"
            }
            val branch = if (taskIndex < shown.lastIndex) "├─" else "└─"
            lines += if (task.blocker != null) "$branch $glyph ${task.content} — ${task.blocker}" else "$branch $glyph ${task.content}"
        }
    }
    return lines.takeIf { it.isNotEmpty() }?.joinToString("\n")
}

/** Aggregate header progress `done/total` across `details.phases`
 *  tasks (done = completed/abandoned/skipped; in-progress and blocked
 *  in the denominator only — same formula as [todoHeaderProgress],
 *  so the header and the status row agree); null when nothing
 *  countable. */
internal fun todoProgressLabel(root: JsonValue.Obj?): String? =
    todoHeaderProgress(todoCountsOf(root, bodyText = "", beforeDoneTitles = emptySet()))

/** Structured todo lines from `details.phases` (phase headers +
 *  status glyphs; progress counters omitted, see
 *  [withoutTodoProgressOnlyLines]), or null when details are
 *  absent/unparseable (caller falls back to the raw output text). */
private fun structuredTodoText(root: JsonValue.Obj?): String? {
    if (root == null) return null
    val phases = (root.entries["phases"] as? JsonValue.Arr)?.items ?: return null
    val errorText = (root.entries["error"] as? JsonValue.Str)?.value?.takeIf { it.isNotBlank() }
    val lines = ArrayList<String>()
    if (errorText != null) lines += "error: $errorText"
    for ((phaseIndex, phaseValue) in phases.withIndex()) {
        val phase = phaseValue as? JsonValue.Obj ?: continue
        val name = (phase.entries["name"] as? JsonValue.Str)?.value.orEmpty()
        val tasks = (phase.entries["tasks"] as? JsonValue.Arr)?.items.orEmpty()
        val validTasks = tasks.mapNotNull { taskValue ->
            val task = taskValue as? JsonValue.Obj ?: return@mapNotNull null
            val content = (task.entries["content"] as? JsonValue.Str)?.value
                ?.takeIf { it.isNotBlank() } ?: return@mapNotNull null
            Triple(task, content, (task.entries["status"] as? JsonValue.Str)?.value ?: "pending")
        }
        if (name.isNotBlank()) {
            lines += "${romanPhaseLabel(phaseIndex + 1)}. $name"
        }
        for ((taskIndex, valid) in validTasks.withIndex()) {
            val (task, content, status) = valid
            val glyph = when (status) {
                "completed" -> "✓"
                "in_progress" -> "●"
                "blocked" -> "!"
                "abandoned" -> "—"
                else -> "○"
            }
            val blocker = (task.entries["blocker"] as? JsonValue.Str)?.value
                ?.takeIf { it.isNotBlank() }
            val branch = if (taskIndex < validTasks.lastIndex) "├─" else "└─"
            lines += if (blocker != null) "$branch $glyph $content — $blocker" else "$branch $glyph $content"
        }
    }
    return lines.takeIf { it.isNotEmpty() }?.joinToString("\n")
}
