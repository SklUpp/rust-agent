# Карта зависимостей реализации (minimal agent) — v4, полное покрытие референсов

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

## 4. Полное покрытие omp2 (46 крейтов, по блокам)

Якоря: `crates/<x>/Cargo.toml` (description :9, зависимости — секции `[dependencies]`).

| Блок | Крейты | Зависимости внутри блока / наружу |
|---|---|---|
| Фундамент | `core` (лист), `vocab → core`, `macros → vocab`, `con → core` (control plane) | всё стоит на core |
| Сессия | `journal → ar, core`; `dom → core, journal, vocab`; `session → core, dom, journal, observability, proto, tool`; `scribe → core, dom` (prompt-шаблоны) | journal — CAS blob + SSE журнал |
| Агент | `agent → core, catalog, journal, con, dom, vocab, session, ai, tool, proto, scribe`; `tool → core, catalog, ai, proto`; `memory → core`; `snapcompact → ∅` | agent — journal-first loop + directors (subagents внутри) |
| Инференс | `catalog → con, core`; `oauth → core`; `ai → audio, core, catalog, con, oauth, proto, secrets`; `audio → core` | провайдеры строго над catalog+con |
| Исполнение | `walker → ∅`; `ast → walker, core`; `edit → ast, walker, core`; `vcs → ∅` (gix+jj); `shell → core, macros, proto`; `shell-builtins → core, shell, tool, walker`; `py → core, env, tool, scribe`; `env → ar, core, proto`; `tools → ast, ar, con, core, env, edit, memory, proto, py, shell-builtins, shell, tool, macros, walker`; `ar → core` (архивы) | tools — вершина исполнения |
| Платформа | `secrets → core` (+cache dev), `cache → core` (rusqlite), `observability → core, secrets, proto, tool`, `sandbox → core` (landlock/seccomp), `desktop → ∅` (автоматизация), `ext → core` | листья над core |
| Транспорт | `proto → core` (+opt tonic), `http → ∅`, `rpc → core, proto`, `serve → core, session, catalog, ai, journal, proto, tool`, `collab → core, proto`, `sdk → agent, core, dom, session` | фасад sdk узкий |
| UI | `tui → core, macros, snapcompact, vocab`; `gui → core, tui`; `webview → core`; `chat → agent, con, core, dom, ai, journal, proto, session, tui, tool, tools, audio, vcs, walker` | chat — проекция поверх session DOM |
| Сборка | `envd` (демон среды, ~30 зависимостей почти на всё), `driver` (композиция+discovery+settings), `app` (бинарник omp, тянет всё), `e2e` (acceptance) | вершина графа |

Несводимое ядро omp2 (18 из 46): `core, vocab, con, catalog, ai, journal, dom,
session, agent, tool, walker, ast, edit, shell, shell-builtins, tools, driver, app`.
Классификация при вырезании минимального агента: Платформа (envd/env/sandbox/py/ext/
cache/secrets/observability/memory/ar/vcs/audio/desktop → прямые вызовы ОС/локальное
состояние), UI (tui/gui/webview/chat → Android Compose UI), Транспорт (proto/rpc/serve/
collab/http/oauth → in-process; sdk — обязательный фасад на границе).
Blyzer-суперсет добавляет: `adw, billing, ci, exec-*, forge-*, grep, kb, minimizer,
review, ssh, storage` и др. — те же блоки, новых рёбер в ядро не вносит (кроме exec/forge
как части envd-окружения).

## 5. Полное покрытие OMP TS (17 пакетов + coding-agent)

Пакеты `~/omp-work/packages/`: `agent, ai, browser-relay, catalog, coding-agent,
collab-web, hashline, metaharness, mnemopi, natives, omptype, snapcompact, stats,
tui, typescript-edit-benchmark, utils, wire`. Отдельного hyperspawn нет (task/launch/eval внутри coding-agent).

