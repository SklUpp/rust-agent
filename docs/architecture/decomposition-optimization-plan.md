---
title: "Проект декомпозиции и оптимизации: архитектура до реализации"
kind: architecture
status: draft
date: 2026-12-23
updated: 2026-12-23
domain: core
---

# Проект декомпозиции и оптимизации

Исследование 2026-12-23 по правилу пользователя: перед реализацией —
проектирование архитектуры по источникам, без монолитов, декомпозиция
корректно и в необходимой степени. Источники: OMP TS
(`~/omp-work/packages/{agent,coding-agent,ai,tui}`), легаси
`crates/pi-agent` (~45 файлов инструментов), `crates/aragent`
(мегафайлы — антипаттерн), omp2 (`~/tmp/omp2-blyzer/crates`, ~75
крейтов — избыточность для текущего масштаба). Полные отчёты:
`history://HiddenLion` (монолиты движка), `history://AdverseSquirrel`
(hot paths), `history://CoolFalcon` (UI/VM/router/store),
`history://UnconsciousSawfish` (карта ours vs OMP),
`history://PainfulGuan` (легаси-паттерны).

Статус реализации (2026-12-23): фаза 1 выполнена (todo/diff/
context_build/args, ports split, ToolPresentation + тесты,
RichContent split), perf-1/2 выполнена (sanitize-once с
clean-трекингом, estimate без аллокаций, компакция без двойной
работы), разрезы store/sse и VM-коллабораторы (DraftStore,
RewindController, AskCoordinator) выполнены; фаза 2 (tool-реестр,
generic `xd://`) и фаза 3 (`run_turn` → `turn_loop.rs`, компакция →
`compaction.rs`) выполнены. VM PollEngine/EventReducer осознанно
не вынесены (сцепление дороже выигрыша).

**Перемер 2026-12-23:** таблица «Масштаб проблемы» ниже переизмерена по коду HEAD; диагнозы монолитов описывают состояние до извлечений фаз 1–3.

## Масштаб проблемы

| Файл | Строк | Prod | Диагноз |
|---|---|---|---|
| `crates/aragent-engine/src/engine.rs` | 6,827 (2026-12-23) | — | Остаток после извлечений: actor, команды, approval routing; todo/diff/context_build/args/compaction/turn_loop — отдельными модулями, tool-dispatch — через registry |
| `crates/aragent-engine/src/ports.rs` | 1,998 | — | трейты + подмодули folds/history/sanitize с re-export |
| `android/agent-app/.../AgentChatViewModel.kt` | 3,538 | весь | коллабораторы вынесены (DraftStore, RewindController, AskCoordinator); PollEngine/EventReducer осознанно не вынесены |
| `android/core/chat-ui/.../ChatToolCards.kt` | 954 | весь | presentation вынесена в `ToolPresentation.kt`, дайджест — в `TurnDigest.kt` |
| `crates/aragent-android/src/router/sse.rs` | 1,315 | — | разрезан: `sse/{framing,accumulator,usage}.rs` |
| `crates/aragent-android/src/store.rs` | 1,146 | — | разрезан: `store/{journal,meta}.rs` |

НЕ трогаем: `domain.rs` (1,391 — типы связны, размер оправдан),
крейт-границы (omp2-стиль 75 крейтов не нужен), god-object'ы OMP
(`agent-session.ts` 10,062 — антипример).

## Целевые швы (фазы; каждая — move-only, без изменения поведения)

### Фаза 1 — нулевой риск (чистые извлечения, тесты не трогают логику)

1. `engine.rs` → `todo.rs`: 547 строк чистой стейт-машины todo
   (free fn, единственное присваивание в `execute_todo`).
2. `engine.rs` → `diff.rs`: `diff_ops`/`numbered_diff_from_ops`/
   `details_with_diff`/`edit_context` — чисто, без actor.
3. `engine.rs` → `context_build.rs`: `build_context_blocks` уже
   квазистатичен (`workspace,config,name,model` аргументы).
4. `engine.rs` → `args.rs` + `validate.rs`: хелперы `required_*` и
   `validate_tool_arguments`; заодно объединить двойной парсинг
   (validate парсит, execute парсит снова) — парсинг один раз в
   typed-params на инструмент.
5. `ports.rs` → `sanitize.rs` + `folds.rs` + `history.rs`:
   `sanitize_history`, `turn_summaries`/`session_stats`/
   `project_timeline`, `apply_history_event`/`history_snapshot`.
