---
title: "Worklog: слоистая архитектура Android-агента"
kind: status
status: active
date: 2026-12-21
updated: 2026-12-21
domain: core
---

# Worklog проектирования слоистой архитектуры

Статус: **draft verified**. Итоговый проект —
[`docs/architecture/native-android-agent-architecture.md`](../architecture/native-android-agent-architecture.md);
добавлен в индекс документации, проверен `check-docs.py` (64 docs). Открытые вопросы перечислены
в §12.5 проекта.

## Зафиксированные входы (2026-12-21)

- Поставка: **только Flavor B** — `dev.aragent.app`, `arm64-v8a`, `minSdk 26`, `targetSdk 28`, sideload/F-Droid, без Google Play; `extractNativeLibs/useLegacyPackaging=true`; ядро не завязывать на `targetSdk`.
- Исполнение: `compat`-tier — bundled CLI из app-private допустим; JNI/in-process/встроенные CPython/QuickJS/WASM; системный shell/toybox; все ELF/zip 16 KB aligned.
- Топология: отдельный процесс `:server` (app-server + `AgentForegroundService` `specialUse`), отдельный процесс `:router`; UI — тонкий Binder/NDJSON клиент; same-UID не считать security boundary.
- Сессии: канонический **JSONL event log на сессию** + rebuildable SQLite index; один writer на сессию (flock); ULID ID; `kind=user|worker` и `parent_session_id`; компакция событием; идемпотентное удаление.
- Workspace: app-private `filesDir` + SAF import/export; без прямого POSIX-обещания для SAF.
- Провайдеры: сейчас **router-only** (`RouterProvider`, loopback ephemeral + token); архитектурный задел — catalog / preset / wire adapter / resolver / auth / service как в OMP; расширение позже без изменения UI/app-server.
- Расширения: **гибрид** — project-supplied только isolated/remote; user-installed same-UID только явно доверенные; hooks off в v1; plugins только APK-bundled/signed + isolatedProcess; `deny > ask > allow`, deny приоритетен; fail-closed в фоне.
- Привилегии: Shizuku/root/Termux — только opt-in break-glass; никогда не обязательны.

## Дерево веток проектирования

- [x] L0 — Host/Android/process lifecycle, IPC, сервисы, сеть
- [x] L1 — Session/Event store + index + ownership/recovery
- [x] L2 — Runtime/control loop/context/budgets/subagents
- [x] L3 — Tools/workspace/isolation/policy
- [x] L4 — Providers/catalog/wire/resolver/transport
- [x] L5 — Extensions (MCP/LSP/hooks/skills/plugins) + security/secrets/trust
- [x] L6 — Protocols/frontends (app-server/Binder/CLI/ACP/UI)
- [x] L7 — Cross-cutting: observability, testing, packaging/CI
- [x] Синтез дерева композиции, контрактов и инвариантов
- [x] Проверка docs lint / ревью

## Журнал

