# Карта зависимостей реализации (minimal agent) — v3, от референсов

Построена 2026-12-22 исходя из трёх референсных графов (приоритет:
OMP TS `~/omp-work/packages/coding-agent/src` → legacy `crates/aragent*`/`pi-agent*`
→ omp2 `~/tmp/omp2-src`, точечно `omp2-blyzer`), затем спроецирована на
минимальный стек (`crates/aragent-engine`, `crates/aragent-android`,
`android/agent-app`, `router-android`). Каждое ребро референсов — с якорем.
Правило пользователя: переиспользование с переносом на Rust; заимствования
помечать `path:line`; нет реализации — спрашивать.

## 1. Граф omp2 (Cargo-зависимости workspace-крейтов)

Нотация `A → B` = A зависит от B.

**Sessions-конвейер:** `journal → ar, core` (`crates/journal/Cargo.toml:15-16`) →
`dom → core, journal, vocab` (`crates/dom/Cargo.toml:13-15`) →
`session → core, dom, journal, observability, proto, tool`
(`crates/session/Cargo.toml:18-23`). Journal = content-addressed blob storage
(`pub mod blob`, `crates/journal/src/lib.rs:7`); session-fold: «live writes
committed to journal before the exact appended entry is folded, replay uses
that same fold» (`crates/session/src/lib.rs:3-6`).

**Context:** отдельного крейта нет — модуль `crates/agent/src/lib.rs:5`
(`pub mod context`), проекция — в session (`project_thread*`,
`compaction_frames`, `crates/session/src/lib.rs`). Blyzer `omp-context` —
gateway-лист без рёбер к session/journal, не доказательство fold-семантики.
**Вывод:** Context (fold) строго после Sessions; в omp2 — внутри agent-ядра.

**Providers:** `con → core` (`crates/con/Cargo.toml:17`) →
`catalog → con, core` (`crates/catalog/Cargo.toml:15-16`) →
`ai → audio, core, catalog, con, oauth, proto, secrets`
(`crates/ai/Cargo.toml:44-70`, omp-зависимости не optional; фичи только
внешние: local-embedding/stt/tts/realtime).

**Tools — два яруса:** контракты `tool → core, catalog, ai, proto`
(`crates/tool/Cargo.toml:20-24`) — то есть контракты инструментов ждут
Providers; исполнители: `walker → ∅`, `ast → walker, core`, `edit → ast,
walker, core`, `shell-builtins → shell, tool, walker`,
`tools → ast, ar, con, core, env, edit, memory, proto, py, shell-builtins,
shell, tool, walker` (`crates/tools/Cargo.toml`). Цепочка
walker → ast → edit → tools обязательна.

**Settings:** механизм `con → core` — ранний лист; композиция — поздняя:
`driver` агрегирует почти всё (`crates/driver/Cargo.toml:9,40-49+`),
`omp-app` включает `omp-driver/local` и `omp-ai/local`.

**Attachments:** `journal.blob → ar`; вход в сессию — `AttachmentInput`
(ре-экспорт `crates/session/src/lib.rs`). После journal/ar и после session.

**Subagents:** отдельного крейта нет; `agent → core, catalog, journal, con,
dom, vocab, session, ai, tool, proto, scribe`
(`crates/agent/Cargo.toml`); directors/subagents — модули agent-ядра.

**Memory:** `memory → core` (+optional fastembed) — лист, можно рано;
потребитель — `tools`.

**Extensions:** `ext → core` только (конфиг/lockfile/trust, рантайма нет);
потребление сверху (`envd → ext`, `driver → ext`, `app → ext`,
`agent::extensions`).

**Export:** `serve → session, catalog, ai, journal, proto, tool`;
`sdk` — узкий фасад (agent+session+dom+core, остальное dev-deps).

**Compaction:** `snapcompact → ∅` (чистый bitmap-рендерер, fontdue/png);
семантика кадров — в session-проекции. Рендерер параллелен; поведение — после session.

**MCP/LSP:** крейтов нет ни в omp2-src, ни в blyzer — Cargo-доказательства
зависимостей не существует; только host-окружение (envd/tools/ext).

## 2. Граф OMP TS + legacy (импорты и Cargo)

