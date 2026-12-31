# ATT-30 — уточнённый исполнительный план Фаз 1–5

База: [Plan.txt](../Plan.txt) — неизменённый текст владельца (§§0–6). Этот раздел
изначально был записан в PLAN.md (2026-12-31) и перенесён сюда при отмене
PLAN.md как рабочего контейнера, текст сохранён дословно. Приоритет по
получению: после базы Plan.txt, перед ATT-32…ATT-41; при конфликтах с более
поздними планами побеждает более поздний. Supersede-формулировки §2–§5
исходного плана — по приоритету поступления (см. текст раздела).

---

## ATT-30 — уточнённый исполнительный план Фаз 1–5 (записан 2026-12-31, приоритет по поступлению)

> Этот раздел supersedes формулировки §2–§5 при конфликтах; §0 остаётся базовым стоп-листом с поправками ниже.

### 0A. Поправки владельца к §0 (действуют с этого раздела)
- **Стоп-лист (повтор §0; новое — `rewrite_args` в v1 хуков):** `schema_repair` stray-drop, `ReasoningStallGuard`, `yield-to-ask` LLM-judge, `advisor-watchdog`, обратимая обфускация секретов, `SPILL_FLOOR = 8 KiB`, `pack-refs`/`git gc --prune=now`, локальные генеративные LLM в `:server`, `${VAR:-default}` в TOML, polling-вотчер, `rewrite_args` в v1 хуков, домены `disasm`/browser/DAP/LSP.
- **`toml_edit` запрещён в `Cargo.lock`:** остаётся секционный merge ATT-30; комментарии внутри затронутой секции на перерендеренных строках нормализуются.
- **Модель применения настроек — 4 режима:** `Live` (через `Arc<RwLock<AppConfig>>`, без сброса KV-кэша); `OnModelSwitch` (смена модели пользователем и `edit.model_overrides`, сразу при переключении); `AtCompaction` (остальные ломающие префикс правки: ручной `edit.mode`, `tools.disabled`, `context.*`, `discovery.skills` — до ближайшего `ContextCompacted`/`rewind`); `NextSession` (`edit.enforce_seen_lines`, правки `hooks.json`, структурные капы актора — при переоткрытии/новой сессии). `AtCompaction`/`NextSession` в UI — **непостоянная пометка**, вычисляемый diff без хранения на диске.
- **UI-пометки в чате (уточнение владельца, новейшее):** показ только **фиксированным спецблоком в порядке ленты сразу под футером хода** — курсив, отступы сверху и снизу, только в потоке чата, **без floating/overlay**; исчезают **в том же порядке чата** (появлением следующего футера/сжатия/rewind по применимости), не всплывая и не закрепляясь вне ленты.
- **Токенный инвариант:** `total_prompt = input_tokens + cache_read_tokens`; футер хода `↑ in` = чистый некэшированный `input_tokens` отдельно от `cache_read_tokens`; 0 `$` в футерах.

### 2A. Этап 0 — гейт и Device Smoke #1
- CI: подтвердить полный прогон (Android/Kotlin unit, ktlint, detekt, Go `:router`, APK/16KB) без paths-filter skip; названный прогон `52906126594` фактически красный (Kotlin lint + Rust tests (b) на `736c712a`, исправлены позже) — преемник должен быть зелёным целиком.
- Дерево: `packages/coding-agent/` отсутствует; `<ref>.lock` + чистка на `session.delete`; `sleep 60 >&2 &` тест; deny-тесты в обе стороны; 38 ключей без мёртвых и без `[router]`/`worker_threads`; LRU защищает активную сессию и `pin`; stall-кап 2500 мс актуален.
- Дозакрытие: миграция `custom_thinking_level` рядом с `permission_mode`; `--provenance` no-op алиас `config show`; чистка tokenizer-комментариев; Q1 в pr-d, Q2/Q3 + компромисс без `toml_edit` в execution-state; двойное напоминание soft-хуков только в бэклоге (v1 = одноразовый `soft`); локально удалить `crates/aragent/.graphtrail/`.
- Smoke #1: 90–120 Гц, `360dp + fontScale 1.3x`, AMOLED + Light, `SteerMiniBar` (× без черновика), бейджи `[⊘][⚠][»]`, TPS + чистый `↑ in`, `ContextUsedPopup`, PSS ≤ ~500 МБ, `live heap :router` при `128 MiB + GOGC=75`.