6. `ChatToolCards.kt` → `ToolPresentation.kt`: presentation-
   экстракция (~777 строк без Compose) — становится покрываемой
   JVM-юнит-тестами (сейчас невозможно изолированно); `toolIconFor`
   when на 178 строк → map.
7. `RichContent.kt` → `MarkdownParser.kt` / `MarkdownCache.kt` /
   рендереры (парсер уже чист, кэш зацеплен за Compose `Color` в
   ключе — развязать).

### Фаза 2 — швы инструментов (закрывает батч D частично)

8. Tool registry по образцу легаси `pi-agent/src/tool.rs`
   (`trait Tool`) / OMP `AgentTool` (`types.ts`): `name/schema/
   execute/concurrency` на самом инструменте вместо четырёх
   name-match'ей (`execute_tool_inner`, `validate_tool_arguments`,
   `is_read_only_tool`, policy). Per-tool модули `tools/{bash,edit,
   write,read,grep,glob,eval,ask,web_search}.rs`; `ReadOnlyPorts`
   (уже шов) становится исполнением shared-инструментов через
   registry.
9. Generic `xd://` dispatch (`write xd://<tool>` → registry) вместо
   хардкода `resolve/reject` в write-arm — шов вложенности из
   батча D, `ToolInvoker` в `ToolSession`-контексте инструмента.
10. `store.rs` → `journal.rs` (parse/read/write/truncate) +
    `meta.rs` (SessionMeta/list/compute) + `salvage` остаётся в
    journal; `sse.rs` → `framing.rs`/`accumulator.rs`/`usage.rs`
    (функции уже разделены, режется по секциям).

### Фаза 3 — actor/loop (самый рисковый, последним)

11. `run_turn` (534 строки) → скелет по образцу OMP `agent-loop.ts`
    (`runLoopBody`): request-build, stream-consume+retry policy,
    empty-stop policy, tool-batch runner — отдельными функциями над
    явным `TurnState`; `on_delta` closure (80 строк инлайн) выносится.
12. `maybe_compact_history` (140) → `compaction.rs` с явным срезом
    состояния (history/cut/tokens) вместо `&mut self` целиком.
13. `AgentChatViewModel` (3,538 на 2026-12-23) → `EventReducer` (apply-событий,
    чистый тестируемый), `DraftStore`, `RewindController`,
    `PollEngine`; VM остаётся тонкой координацией + StateFlow.
    **Статус:** DraftStore/RewindController/AskCoordinator вынесены; EventReducer/PollEngine
    осознанно не вынесены (сцепление дороже выигрыша, см. статус выше).

## Оптимизация производительности (независимые фазы, low-risk первыми)

1. **Sanitize один раз на open/replay** (clean-flag): инвариант
   парности держится инкрементальным `apply_history_event`;
   per-step глубокий клон истории (O(steps×history), включая
   base64-вложения) заменяется передачей без клонирования там, где
   sanitize не переписывает. Главный выигрыш.
2. **Estimate cache**: параллельный кэш оценок по индексу истории
   (паттерн `history_seqs`), `Value`-size walk вместо
   `to_string()` в `estimate_message_tokens`, переиспользование
   reverse-scan суммы как `tail_tokens` (сейчас двойная работа),
   инкрементальный кап строки компакции.
3. Дальше (средний риск, по мере надобности): `Cow`-overlay для
   sanitize-переписываний, fold-during-parse журнала (без
   материализации `Vec<JournalEvent>`), cap 256 MiB журнала —
   дисковый, не RAM bound на слабом Android.

## Миграция и проверки

- Каждая фаза — отдельный пакет срезами по файлам-владельцам,
  move-only диффы, существующие тесты как сеть безопасности;
  ревью по областям после фазы. Порядок: 1 → perf-1/2 → 2 → 3.
- UI-фаза 1.6 обязана добавить JVM-тесты на presentation-логику
  (сейчас ноль покрытия — причина, почему дубли/баги презентации
  ловились только глазами).
- Легаси `feature/chat` (2,753-строчный VM, camelCase-баг B7):
  вердикт по зависимостям решить отдельно (удалить/архивировать
  требует подтверждения пользователя — удаление не в этом плане).

Связанные документы:
архитектура агента (архив вне git: `docs/architecture/agent-architecture.md`),
[минимальная реализация](minimal-agent-router-implementation.md).