| Ребро | OMP TS | Legacy |
|---|---|---|
| Session → blobs, compaction-типы | `session-manager.ts:23-24` BlobStore, CompactionMethod | omp2-аналогично journal.blob |
| Session → Context | `buildSessionContext` (session-manager.ts:35), fork `:1483` | `DurableSession::create` → store.create_session одной транзакцией (durable_session.rs:860, session_store.rs:3693) |
| Context → Discovery | `system-prompt.ts:24-25` loadCapability/expandAtImports, `:451` loadProjectContextFiles | runtime собирает system+append prompt (runtime.rs:7828) |
| Context → Settings | `system-prompt.ts:23` Personality/SkillsSettings | — |
| Tools → Session | `tools/index.ts:28-33` SessionManager/ArtifactManager/ClientBridge | builtin_tools с общим SnapshotStore/PendingStore (tools/mod.rs:4819) |
| Tools → Extensions/MCP/LSP | `tools/index.ts:14-23` PreparedExtension, LspTool, MCPManager | registry.register(mcp_tool) (runtime.rs:6319) |
| Tools → AST/Walker | ast-grep/ast-edit + natives | pi-agent → pi-ast, pi-walker, pi-iso, pi-vcs, pi-shell, rmcp; pi-builtins → pi-walker; pi-iso → pi-vcs → pi-sys |
| Tools → Settings | `tools/index.ts:9` Settings | lsp/debug gated `*.enabled` (runtime.rs:88) |
| Providers → Catalog | `model-registry.ts:18-26` pi-catalog buildModel/readModelCache | каталог в aragent; direct-providers фичей pi-agent |
| Providers → AI-ядро | `packages/ai/src/providers/*`, dialect/, registry/ | omp2: ai → catalog+con+oauth+secrets |
| Settings → почти всё | `settings.ts:434` class + глобальный Proxy `:2907`; потребители tools/memory/task | config.yml/models.yml in-tree parser (aragent/Cargo.toml:20) |
| Attachments → Providers/Settings/Snapcompact | `blob-broker/service.ts:12-15,28` | runtime InspectImageTool + VisionModelCaller (runtime.rs:20) |
| Subagents → Session/SDK | `task/persisted-revive.ts:10` createAgentSession | Supervisor клонирует родительский ToolRegistry (supervisor.rs:526) |
| Subagents → Providers | `task/executor.ts:15,25` ModelRegistry/resolver | TaskTool: catalog + model_factory (tools/task.rs:48,60) |
| Subagents → VCS-изоляция | `task/worktree.ts:5-8` natives/vcs | pi-agent → pi-iso → pi-vcs → pi-sys |
| Subagents → MCP/Extensions | `persisted-revive.ts:6-7` MCPManager, initializeExtensions | — |
| Memory → Settings (выбор бэкенда) | `resolveMemoryBackend(settings)` (resolve.ts:19) | трейт MemoryToolBackend в pi-agent, хост в aragent (runtime.rs:2203) |
| MCP → Extensions/Session/Config | `mcp/manager.ts:12-14` CustomTool, AuthStorage, resolveConfigValue | rmcp в pi-agent; connect_to_server_with_auth (runtime.rs:7556) |
| Extensions → Session/Tools/Discovery | `types.ts:66-68`, `wrapper.ts:22`, `loader.ts:24` | хуки внутри pi-agent (hooks.rs), без слоя |
| Export → Session/Blobs | `export/html/index.ts:6-8` SessionEntry/loadEntries | export_session_zip (aragent/Cargo.toml zip) |
| Compaction → Session (readonly!) | `entries.ts:149` ReadonlySessionManager | Compactor — чистый `&[Message]→Vec<Message>` (compaction.rs:688) |
| Compaction → Providers (TS) / запрещено (legacy) | TS импортирует провайдеров в compaction.ts:25-34 | legacy: Handoff/Remote/Snapcompact хост-класса, ядро не исполняет (compaction.rs:39-42) |
| Compaction → Tokenizer | `pruning.ts:6`, `shake.ts:15` Tokenizer | legacy tokenizer.rs (utok-BPE по семейству), пороги compaction.rs:151 |

**Точки сборки:** OMP TS — god-object `sdk.ts` createAgentSession (4256 строк);
legacy — `runtime.rs` aragent (PiAgentRunner поверх самодостаточного pi-agent);
omp2 — наоборот: узкий SDK-фасад, всё собирает `omp-app`/`driver`.