- 2026-12-21: Репозиторий и нормативные границы изучены. Подтверждено: текущий код `feat/android-apk` на `b12017b`; существующие C4-документы 2026-12-21 — снимок текущей реализации, не целевой проект. Запущены параллельные ветви исследования: Android host/process, Android storage/security, runtime/protocols, оригинальный TypeScript OMP, isolation/extensions.
- 2026-12-21: Изучены оригинальные TypeScript OMP (`~/omp-work/packages/{agent,ai,catalog,coding-agent,wire}` и `docs/session.md`, `session-tree-plan.md`, `compaction.md`, `rpc.md`, `approval-mode.md`, `extension-loading.md`, `skills.md`, `hooks.md`, `blob-artifact-architecture.md`, `secrets.md`, `providers.md`, `models.md`). Ключевые подтверждённые паттерны TS-оригинала: JSONL-журнал с `id/parentId` и `leafId` как runtime-указателем; compaction/branch_summary как first-class entries; content-addressed blob store + session artifacts; catalog данных vs wire/stream adapters vs auth storage; единый RPC NDJSON с v1/v2 frame semantics; tool approval tiers `read/write/exec`, tool policy + user policy + safety override; extensions/hooks как TS-модули (нельзя копировать модель доверия на Android без изоляции). Текущие Rust CLI/runtime и `android/` зафиксированы как migration baseline. Ожидаются 5 scout-отчётов по веткам.
- 2026-12-21: Получены отчёты ScoutRuntimeProtocols, ScoutOmpTsOriginal, ScoutExtensionsSecurity. Подтверждено для дизайна: canonical JSONL + rebuildable SQLite index (Codex rollout pattern); `seq` с 1, `event_id`, writer lease/fencing, replay cursor, `UnknownOutcome`; ACP v2 `session/resume` с `replayFrom`; MCP Streamable HTTP/OAuth 2.1; TS OMP `catalog`/`ai`/`agent`/`coding-agent` границы и швы (`StreamFn`, `AgentTool`, `SessionStorage`); tool-scoped abort; hooks/extensions — host-policy до загрузки; в Android нельзя доверять project-local JS/TS-расширениям и same-UID процессам. Остаются ScoutAndroidHost и ScoutIsolation, затем синтез и запись итогового документа.
- 2026-12-21: Получены ScoutAndroidHost и ScoutIsolation. Учтены: FGS `specialUse`/target-gated ограничения/Doze/phantom killer/Binder FD/переподключение; W^X и legacy exec `targetSdk 28`; граница `isolatedProcess` и same-UID; сегментация доступа SAF; проверка проб; TS OMP vs omp2. Оригинальный TypeScript OMP разобран глубже (catalog/session-tree/compaction/trust gaps).
- 2026-12-21: Написан `docs/architecture/native-android-agent-architecture.md` (L0–L4, дерево веток, JSONL+index формат, порты, runtime/context/subagents, tools/policy/workspace/изоляция, providers/router, extensions/security, protocols/ACP, Android hosts/probes, migration/testing, open questions, источники). Обновлён `docs/README.md`; `python3 .github/scripts/check-docs.py` → `docs lint OK: 64 docs`.
- 2026-12-21: Уточнена слоистая модель по первичным источникам и скиллам: L0–L4 — рабочая шкала проекта, не канонические пять слоёв; L1 — порты границы ядра, не бизнес-слой; L3 разделён на L3a driving и L3b driven адаптеры; L4 разделён на composition roots/hosts и Android UI/presentation (`:app`, `:feature:*`, `:core:ui`). Добавлено соответствие Clean Architecture/Cockburn/Android Guide (UI + optional Domain + Data, UDF, SSOT, UDF state holders, module dependency rules, constructor DI/manual composition), обновлены дерево проекта, mermaid и таблицы модулей. `docs/` явно вне архитектурных слоёв. Проверка: `python3 .github/scripts/check-docs.py` → `docs lint OK: 64 docs`.
- 2026-12-21: Проверены остальные аспекты дизайна. Исправлены/уточнены:
  - L1: удалён `WorkspaceCoordinator` из портов (остался L2 application service; уточнены snapshot/merge/lease);
  - tool ordering: `tool.started` — durable intent до policy/approval; отказ policy/approval получает terminal `tool.failed` (`PolicyDenied`/`ApprovalDenied`) без executor; dead-process между started и terminal — incomplete без auto-retry;
  - fork provenance: скопированные события получают новые `event_id`/`session_id`/`seq`, provenance на исходные; пользовательский fork может иметь `parent_session_id` — фильтр по `kind=user`, не по parent; worker-удаление только через родителя/GC;
  - ошибки: единая taxonomy §6.2 (`ContentFilter` добавлен; `SessionBusy→Conflict`; `Router/Provider/PrivilegeUnavailable→Unavailable` с details; §8/§10 согласованы);
  - MCP: обновлено на спецификацию 2026-07-28 (stateless/stateful Streamable HTTP, `Mcp-Session-Id`/`Last-Event-ID`, `MCP-Protocol-Version`, HTTPS/Origin, CIMD вместо DCR, MRTR `InputRequiredResult`, sampling deprecated; input requests off в v1); источники обновлены;
  - ACP v2: `replayFrom` включителен, внутренний `after_seq` эксклюзивен — адаптер явно переводит курсор;
  - Android: `ACCESS_LOCAL_NETWORK` только target 37+ (target 28 loopback не требует LAN-permission; LAN — later opt-in); Android 17 per-app memory limits (pre-QPR2 `REASON_OTHER`+`MemoryLimiter:...`, QPR2 `REASON_MEMORY_LIMITER`=17) и Keystore quota (50k target 37+/200k ≤36), отражено в probe; тестовая матрица обновлена. Проверены первичные ссылки (Android/AOSP/MCP/ACP); docs lint повторно выполнен. Пересобрать/запустить APK не требовалось — только документация.
