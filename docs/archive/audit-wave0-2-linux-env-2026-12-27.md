---
title: "Аудит rust-agent: Волны 0–1, Wave 2 / Linux Env, CPA и OMP-перенос (2026-12-27)"
kind: archive
status: superseded
date: 2026-12-27
updated: 2026-12-29
superseded_by: "docs/status/unified-continuation-plan.md"
archived_reason: "аудит волн 0-2 закрыт; forward-план — unified-план"
domain: cross-platform
---

# Аудит rust-agent: Волны 0–1, Wave 2 / Linux Env, CPA и OMP-перенос
> Импортировано 2026-12-27 из `~/tmp/rust-agent-audit-wave0-1-wave2-linux-env-2026-12-27.md` (read-only аудит по HEAD `bd8e259ec6`).


Аудит выполнен read-only по HEAD `bd8e259ec6` (рабочее дерево не менялось; push/CI для него не запускался). Последний запушенный коммит — `55ae12ff61`. Ниже — сводка по фактическому коду.

---

## 1. Дельта `76021cbe..HEAD` и статус Волн 0–1

**Диффа:** 34 коммита, 94 файла, `+5673 / −4243` (`git diff --stat 76021cbe..HEAD`). Основные зоны изменений: `router.rs` (653 строки), `ChatToolCards.kt` (593), `web_search.rs` (553), `ToolPresentation.kt` (551), `eval_kernel/runners/runner.py` (469), `eval_kernel/kernel.rs` (457), `prelude_core.py` (425), `BlockContainers.kt` (325), `approval.rs` (301), `eval_kernel/port.rs` (288). Ключевые коммиты: `91c5ea88` (Rust-critical), `215dc73f` (Q4 pure Python), `7d3dea37`/`21f03444` (Android/chrome), `820e74e0` (DuckDuckGo, Q3 gate, store fast paths), `55d79ff2` (single-card Ask, parse-once details), `b32f07d7` (BlockStack removal), `f62def23` (turn_loop without per-step clone), `bd8e259e` (RU router-ui, normalized font weights, docs sync).

### Фактический статус чек-листа по коду

| Пункт | Статус | Доказательство |
|---|---|---|
| CI: `android-unit-tests` в `agent-apk.needs`, `-p pi-ast` в nextest | **DONE** | `.github/workflows/android-apk.yml:57-61`, `:804`, `:882` |
| `web_search.rs`: DuckDuckGo fallback | **DONE** | `crates/aragent-android/src/web_search.rs:37`, `:173-186`, `:237-294`; fallback не для auth/timeout/rate-limit |
| LF-нормализация `diff.rs`/`edit.rs` | **DONE** | `crates/aragent-engine/src/diff.rs:273`; `tools/edit.rs:90-95`, тесты `:581-590` |
| `args.rs#ensure_only_keys` + `ports.rs` limit | **DONE** | `args.rs:367-368` (+ тест `:337`), `ports.rs:716` |
| `policy.rs#KNOWN_TOOLS` / `thiserror` | **DONE** | `policy.rs:57`, `Cargo.toml` без `thiserror` |
| `AskQuestion.hint` + DTO | **DONE** | `domain.rs:513`, `tools/ask.rs:192,249`, `ProtocolDtos.kt:208`, тест `ask.rs:338-359` |
| Approval/Ask при `onStop` и `PendingGate` | **DONE** | `approval.rs:32-38,84-110,158+`, `ask.rs:114+`, тесты фонового удержания |
| `eval_kernel`: session-mode default, магики | **DONE** | `eval_kernel/port.rs:7-59`, `runner.py` без магии, `policy.rs` без `DENIED_EVAL_MAGICS` |
| `store/meta.rs`, `blob.rs`, `journal.rs` | **DONE с замечанием** | `meta.rs:102-105` без `sync_all`; `journal.rs:236,282-293` fast-path + `spawn_blocking`; `gc_unreferenced` сохраняет 60s grace и trash-защиту (`blob.rs:135-191`) — буквально не упрощён |
| `turn_loop.rs` без клонирования `Vec<Message>` | **DONE** | `turn_loop.rs:342-347` (`Arc::clone(&self.history_messages)`); `engine.rs` mirror истории |
| `router.rs` cache key без полного хэша base64 | **DONE** | `router.rs:99-108`, `:1186-1206` |
| `ChatToolCards.kt`: single-card Ask | **DONE** | `ChatToolCards.kt:963,1089,1095,1160` |
| `sessionStats`/`model` в `AgentChatViewModel` | **DONE** | `AgentChatViewModel.kt:1060,1698,2293`; `ProtocolEventDecoder.kt:186,211` |
| `duration_ms` в `ToolRun`/`TimelineProjector` | **DONE** | `TimelineProjector.kt:324-355`, `AgentChatViewModel.kt:2462+`; pill больше не считает `finishedAt-startedAt` |
| `ACTION_STOP` end-to-end | **DONE** | `AgentService.kt:21,37,111,123,156-174`; `AndroidAgentRuntime.kt:192-198`; покрыт `AgentServiceStopTest` (только routing decision; Service/integration-теста нет) |
| `ModelPickerPreferences` corruption handler | **DONE** | `ModelPickerPreferences.kt:5,26` |
| `RouterScreen`: lifecycle + `openCodeKey` | **DONE** | `RouterScreen.kt:25,131,347` |
| RU-локализация | **DONE** | паритет ключей: agent-app 173/173, ui 16/16, chat-ui 139/139, router-ui 44/44 (`router-ui/.../values-ru/strings.xml`) |
| `AgentEvent` для live-событий | **PARTIAL** | DTO только для `assistant.message`/`tool.result`: `ProtocolEventDecoder.kt:22,209-213`; остальные ветки в `AgentChatViewModel.applyEvent` (`:2085+`) и `AskCoordinator.onApprovalRequested/onAskRequested` (`:41,139`) по-прежнему разбирают `JsonObject` вручную |
| Удаление `BlockStack`, мёртвого кода | **DONE** | `rg BlockStack/GroupExpansion/fetchModels/modelProviders/modelDisplayNames` по `android/**/*.kt` — 0 совпадений; `ApprovalArgsPreview` на `Surface` |

