package dev.aragent.core.chatui

/** Card icon facet: mapped to a concrete `ImageVector` only by
 *  [toolIconFor] in ChatToolCards, so this file stays Compose-free. */
internal enum class ToolIconKind { Terminal, Description, Edit, Todo, Search, Code, Chat, Build }

/** Expanded-body branch facet selected by name in ExpandedToolPreview;
 *  data-driven branches (error text, details diff, grep groups) keep
 *  their existing precedence ahead of / around this classification. */
internal enum class ToolBodyKind { Standard, DiffEdit, AstEdit, Read, Todo, Ask }

internal enum class ToolCommandMode { None, Shell, Eval }

internal enum class ToolDigestBucket { None, Read, Grep, SearchContext, Changed, Shell, Eval }

internal enum class ToolFailureTarget { Collapsed, RawArgs, Todo }

/** Classification facets actually consumed by the card header/expanded
 *  preview and the turn digest. Content synthesis in ToolPresentation
 *  keeps its own per-tool `when`s (Slice A migrates classification only). */
internal data class ToolSpec(
    val iconKind: ToolIconKind,
    val bodyKind: ToolBodyKind = ToolBodyKind.Standard,
    val commandMode: ToolCommandMode = ToolCommandMode.None,
    val digestBucket: ToolDigestBucket = ToolDigestBucket.None,
    val failureTarget: ToolFailureTarget = ToolFailureTarget.Collapsed,
    val titleItalic: Boolean = false,
    val blankHeader: Boolean = false,
    val payloadWrap: Boolean = false,
    val payloadMarkdown: Boolean = true,
    val splitInJoiner: Boolean = false,
    val isListBody: Boolean = false,
    val uncappedBody: Boolean = false,
    /** False only where the expanded Target row is name-suppressed
     *  (read/bash/shell/ask/todo); header-segment logic in
     *  [shouldShowExpandedTarget] still decides for eligible tools. */
    val showExpandedTarget: Boolean = true,
    /** True where the card header also shows Value tokens the collapsed
     *  container does not already display (glob/grep/ast_grep/web_fetch
     *  path/url values); false keeps them container-only. */
    val showHeaderValueTokens: Boolean = false,
) {
    /** Digest presentation gate: changed/read/grep always build (running
     *  tools included); every other tool builds only once finished and
     *  only when its failure key comes from the collapsed input
     *  (eval keys on raw args, todo on its structured target). */
    fun needsPresentationForDigest(running: Boolean): Boolean =
        digestBucket == ToolDigestBucket.Changed ||
            digestBucket == ToolDigestBucket.Read ||
            digestBucket == ToolDigestBucket.Grep ||
            (!running && failureTarget == ToolFailureTarget.Collapsed)
}

/** Pure exact-name (lowercased, full name) classification table,
 *  with the shared [toolIdentity] normalization applied first:
 *  xd:// resolution devices (`xd://resolve`/`xd://reject` as name
 *  or as a `write` path arg) dispatch as `write` — or
 *  `apply_patch` when args carry patch/input — while every other
 *  xd:// name keeps its full name and misses every row, taking
 *  [fallback] exactly like any unknown tool. */
internal object ToolRendererRegistry {
    val fallback = ToolSpec(iconKind = ToolIconKind.Build)