- 2026-12-21: Дополнительно уточнено по официальным страницам: MCP 2026-07-28 `MCP-Protocol-Version` обязателен в POST; MRTR (`InputRequiredResult`) заменяет server-initiated requests, sampling deprecated (SEP-2577); Android 17 QPR2 (API 37.2) вводит `REASON_MEMORY_LIMITER`, до него — `REASON_OTHER` с `MemoryLimiter` в description; Keystore quota подтверждена (50 000 target 37+, 200 000 ≤36). Внесено в §9.2, §11.2, §11.4, §12.3, §12.6; lint повторяется.
- 2026-12-21: Спроектирован минимальный вертикальный срез `aragent-engine` с роутером: `docs/architecture/minimal-agent-router.md`. Зафиксированы: отдельный workspace для агентного ядра, адаптеров, JNI и CLI, отдельный Android-проект, старые `crates/aragent`/`pi-agent`/`aragent-jni`/`android/` остаются в дереве без подключения; JSONL-журнал на сессию + sidecar lock + `SessionWriter` внутри actor; five event types; tools `read`/`write`/`edit`/`bash`; D04/D50 policy; loopback router OpenAI-compatible SSE без retry/fallback; JSON command/event protocol; v0 UI `ChatScreen`; предусмотрены простое упрощение процесса (`:app` + `:router`, перенос `:server` позже) и расширяемые швы. Проверка `python3 .github/scripts/check-docs.py` — см. итог.
- 2026-12-21: По требованию «минимум движений/вырезаний, старое не удалять, а не подключать» план уточнён: вместо отдельного workspace и отдельного Android-проекта —
  - новые члены существующего Cargo workspace: `crates/aragent-engine` (L0–L2 + типы протокола) и `crates/aragent-android` (L3 адаптеры + JNI, `libaragent_android.so`);
  - новый модуль `android/agent-app` (`dev.aragent.agent`) в существующем `android/` проекте: переиспользует Gradle-wrapper/version catalog/`:core:ui`, копирует минимальные router-классы (оригиналы не перемещаются), не зависит от `:core:native`/`:app`/`:feature:*`; `libaragent_android.so` + `librouter.so` кладутся CI в `jniLibs`;
  - существующие изменяемые файлы только `Cargo.toml`, `Cargo.lock`, `android/settings.gradle.kts`, `.github/workflows/android-apk.yml` (+ docs); старые крейты/модули не удаляются и не подключаются;
  - добавлен `docs/architecture/minimal-agent-router-implementation.md` с файлами, протоколом, JNI, UI, тестами, CI и открытыми решениями; обновлены `minimal-agent-router.md` и `docs/README.md`.
- 2026-12-21: Углублено точечное переиспользование существующего кода и UI (решения пользователя):
  - shell заменён на `PiShellAdapter` поверх workspace-крейта `pi-shell` (persistent brush-shell, timeout/cancel, bounded tail 256 KiB); policy объединяет `ToolPolicy` и `pi_shell::policy::BashPolicy`;
  - TLS-клиент и OpenAI SSE-парсер/аккумулятор адаптированы из `pi-agent` локальными модулями `aragent-android/src/router/{tls,sse}.rs` с сохранением loopback/redaction/лимитов; atomic-write и bounded-read helpers адаптированы в `workspace.rs`;
  - презентационный чат вынесен из `feature:chat` в `:core:chat-ui` (`ChatMessage`/`ToolRun`/`ChatTimelineItem`, карточки, `ModelPickerSheet`, `ChatComposerCore`) и переиспользован legacy-чатом и `agent-app`; legacy `AppNavHost` обновляет импорты;
  - панель авторизации провайдеров вынесена из `feature:router` в `:core:router-ui` (`RouterScreen`, `RouterUiState`, `RouterStatusParser`, `RouterUrlGuard`, строки) и переиспользована `agent-app` по кнопке Providers; management secret берётся из Keystore только для заголовка загрузки loopback `/management.html`, внешние OAuth-ссылки — в системный браузер; `AndroidAgentRuntime` проксирует `routerStatus`/`startRouter`/`stopRouter`, ViewModel ведёт `RouterUiState` с портом 8299;
  - добавлены регрессионные тесты на symlink/bounded read, отмену до первого shell-вызова, policy Deny/BashPolicy, approval race, SSE redaction/неизвестные кадры; Rust-файлы отформатированы, `cargo metadata --locked --no-deps` и `check-docs.py` проходят; тяжёлая сборка/тесты остаются на CI.