### Сохранность швов под будущий OMP-перенос

- **`prelude_bridge.py` отсутствует** (удалён по Q4); `PI_TOOL_BRIDGE_URL`, `output()`, `_apply_query`, `PI_EVAL_LOCAL_ROOTS` отсутствуют и намеренно запрещены тестом `eval_kernel/languages.rs:136-137`. Остался только `prelude_core.py` (274 строки). Это **не сохранённый шов**, а осознанная потеря bridge-расширения; для OMP tool-bridge его придётся проектировать заново.
- `eval_kernel/env.rs` (212 строк) и `output.rs` (246 строк) сохранены (урезанные версии); в `env.rs:1-45` остался только `PI_TOOL_BRIDGE_TOKEN` в deny-list секретов.
- `RouterCredentials.kt`: Keystore AES-GCM сохранён **только для `openCodeKey`** (`:15-33,47,134,175-188`); `api_key`/`management_secret` намеренно plaintext (`:25-27,128-129`).
- `TimelineItemListSerializer.kt` на месте; `TurnPromptParams.thinking_level`/`max_output_tokens` есть в Rust (`protocol.rs:172-175`) и DTO (`ProtocolDtos.kt:527-529`).

---

## 2. Инфраструктура исполнения, ФС и AST

### 2.1 `crates/pi-shell/**`

- Встроенный **brush shell** (`shell.rs:1043-1044`), без наследования env; persistent-сессия сохраняет `cd`/exports, mutex на сессию; отмена до/во время исполнения различает untouched vs `session_reset` (`shell.rs:220-235`, `:324-360`). Есть stateless one-shot helpers (`:402-443`).
- **PTY нет**: stdin всегда `/dev/null` (`shell.rs:1489,1621`); по умолчанию stdout+stderr merged pipe (`:1477-1486`), nonblocking reader через `AsyncFd` (`:2261-2263`); `execute_shell_streams` даёт раздельные потоки (`:1611-1625`). Android добавляет bounded `flume` 64 + `BoundedText` (`aragent-android/src/shell.rs:255-268`).
- `pi-shell` сам `setsid` не вызывает: detachment идёт через brush-core (`shell.rs:4866-4874`, e2e `:5330-5437`); каждый запуск — `NewProcessGroup` (`:1492,1624`). `kill_process_group` в `pi-sys` отказывает `pgid<=0` и своей группе (`crates/pi-sys/src/process.rs:37-47`), шлёт `kill(-pgid, TERM/KILL)`; дети получают `setpgid`, не `setsid` (`:56-69`). Android не использует pidfd (seccomp), identity через `/proc` start-time + `libc::kill` (`pi-shell/src/process.rs:28-50,185-195`).
- Отмена/таймауты: `CancelToken::with_timeout` (`cancel.rs:97-137`), kill-волны TERM→KILL с повтором обхода дерева (`shell.rs:1814-1845`, `process.rs:1496-1575`), `SpawnRegistry` для per-run identity.
- Env: жёсткий allowlist (`shell.rs:929-946`), `$PREFIX/bin` добавляется при наличии `PREFIX` (`:900-920`), non-UTF8 env пропускается.
- **Ограничения для Linux Env/proot:** нет PTY (interactive/TUI/`fg`/stdin сломаны); `SpawnRegistry` не увидит guest-процессы proot, пока они не зарегистрированы через тот же hook; timeout кооперативный на уровне shell-запуска, не guest-гарантия.