| Блок | Где | Зависит от | Минимальный агент |
|---|---|---|---|
| hashline (patch-язык) | `packages/hashline` | pluggable FS/IO | частично (edit; язык — при замене edit) |
| omptype / wire / utils | `packages/{omptype,wire,utils}` | инфраструктура | нет (TS-специфика) |
| natives (N-API мост: pdf/audio/webrtc/grep/clipboard/image/highlight/pty/shell) | `packages/natives` | нативный аддон | частично (legacy pi-shell/vcs) |
| collab-web + collab/live | `packages/collab-web`, `src/collab/*`, `src/live/*` | wire, crypto | нет — никогда (вне scope) |
| browser-relay (Chrome extension) | `packages/browser-relay` | coding-agent cli | нет |
| stats (observability-дашборд) | `packages/stats` | pi-ai, pi-catalog, pi-utils | нет (позже как Settings-вкладка?) |
| metaharness + typescript-edit-benchmark | `packages/metaharness` | почти весь стек | нет (бенчмарки) |
| tui пакет | `packages/tui` (differential rendering) | natives, utils | нет (Android UI вместо) |
| blob-broker (демон, provider-files, uploaders) | `src/blob-broker/*` | провайдеры файлов, snapcompact | частично (Attachments-клиент) |
| ssh (connection-manager, sshfs, file-transfer) | `src/ssh/*` | — | нет |
| advisor (второй модельный контур + watchdog) | `src/advisor/*` | ai/catalog | нет |
| async jobs | `src/async/*` | session | частично (tracking ходов есть) |
| auto-thinking classifier + tiny aux-модели | `src/auto-thinking/*`, `src/tiny/*` | ai | нет |
| autolearn / autoresearch / cleanse / commit-генерация | `src/{autolearn,autoresearch,cleanse,commit}/*` | git, ai, tools | нет |
| compress-протокол | `src/compress/*` | ai | = Compaction (смежно) |
| capability-слой (rules/slash-context/system-prompt) | `src/capability/*` | discovery, config | частично (Context/Settings) |
| CLI-каркас (args, auth, bench, commands, slash) | `src/cli/*`, `src/commands/*`, `src/slash-commands/*` | все подсистемы | частично (entrypoint) |
| cursor-bridge + DAP | `src/cursor*.ts`, `src/dap/*` | LSP/tooling | нет |
| debug/телеметрия (profiler, raw-sse, OTLP) | `src/debug/*`, `src/telemetry-export*` | ai transport | нет (logcat частично есть) |
| discovery импортов чужих агентов | `src/discovery/{claude,codex,cline,agents-md,...}` | config, capability | нет (AGENTS.md — только свой подмножество в C2) |
| eval-ядра js/py/jl/rb + agent-bridge | `src/eval/*` | subprocess worker | нет сейчас (eval-тул — срез 2, одно ядро) |
| web (kagi/scrapers/search) + Exa MCP | `src/web/*`, `src/exa/*` | сеть, ai | частично (web_search срез 2) |
| goals / plan-mode / vibe | `src/goals/*`, `src/plan-mode/*`, `src/vibe/*` | session | частично (todo среза 1 — сосед) |
| hindsight/mnemopi/memories бэкенды | `src/hindsight/*`, `src/mnemopi/*`, `src/memory-backend/*` | SQLite/embeddings | нет (Memory секция позже) |
| if-bench | `src/if-bench/*` | ai | нет |
| internal-urls (agent://, git://, proc://...) | `src/internal-urls/*` | session, git, github | нет |
| irc / jsonrpc framing / launch / registry / subprocess | `src/{irc,jsonrpc,launch,registry,subprocess}/*` | task | нет (spawn — внутри Subagents) |
| secrets-обфускация + security (auth/cloud/preflight/provenance...) | `src/secrets/*`, `src/security/*` | config, git | частично (редaкция в логах есть) |
| speech STT/TTS (sherpa, workers) | `src/stt/*`, `src/tts/*` | natives audio | нет |
| workspace-tree, markit (конвертеры док.), prompts/ | `src/workspace-tree.ts`, `src/markit/*`, `src/prompts/*` | natives | частично (prompts — system prompt движка) |

## 6. Полное покрытие legacy (Rust + Android)

| Блок | Где | Зависит от | Минимальный аналог |
|---|---|---|---|
| pi-builtins (~110 утилит + POSIX builtins поверх push Host) | `crates/pi-builtins` (brush-builtins fork) | brush-core/parser | частично (shell есть, каталога нет) |
| pi-shell (persistent brush, minimizer вывода, policy) | `crates/pi-shell` | pi-builtins, brush, pi-sys | частично (PiShellAdapter уже в минимальном стеке) |
| brush-core vendor (POSIX/bash ядро 0.5.0) | `crates/vendor/brush-core` | — | частично (под pi-shell) |
| pi-grep-pattern (regex→PCRE2→literal fallback) | `crates/pi-grep-pattern` | grep-matcher/pcre2/regex | нет (намеренно: прямой regex) |
| pi-vcs (gix), pi-iso (изоляция), pi-sys, rmcp vendor | `crates/pi-{vcs,iso,sys}`, `crates/vendor/rmcp` | pi-sys цепочка | нет (VCS/iso — при Subagents/Export) |
| aragent app-слой (runtime 13.8k строк, RPC, durable session, catalog, MCP-монтаж, memory backend) | `crates/aragent/src/*` | pi-agent, pi-ast, pi-walker, pi-grep-pattern | частично (wire RPC — наш протокол из того же корня) |
| Android legacy модули: `:app` (NavHost/deep links/settings sheet), `:feature:chat` (timeline/composer), `:feature:projects` (SAF-индекс), `:feature:sessions` (экспорт/фильтр), `:feature:router`+`:core:router-ui` (URL-guard, лог-санитайзер), `:core:data` (RPC-модели, session-tree, SAF workspace, keystore), `:core:native` (JNI, foreground service) | `android/settings.gradle.kts:31-51` | Rust через JNI | частично: agent-app+chat-ui+router-ui переехали в минимальный стек; projects/SAF и app-NavHost — нет |

## 7. Классификация блоков для минимального агента

- **Сейчас/следующий порядок:** Sessions ✓, C1 ✓, Tools срез 1 (идёт), Context assembly, Models metadata, Settings, Attachments, Compaction.
- **Позже отдельными секциями:** Tools срезы 2+ (web_search/ask/ast_edit/eval), Rewind in-place, Subagents, Memory, MCP/LSP, Extensions (in-app), Export, VCS (pi-vcs/gix — при Subagents/Export), pi-builtins каталог как shell-расширение.
- **Платформа вместо крейтов:** sandbox (Android app-private + bash policy уже дают confinement), secrets-редакция (частично в логах), cache (store sidecar-кэш — свой паттерн).
- **Никогда/вне scope минимального агента:** collab/live+collab-web, browser-relay, ssh, advisor, autolearn/autoresearch/cleanse, commit-генерация, if-bench, metaharness/stats-дашборд, speech STT/TTS/tiny, tui/gui/webview/desktop UI-стеки omp2, internal-urls, discovery чужих агентов (кроме AGENTS.md подмножества), security cloud/preflight.