    private val shellSpec = ToolSpec(
        iconKind = ToolIconKind.Terminal,
        commandMode = ToolCommandMode.Shell,
        digestBucket = ToolDigestBucket.Shell,
        showExpandedTarget = false,
    )
    private val readSpec = ToolSpec(
        iconKind = ToolIconKind.Description,
        bodyKind = ToolBodyKind.Read,
        digestBucket = ToolDigestBucket.Read,
        showExpandedTarget = false,
    )
    private val editSpec = ToolSpec(
        iconKind = ToolIconKind.Edit,
        bodyKind = ToolBodyKind.DiffEdit,
        digestBucket = ToolDigestBucket.Changed,
    )
    private val writeSpec = ToolSpec(
        iconKind = ToolIconKind.Edit,
        digestBucket = ToolDigestBucket.Changed,
        payloadWrap = true,
    )
    private val astEditSpec = ToolSpec(
        iconKind = ToolIconKind.Edit,
        bodyKind = ToolBodyKind.AstEdit,
        digestBucket = ToolDigestBucket.Changed,
    )
    private val searchListSpec = ToolSpec(
        iconKind = ToolIconKind.Search,
        digestBucket = ToolDigestBucket.SearchContext,
        splitInJoiner = true,
        isListBody = true,
        showHeaderValueTokens = true,
    )
    private val grepSpec = ToolSpec(
        iconKind = ToolIconKind.Search,
        digestBucket = ToolDigestBucket.Grep,
        splitInJoiner = true,
        showHeaderValueTokens = true,
    )
    private val evalSpec = ToolSpec(
        iconKind = ToolIconKind.Code,
        commandMode = ToolCommandMode.Eval,
        digestBucket = ToolDigestBucket.Eval,
        failureTarget = ToolFailureTarget.RawArgs,
    )
    private val todoSpec = ToolSpec(
        iconKind = ToolIconKind.Todo,
        bodyKind = ToolBodyKind.Todo,
        failureTarget = ToolFailureTarget.Todo,
        showExpandedTarget = false,
    )
    private val askSpec = ToolSpec(
        iconKind = ToolIconKind.Chat,
        bodyKind = ToolBodyKind.Ask,
        blankHeader = true,
        payloadMarkdown = false,
        uncappedBody = true,
        showExpandedTarget = false,
    )
    private val webFetchSpec = ToolSpec(
        iconKind = ToolIconKind.Build,
        showHeaderValueTokens = true,
    )
    private val searchSpec = ToolSpec(iconKind = ToolIconKind.Search)
    private val thinkSpec = ToolSpec(
        iconKind = ToolIconKind.Build,
        titleItalic = true,
    )
    private val findSpec = ToolSpec(
        iconKind = ToolIconKind.Build,
        isListBody = true,
    )

    private val specs: Map<String, ToolSpec> = mapOf(
        "bash" to shellSpec,
        "shell" to shellSpec,
        "read" to readSpec,
        "edit" to editSpec,
        "write" to writeSpec,
        "apply_patch" to editSpec,
        "ast_edit" to astEditSpec,
        "ast_grep" to searchListSpec,
        "glob" to searchListSpec,
        "grep" to grepSpec,
        "eval" to evalSpec,
        "todo" to todoSpec,
        "ask" to askSpec,
        "web_search" to searchSpec,
        "web_fetch" to webFetchSpec,
        "think" to thinkSpec,
        "find" to findSpec,
    )

    fun specFor(name: String): ToolSpec = specFor(name, args = null)

    /** Identity-aware lookup: [args] lets a `write` call targeting
     *  an xd:// device (or a device-named call carrying patch
     *  args) resolve to its canonical write/apply_patch spec. */
    fun specFor(name: String, args: Map<String, JsonValue>?): ToolSpec =
        specs[toolIdentity(name, args).canonicalName] ?: fallback

    /** Context-tool names (read/glob/grep family), derived from the
     *  table so the public [CONTEXT_TOOL_NAMES] set cannot drift. */
    val contextToolNames: Set<String> = specs.filterValues { spec ->
        spec.digestBucket == ToolDigestBucket.Read ||
            spec.digestBucket == ToolDigestBucket.Grep ||
            spec.digestBucket == ToolDigestBucket.SearchContext
    }.keys

    fun isContextTool(name: String): Boolean =
        specFor(name).digestBucket.let { bucket ->
            bucket == ToolDigestBucket.Read ||
                bucket == ToolDigestBucket.Grep ||
                bucket == ToolDigestBucket.SearchContext
        }
}