### 2.2 `aragent-android/{shell.rs, paths.rs}` и `ContainedRoot`

- `ContainedRoot`: lexical check → canonicalize → containment recheck; параметры `AbsPath::{Reject, StripLeadingSlash}` и `Missing::{Fail, Ok}` (`paths.rs:30-48,86`). `Reject` отклоняет любые абсолютные пути; **любой `..` отклоняется даже если остаётся внутри root** (`:98-128`). `resolve_cwd` абсолютный cwd канонизирует как host-path и требует `starts_with(root)` (`:207-228`). `resolve_parent_create` создаёт каталоги `0o700` с повторной проверкой (`:163-200`).
- Shell-адаптер валидирует только `cwd` и заворачивает команду в `(cd -- '<dir>' && (<cmd>\n))` (`shell.rs:179,239`); **это не sandbox**: буквальный `cd` внутри текста команды не ограничивается (комментарий `:228-237`). `HOME`/`TMPDIR` — host workspace пути (`shell.rs:54-55`).
- **Конфликты с Linux Env:** нет guest→host трансляции (`/workspace`, `/tmp`, `/usr/bin` отклоняются или превращаются в `<hostroot>//...`); `resolve_cwd("/tmp")` уходит наружу root; **абсолютные symlink внутри rootfs** (`rootfs/usr/lib -> /usr/lib`) canonicalize'ятся в host `/usr/lib` и отклоняются (`:241-243`), относительные escape тоже; `..` и `/workspace/../tmp` отклоняются лексически; guest env (`HOME=/root`, `TMPDIR=/tmp`) отсутствует; TOCTOU между canonicalize и использованием. Нужен отдельный слой guest-path translation/containment **до** `ContainedRoot`.

### 2.3 `crates/pi-ast/**`

- `android-grammars` (`Cargo.toml`) включает core 12 + Java + Kotlin → `ANDROID_LANGS` = 15 языков (`language/mod.rs:355-374`); остальные парсеры выключены и паникуют при вызове.
- Tag queries есть для 24 языков, включая Kotlin/Java/Rust/Python/TS/Go (`map.rs:962-1034`), `.scm` файлы присутствуют; RepoMap gated по `is_available()` (`:988-993,1005-1008`); для Kotlin/Java также есть fallback declaration-map rules (`:245,313,369-382`). Сам RepoMap — Aider-style PageRank (`:620-695`).
- Тесты карты: `map.rs:1090-1292` (Rust/Python/TS/Go/JS, guard/truncation/unsupported); **нет Kotlin- или Java-специфичного теста tag/RepoMap** и нет теста сборки feature `android-grammars`.

### 2.4 `crates/pi-walker/**`

- Дефолты: `include_hidden=true`, `use_gitignore=false`, `follow_links=Never` (`lib.rs:545-596`); hidden = leading `.`, gitignore через `ignore` crate + parent rules до `.git`/`.jj` (`:3205-3217`, `:3180-3200`).
- Symlink: `Never`/`Roots`/`Always` (`:83-107`); loop detection через ancestor stack только в serial path (`:2510-2525,2830-2880`); parallel path только `follow_links==Never` (`:1344`).
- Отмены/таймаута нет: только heartbeat каждые 128 entry (`:39,2680-2690`, `:1450`); ошибка heartbeat → `Interrupted`. Cache TTL 1000ms/200ms, max 16 (`cache.rs:25-45`).
- Тесты: unit `lib.rs:4287-4940`, `cache.rs:480-620`; `tests/` пуст. **Риск:** обход rootfs с `FollowLinks::Always` идёт по не покрытому тестами serial-пути; deadline только через heartbeat.