### 3A. Фаза 3 — усиление движка
- **3.1 Retry:** thinking/whitespace-only не ветируют ретрай; сброс незакоммиченного `reasoning` и `decode_ms` в `begin_attempt`; thinking-only обрыв — макс. 1 ретрай; `isContextOverflow` мимо ретраев в компактизацию; `Retry-After > retry_sleep_cap_secs` — fail-fast; UI-событие ожидания ретрая, отменяемое `Stop` (через генератор DTO); `preserve-and-continue` строго от зажурналированной `tool.result`, кап ≤3 на `malformed-function` только при существующей ветке. Ключи: `execution.retry_on_thinking_only`, `execution.preserve_and_continue`.
- **3.2 ApplyScope + edit:** `OnModelSwitch` для `edit.model_overrides` (пересчёт `RosterLatch` + сброс `hashline_failures`, проброс во все 4 потребителя); `AtCompaction`/`NextSession` по §0A с непостоянными пометками-diff; Hashline `±N` из `edit.hashline_post_context_lines` (дефолт 5, кап ≤40), miss → `ToolExecution::failed` + `EditHashlineDetails`, после `edit.hashline_fallback_after` (дефолт 3) одноразовая подсказка `apply_patch` если не отключён; `ensure_only_keys` Levenshtein≤2/prefix did-you-mean без ослабления `Err`; `suggestToolNames` trailing-segment из `~/omp-ts-latest` (MIT, notices). Цикл: ранний гейт `EditHashline`, tail wrap-up (`execution.wrap_up_enabled`), сброс `empty_stops` на steer, наследование `thinking_level` Reviewer, O(1)-заголовки `output_sink` без Vec/regex. Ключи: `edit.model_overrides`, `edit.hashline_post_context_lines`, `edit.hashline_fallback_after`, `execution.wrap_up_enabled`.
- **3.3 ContextMasked:** пороги инжеста `50 KiB`/`superseded_read_results` не менять; `EventKind::ContextMasked` с `masked_until_seq`, `masked_results[{call_id, artifact_ref, original_bytes}]`, `tokens_before/after`, `model` (0 I/O в фолде только для чистой проекции); на пороге, не per-turn, с `dropped_has_real` и **минимальной экономией ≥10%** (иначе сразу `ContextCompacted`); spill тяжёлых старых `tool_result` с `pin=true`; в фолде — stub `artifact://` и атомарная очистка `reasoning`+`thought_signature` на ходах `seq <= context_masked.seq` (включая между `masked_until_seq` и событием, не трогая текущий и поздние; паритет `live == reopen`); 1-shot recovery на HTTP 400 по строгим фразам Anthropic/Gemini (normalize: убрать `` ` ``, lowercase; никогда `missing thought_signature`/`expected thinking`), без расхода `stream_retries`; ступень 2 при остатке ≥ порога/нет среза; `AtCompaction`-правки применяются на этой границе и на rewind; guards `compaction.progress_guard_percent=80`, `compaction.http413_headroom_percent=10`; ключи `compaction.shake_enabled`, `compaction.shake_min_tool_tokens` + guards.
- **3.4 web_fetch BM25:** `html_to_markdown` сохраняет `<h1>`–`<h6>` в `#`; в движке `render_fetch_body` опциональный `query`, пассажи 200–2000 симв., BM25-lite по документу, без query — `#`-близость + длина − плотность ссылок/бойлерплейта; топ-N в порядке документа с исходными строками через `bound_output`, диапазоны в `WebFetchDetails.notes`; `:raw`/`:N-M`/`:-N` обходят ранкер.

### 4A. Фаза 4
- **4.1 Shadow Git:** `<app_data>/checkpoints/<workspace_hash>/`, приватный `gitdir` без `alternates`, `index.shadow` racy-safe stat-кэш с `(size, mtime_sec, mtime_nsec, mode)` и `file_mtime < index_mtime` + предохранитель; per-dir `.gitignore` + hard-исключения (`.env*` кроме example/sample, `.aragent-tmp/**`, симлинки наружу, `> max_file_mb`, неотслеживаемые бинарники >1 MiB); diff-scoped restore с RAII safety-снимком и автооткатом; `shadow_diff_preview`, `shadow_prune` + pure-Rust mark-and-sweep внутри shadow под `op_lock`; пользовательский `.git` не трогать никогда; `skipped_nested_repos` в Rewind-диалоге. Ключи `[checkpoints]`: `max_file_mb`, `max_turns_per_session`, `excludes` (AddOnly).
- **4.2 Hooks:** `on_pre_compact`/`stop_reason`/`SessionResetter`, `HookPipeline::set_enabled` + RPC `hooks.set_enabled`; порядок agent→project, `run_before_mutators` → `run_gates`; действия v1 без `rewrite_args`; проектный `hooks.json` — **полное блокирование без SHA-256 trust, включая декларативные `inject` даже в Yolo**, без тихого пропуска (видимое предупреждение в UI и stderr CLI); snapshot на старте сессии, live-правка не ломает пайплайн и даёт NextSession-пометку; shell только через `Shell::exec` 5s/кап 30s + CancelSignal, payload через stdin/`0600`-файл, никогда argv; ключи `[hooks]`: `enabled`, `trust` (Forbid в проекте), `soft_mode`, `shell_timeout_ms`.

### 5A. Фаза 5
- **5.1 Гейт 5.6:** E.3 на отдельной ветке после квоты; финальный Smoke (Shadow rewind + `skipped_nested_repos`, `ContextMasked` + 400 recovery, retry UI, непостоянные пометки, `ApplicationExitInfo` 14/17/18/LMK, PSS ≤ ~500 МБ).
- **5.2 EmbeddingPort:** движок `EmbedKind::{Document,Query}`, `EmbeddingInfo`, `EmbeddingPort`, `UnavailableEmbeddingPort`; хост `put_embedding`/`load_visible_embeddings` (кап 1024/8 MiB), RRF k=60 в DEFERRED, query embed async, `retain()` захватывает IDs из `store.add()` + bounded backfill, при Disabled — текущий FTS5 байт-в-байт; клиент `/v1/embeddings` без новых `.so`, `[embeddings]` Forbid в проекте.

### 6A. Бэклог ATT-30 (только по явной команде)
`aragent-mcp`; двойное напоминание soft-хуков (`hooks.soft_double_remind`); `5.4 All files`; C6 in-file find; `memory.allow_from_external_content`; доп. грамматики; UI-троттлинг 1000+ tok/s; `EmbeddingPort` на session_search/URL; `aragent-host`/`aragent-daemon`/`aragent-ssh`/`aragent-codegraph`/`PR 4.7b`.

### UI-правки владельца (новейшие, supersede §2–§5 по внешнему виду)
- **Рамка блока ввода:** у композера нет внешней рамки/outline всего блока и нет внутренней горизонтальной линии между строкой ввода и нижним статус-рядом (только заливка `surfaceContainerLow`); аргумент `border=` и divider в `ComposerPanel` удаляются.
- **Разделитель ходов в чате:** горизонтальной линии между ходами нет; `isTurnStart`-отступ `md` остаётся, `HorizontalDivider` и `TURN_DIVIDER_ALPHA` удаляются.

---