**Подтверждения тремя референсами:** (1) compaction не владеет сессией
(readonly-интерфейс/чистая функция/лист-рендерер); (2) tools>ast>walker ярусами;
(3) subagents→VCS-изоляция отдельным нижним слоем; (4) memory за трейтом;
(5) providers отделены каталогом.
**Противоречия:** точка сборки (монолит TS vs узкий фасад omp2 vs хост-монтаж legacy);
compaction↔providers жёстче в TS, запрещена в legacy-ядре; extensions рантайм
есть только в TS; MCP/LSP граница ядро/хост разная везде.

## 3. Проекция на минимальный стек (что из этого следует)

Существующие рёбра минимального кода (подтверждены ранее ScoutDependencies):
новый EventKind ⇒ единый fold (`ports.rs` apply_history_event после C1) +
5 мест тула на каждый инструмент + Kotlin else-ветки; `ModelInfo{id}` режет
`context_length/supports_images`; `Message` text-only; `Workspace` только
text-методы; `Shell::exec` одноразовый; один активный актор; один shell.

| Порядок | Секция минимального агента | Требует (из референсов + минимального кода) |
|---|---|---|
| 0 | Платформа (готова) | ядро → journal/store → порты; omp2-цепочка journal→dom→session у нас свёрнута в JSONL store+fold |
| 1 | **Sessions** (готова) | store scan/append; omp2: session после journal+dom |
| 2 | **C1 единый fold** (готова, review clean) | — фундамент для любого нового EventKind |
| 3 | **Tools срез 1** glob/grep/todo/think/ast_grep | FileSearch-порт (walker-лист omp2/legacy); ast_grep после pi-ast гейта размера; todo-think без портов |
| 4 | **Context assembly** discovery+normalization | C1 + system-сборка; clamp/inject «как в OMP» (принято) |
| 5 | **P Models metadata** (router parse полей) | CPA `/v1/models`; разблокирует trigger по окну + supports_images |
| 6 | **Settings** экран + plugin key injection | Kotlin-only (sealed store + Os.setenv по legacy-паттерну); применимость без рестарта = ActorCommand (отдельно) |
| 7 | **Attachments** протокол+picker | journal-blob семантика omp2 (у нас файлы в workspace); после — inspect_image (+P capability) |
| 8 | **Compaction** | C1 fold + trigger (usage допустим без P/tokenizer) + summary-модель; snapcompact-рендерер параллелен как лист |
| 9 | **Tools срез 2** web_search/ask/ast_edit/eval | сетевой порт+хост-конфиг; AskChannel+UI; pending store |
| 10 | **Rew in-place** → checkpoint/rewind | truncate-примитив SessionLog (fork-rewind доступен уже сейчас) |
| 11 | **Subagents** | мульти-акторность + изоляция shell/worktree (OMP task/worktree, legacy pi-iso→pi-vcs) — самый дорогой узел |
| 12 | **Memory** как секция | трейт-бэкенд (все три референса сходятся); файлы-память не требует ничего |
| 13 | **MCP/LSP** | порт долгоживущего процесса; прямого omp2-графа нет |
| 14 | **Extensions** (in-app) | реестр tools + AskChannel-подобный канал; omp2 даёт только ext-конфиг (core-лист) |

**Ложные рёбра (независимы):** todo v1 (восстановление из tool.result);
compaction-trigger по usage; plugin key injection (Kotlin-only);
fork-rewind вместо in-place; Export (VM-сериализация снапшота);
memory-файлами; per-turn model (уже в журнале).

## Жёсткие запреты порядка

- Не добавлять EventKind до единого fold + Kotlin else-веток (C1 готов — ограничение снято для Rust, Kotlin-часть помнить).
- Не делать compaction до C1 + trigger; fork×compaction: fold обязан воспроизводить compaction в форке.
- Не делать inspect_image до Attachments + P capability.
- Не делать in-place rewind tools до truncate (fork-rewind — сейчас).
- Не делать subagents до мульти-акторности и изоляции shell.
- Не делать ast_edit до ast_grep + pending store.
- Approvals policy tiers — не делаем вовсе (yolo default).