### 2.5 Gradle и упаковка

- `android/agent-app/build.gradle.kts:12-24`: `compileSdk 37` (+minor 1), `minSdk 26`, `targetSdk 28`, `abiFilters += "arm64-v8a"` — **только arm64, без x86_64/splits**.
- `packaging { jniLibs { useLegacyPackaging = true } }` (`:37-41`) — load-bearing: `.so` извлекаются в `nativeLibraryDir`, на этом держатся symlinks Python/QJS. `ExpiredTargetSdkVersion` отключён (`:44-46`).
- `libaragent_py.so`/`libaragent_qjs.so`/`python314.zip` **не объявлены в Gradle**, их stage'ит CI; `PythonProvisioning.kt:30,63,84-105,113-160,184-185` распаковывает `python314.zip` в `filesDir/usr/lib/python3.14`, создаёт symlink `bin/python3`/`bin/qjs` и экспортирует host-shaped `PREFIX/PYTHONHOME/PYTHONPATH/LD_LIBRARY_PATH/PATH`; launcher `aragent_py_launcher.c:4-7`.
- **Для Wave 2/proot:** arm64-only ⇒ нет emulator-тестирования; `useLegacyPackaging` и целевой `targetSdk 28` связаны с запуском PIE-лаунчеров и политикой scoped-storage; guest env должен перекрывать `HOME/TMPDIR/PREFIX` поверх host-схемы; новый ABI требует staging всех `.so` + proot-бинарника в CI.

---

## 3. CPA-стыки и кандидаты на перенос

### 3.1 Ключ OpenCode Go

Совпадает на обеих сторонах:
- Android: `RouterConfigs.build` эмитит верхнеуровневое поле **`"openCodeKey"`** (`android/core/router-ui/.../RouterConfigs.kt:38,59-63`), тест byte-identical `RouterConfigsTest.kt:19-32`.
- Go: envelope `json:"openCodeKey,omitempty"` (`router-android/router.go:81`), `applyEnvelopeOpenCodeKey` → `os.Setenv("OPENCODE_GO_API_KEY", …)` (`router.go:84-106`).
- Плагин: env `OPENCODE_GO_API_KEY` (`router-android/opencode_plugin.go:28`), YAML `api-keys: [{value: "${OPENCODE_GO_API_KEY}"}]` (`:224-240`), gate `ARAGENT_OPENCODE_GO_PLUGIN` (`:19-28,147-155`); ключ не попадает в `config.yaml`.

### 3.2 `reasoning_effort` / `thinking` и поиск

- `/v1/chat/completions` есть (`router-android/.cpa-src/internal/api/server_routes.go:79`); host применяет plugin thinking через `ApplyRequestThinkingWithModelInfoDoc` (`internal/pluginhost/adapters_executors.go:792-825`), для OpenAI-формата пишет **`reasoning_effort`** (`internal/thinking/provider/openai/apply.go:33,46`), strip-логика `internal/thinking/strip.go:98-104`; тест payload — `adapters_executors_thinking_test.go:276-292`.
- **Не проверяемо в этом checkout:** сам плагин `cpa-opencode-go` внешний (`github.com/dillonzq/cpa-opencode-go`, `v0.4.3`, скачивается `router-android/scripts/build-opencode-plugin.sh:4,10-14,70`), в `router-android/embed/` только `.gitkeep`; проходит ли `reasoning_effort` через плагин до OpenCode Go — не доказано.
- Встроенный поиск есть только узкий/vendor: `POST /v1/alpha/search` (`server_routes.go:94`), `/backend-api/codex/alpha/search` (`:136`), `/muse-code/search` (`:145`); generic `/v1/search` в v1-роутах нет, `router-android/router.go` своих search endpoints не регистрирует.

### 3.3 Готовые реализации для переноса