- 2026-12-21: После независимого review provider-auth панели исправлены гонки:
  - refresh статуса роутера вынесен в отдельный job с токеном и поколением; start/stop/open/close отменяют refresh и увеличивают поколение, ошибка refresh не сбрасывает `busy`, успешный stop — только при коде 0 (иначе `STOP_FAILED`);
  - копия `RouterClient` после `unbind()` односторонне закрывается и не делает auto-rebind; `AndroidAgentRuntime` проверяет аренду клиента/`routerLifecycle` до и после Keystore-конфига и IPC, исключая запуск/перепривязку после `close()`;
  - зафиксированы уровни кода (A стабильные контракты/порты/типы, B переиспользуемые механизмы и адаптеры, C часто редактируемая policy/UI/engine логика) и правило типизированных границ `C → B → A` в обоих архитектурных документах; `check-docs.py` и `git diff --check` проходят.
- 2026-12-21: Принят стандартный нейминг для нового контура (legacy не трогаем): `crates/mini-agent` → `crates/aragent-engine`, `crates/mini-agent-jni` → `crates/aragent-android` (`libaragent_android.so`), `android/mini-app` / `:mini-app` → `android/agent-app` / `:agent-app`, package/applicationId `dev.aragent.agent`, классы `AgentChatScreen`/`AgentChatViewModel`/`AgentRuntime`/`AndroidAgentRuntime`/`AgentService`/`AgentNative`/`RouterConfig`/`RouterCredentials`, AIDL `IAgentService`; CI-джобы `agent-engine-tests` и `agent-apk`. Зафиксированы архитектурные решения: JSONL-канон + пересобираемый SQLite-индекс остаётся; для v0 принята доверенная same-UID модель shell с `write/edit/bash=Ask` и fail-closed в фоне (sandbox/broker — следующий слой); workspace пока только app-private (`<filesDir>/agent/...`), shared-storage/SAF — позже.
- 2026-12-21: Новый контур вынесен в долгоживущую ветку `agent/main` с отдельным CI `.github/workflows/agent-ci.yml` (agent-engine-tests, router-android, android-unit-tests только для agent-app/core:router-ui/core:ui, agent-apk с needs на все три; docs-lint добавлен для ветки). Legacy-файлы и legacy-джобы остаются в `feat/android-apk`; в `agent/main` они не удаляются, чтобы не усложнять переиспользование, и их workflow не запускается по триггеру ветки.
- 2026-12-21: CI оптимизирован после проверки GitHub Docs (dependency caching, artifacts, concurrency), Gradle docs (`setup-gradle@v6`) и release notes: actions обновлены до Node 24 majors, `agent-native` вынесена в параллельную джобу, NDK r27c кэшируется через `actions/cache@v6` по tool-cache пути (встроенный `setup-ndk local-cache` не используется из-за открытого бага симлинков #547), дублирующий `prepare-cpa.sh` объединён, APK/lib артефакты получили retention/compression, `docs-lint` получил path-фильтр; локально YAML проверен, следующий CI подтвердит сборку.
- 2026-12-21: Добавлена matrix-джоба `agent-cli` в `agent-ci.yml` для сборки `arag` CLI под Linux x86_64 и Android arm64 (`--profile ci`, NDK r27c, 16 KB alignment) с артефактами `arag-*` (sha256 + COMMIT_SHA, 14 дней); `agent-apk` от неё не зависит, CI rerun `50806799926` стал зелёным. Исправлен provider empty response в `router.rs`/`router/sse.rs`: non-stream JSON (включая ошибки/tool calls), content-type sniff с сохранением prefix, нормализация content/reasoning/refusal, сборка tool calls без/с index, повторными/разрезанными id/name и interleaved index, диагностика пустых ответов (finish_reason/reasoning/refusal/length), bounded redaction body. UI чата сжат: компактный top bar с overflow-меню, однострочный composer, свёрнутые tool cards с Args/Changes/Content/Code/Output preview и copy, метрики сообщений под toggle; обновлены implementation docs.