| Функция | Где есть | Оценка |
|---|---|---|
| RepoMap | Core: `crates/pi-ast/src/map.rs:620-695`; wrapper `crates/pi-agent/src/tools/repo_map.rs:17-27` | Core чисто портируется (pi-ast), wrapper тянет `pi_walker`/`pi_agent` state/tokenizer |
| KnownSecrets | `crates/aragent/src/auth/known_secrets.rs:25-43` (Aho-Corasick redaction) | Чисто портируется (std + `aho-corasick`); в `omp-work` отсутствует |
| Plan Mode | Seam `pi-agent/src/state.rs:1246-1258`; impl `crates/aragent/src/acp/plan.rs:1-10`, `plan_yolo.rs`, `goal_tool.rs:57-63`; TS эталон `packages/coding-agent/src/plan-mode/state.ts` | Trait портируем, полный state machine тянет legacy aragent host |
| Skills `skill://` | `crates/aragent/src/skill_protocol.rs:1-38`, `skills.rs`; TS `packages/coding-agent/src/internal-urls/skill-protocol.ts` | Средний drag: зависит от `SkillSnapshot` и pi-agent `internal_urls` |
| `web_fetch` | Rust-реализации **нет** (только display/usage/diagnostics: `ToolPresentation.kt:864`, `provider_anthropic.rs:3041+`); TS `packages/coding-agent/src/tools/fetch.ts` | TS тянет Bun/pi-нативы/tui/settings; в репо есть родственный `crates/pi-agent/src/tools/web_search.rs` |
| Subagents `task` | `crates/pi-agent/src/tools/task.rs:37-63`; lifecycle `subagent_lifecycle.rs:272`, supervisor `supervisor.rs:321-379` | Тянет supervisor/catalog/isolation/agent loop — не чистая выемка |
| MCP | `crates/pi-agent/src/mcp/mod.rs:1-28` на `rmcp`; host mounting `crates/aragent/src/runtime.rs:1798-1854` | Модуль относительно чистый; mounting в legacy runtime — drag |
| `LogsViewerPane` | `android/app/.../AgentSettingsSheet.kt:1031` (private) | Тянет `LogSnapshotRepository` + строковые ресурсы |
| `ProjectsPaneLayout` | `android/feature/projects/.../ProjectsPaneLayout.kt:3-13` | Чисто портируется, 0 Android-зависимостей |
| `WorkspaceSafRepository` | `android/core/data/.../WorkspaceSafRepository.kt:47-52` | Уже в shared-слое; зависимости только `Context`/`DocumentFile`/`AragentLog` |

---

## 4. Тесты и гейты

- `python3 scripts/gen-protocol-dto.py --check` → **exit 0** (`ProtocolDtos.kt is up to date`).
- `python3 scripts/enumerate-contracts.py --check` → **exit 0** (`15/15 methods`, `14/14 tools`, drift 0).
- Дополнительно `python3 .github/scripts/check-docs.py` → **exit 0** (30 docs, links/frontmatter OK).
- CI run `52012100880` на `55ae12ff`: завершились **success** — Kotlin lint, Go router tests, Rust fmt/clippy, license, Rust host tests, Agent engine host tests, Android JVM unit tests; **Build Aragent APK на момент проверки ещё in_progress**. Сломанных тестов в завершившихся job'ах нет.
- Пропущенные/`#[ignore]` тесты:
  - `crates/aragent-jni/tests/e2e_agent.rs:471` — live 9router smoke (нужен `NINEROUTER_URL`);
  - `crates/pi-ast/src/block.rs:1065` — full repository sweep;
  - `crates/pi-walker/tests/perf.rs:27,47,67` — perf-тесты;
  - в vendored `crates/vendor/rmcp/tests/test_live_oauth_refresh.rs` — live OAuth, всегда ignored.
  - Kotlin `@Ignore`/`assumeTrue` в `android/**/*.kt` не найдено.

---

## Ключевые файлы (до 10) для детального проектирования Волны 2 и Linux Env

1. `crates/aragent-android/src/paths.rs`
2. `crates/aragent-android/src/shell.rs`
3. `crates/pi-shell/src/shell.rs`
4. `crates/pi-shell/src/process.rs`
5. `crates/pi-ast/src/map.rs`
6. `crates/pi-walker/src/lib.rs`
7. `android/agent-app/build.gradle.kts`
8. `android/agent-app/src/main/kotlin/dev/aragent/agent/PythonProvisioning.kt`
9. `crates/aragent-engine/src/ports.rs`
10. `crates/aragent-android/src/eval_kernel/env.rs`

### Repomix

Упакованы перечисленные крейты в `~/repomix/wave2-linux-env-2026-12-27/` (XML, вне git):
- `pi-shell.1..8.xml` (split 300kb; `src/shell.rs` 222KB не влезал в 200kb);
- `pi-ast.1..2.xml` (split 200kb);
- `pi-walker.1.xml`;
- `aragent-android.1..6.xml` (split 200kb);
- дополнительно `aragent-engine.1..4.xml` (split 400kb; `src/engine.rs` 306KB).
