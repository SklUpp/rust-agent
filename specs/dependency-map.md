# Карта зависимостей реализации (minimal agent) — v2, по исследованию

Построена 2026-12-22 по целевому исследованию связей между секциями
(ScoutDependencies, каждое ребро подтверждено кодом minimal/stacks и
референсов). Приоритет референсов: OMP TS → legacy `crates/aragent*`/`pi-agent*`
→ omp2 (`~/tmp/omp2-src`, точечно `omp2-blyzer`). Правило: переиспользование
с переносом на Rust; заимствования помечать `path:line`; нет реализации —
спрашивать пользователя.

## Как читать

`Y ⇒ X` — Y нельзя корректно реализовать до X. Механизм указан через
отсутствующий тип/метод/порт/поле с якорем. Секции: **C1** Sessions/журнал,
**C2** Context assembly/compaction, **T×N** новый инструмент, **P**
Providers/Models metadata, **S** Settings/Credentials, **A** Attachments,
**Sub** Subagents, **Rew** checkpoint/rewind.

## Рёбра (истинные зависимости)

| Элемент ⇒ требует | Механизм отсутствия | Следствие обхода |
|---|---|---|
| **C2 Compaction ⇒ C1 новый `EventKind::Compaction`** | fold append-only в двух копиях: `apply_history` (engine.rs:303) и `history_from_events` (ports.rs:126) только `push`; compaction-fold обязан truncate+drain до `through_seq` + summary-Message | живой актор сжат, после reopen полная история воскресает (или наоборот) — рассинхрон live/replay |
| **Любой новый EventKind ⇒ правки в 5 местах** | `project_journal_event` (engine.rs:1186), `SessionMeta::apply` (store.rs:79), скан агрегатов, Kotlin `replayTimeline` when без else + live `applyEvent` без else + `isDurableEventType` только 3 типа (AgentChatViewModel.kt:824,1377,1486) | Rust ловит компилятор; Kotlin молчит: событие не видно и помечено seen по maxSeq — потеряно навсегда |
| **C2 trigger ⇒ окно модели (P) или usage** | `ModelInfo{id}` только (domain.rs:344); `parse_models` роутера режет всё кроме id (router.rs:575). Поля CPA `/v1/models` (`context_length/...`) в репо не закреплены | триггер по окну = гадание; альтернатива без P — порог по последнему `usage.input_tokens` (уже журналируется) |
| **C2 точный trigger ⇒ tokenizer** | в minimal отсутствует (`aragent-engine/Cargo.toml` без pi-agent); legacy: `crates/pi-agent/src/tokenizer.rs:12` (utok-BPE по семейству), пороги `compaction.rs:151` | без токенизатора и без usage — только эвристика по символам |
| **TodoUpdated (чистый live-вид) ⇒ C1 EventKind** | см. строку про 5 мест; v1 без kind возможен (ложное ребро ниже) | — |
| **T×N любой тул ⇒ 5 хардкод-мест** | `tool_definitions()` (ports.rs:251), `ensure_known_tool` (:306), `validate_tool_arguments` (engine.rs:739), `execute_tool` match (:563), поле `PolicyConfig` (policy.rs:16) | пропуск policy-поля = вечный Deny по умолчанию; пропуск валидации = InvalidRequest до policy |
| **Tools enable/disable из Settings ⇒ plumbing** | `run_turn` всегда отдаёт полный `tool_definitions()` (engine.rs:373); в `TurnPromptParams` полей нет; конфиг актора клонируется при open | настройка не применится к живой сессии без `ActorCommand::SetTools`/per-turn params |
| **Settings применимость ⇒ ActorCommand** | `EngineConfig` immutable с `Bridge::new`; `ActorCommand` закрыт Prompt/Rename/Shutdown (engine.rs:69), обрабатывается в `run` и `run_turn_interactive` | без расширения актора настройки действуют только со следующей сессии/рестарта процесса |
| **Модельные параметры ⇒ расширение ModelRequest** | `ModelRequest{model,messages,tools}` (domain.rs:348); `chat_request_body` их не знает (router.rs:618) | temperature/max_tokens/thinking из Settings невозможны без полей на обоих слоях |
| **Inspect_image ⇒ A (протокол) + P (capability) + порт чтения байтов** | `Message` text-only; `Workspace` только `read_text/write_text/edit_text` (ports.rs:62); `supports_images` неоткуда (`ModelInfo{id}`, router режет поля); VM/composer без images (ChatModels.kt:3) | vision-вызов вслепую в text-only модель → 400 провайдера |
| **Web_search ⇒ порт + host-конфиг** | порта в `ports.rs` нет; сеть есть (`reqwest` в android-крейте), но единственный клиент — loopback-валидируемый RouterModelGateway (router.rs:49); кредов поиска нет (`RouterCredentials` только router-ключи) | без трейта в engine и отдельного клиента тул не выразить |
| **Ask ⇒ интерактивный канал** | `ApprovalPort` бинарный (`approval.rs`): oneshot bool, варианты ответа не выразить; chat-ui умеет только approval-карточку | нужен отдельный порт + UI-диалог (паттерн approval-очереди) |
| **Rew in-place ⇒ примитив truncate** | `SessionLog` без truncate/branch (ports.rs:48); `set_len` только torn-tail recovery (store.rs:341); индекса seq→offset нет | in-place rewind требует `truncate_to(seq)` + rebuild актора + сброс VM watermark (`resetReplayWatermark`) |
| **Sub ⇒ мульти-акторность** | `active: Mutex<Option<ActiveSession>>` (engine.rs:871); `prompt()` требует session==active; `ActorCommand` последовательный, второй prompt во время хода = Conflict; один `Arc<dyn Shell>` persistent (cd переживает вызовы); approval глобальный foreground; VM дропает события неактивной сессии (:1486) | ребёнок в том же акторе во время parent-turn не стартует; shell-состояние родителя наследуется; прогресс ребёнка невидим |
| **Fork × Compaction** | fork копирует сырые события префикса (store.rs:404) | если fold compaction не воспроизводится в форке — форк воскресит до-компакшн историю (как сейчас подавляются interrupted-маркеры границей fork, engine.rs:1127) |
| **Длинные сессии ⇒ Compaction (жёсткий лимит)** | `MAX_JOURNAL_BYTES = 32MiB` (store.rs:18), append → Conflict | без compaction/replace длинная сессия упадёт посреди хода на записи журнала |
| **Multi-workspace ⇒ фабрика портов** | `session.create` отклоняет не-default workspace (engine.rs:911); один `AppPrivateWorkspace`, один shell | workspace-picker = фабрика Workspace/Shell per-workspace |
| **MCP/LSP ⇒ порт долгоживущего процесса** | `Shell::exec` одноразовый с timeout 30s (ports.rs:83); динамические тулы MCP упираются в хардкод T×N | stdio-handshake/сессию не выразить |
| **Auto-recall памяти ⇒ точка сборки C2** | единственная точка: system_prompt + `sanitize_history(history)` (engine.rs:365); порта Memory нет | авто-подмешивание требует сборки при open |

## Ложные зависимости (можно независимо)

| Элемент | Почему |
|---|---|
| **Todo tool v1** | состояние восстанавливается из журналированных `tool.result` (content-JSON) + scan при open по образцу `prompt_records_from_events` (engine.rs:1244); новый EventKind нужен только для чистой live-проекции |
| **Compaction trigger по usage** | последний `usage.input_tokens` уже посчитан провайдером; абсолютный порог из Settings работает без `context_window` и токенизатора |
| **Plugin key injection** | только Kotlin: sealed store (паттерн `RouterCredentials.kt:41`) + `Os.setenv` перед `startRouter` (паттерн legacy `AragentJni.kt:60`); engine не трогаем. Смена ключа требует restart роутера (gate при старте) |
| **Fork-rewind вместо in-place** | примитивы готовы end-to-end (store fork + wire + VM); «откат» = fork от seq + switch, truncate не нужен |
| **Export** | VM сериализует уже полученный `SessionSnapshot` (domain.rs:334); wire-метода и C1 не требуется |
| **Memory файлами** | существующие read/write + workspace; авто-recall — отдельное ребро выше |
| **Per-turn model** | уже в журнале (`AssistantMessageData.model`, engine.rs:428); пробел только в `UserMessageData` (нет model) — прерванный turn без assistant модель не восстановить |

## Порядок по рёбрам

1. **C1-готовность к новым EventKind** (единый fold-маппинг + Kotlin else-ветки) —
   фундамент перед Compaction/TodoUpdated; компилятор ловит Rust, Kotlin чинить руками.
2. **P метаданные моделей** (router parse: context_length/provider/images) —
   разблокирует trigger по окну и `supports_images`; без P trigger по usage допустим.
3. **Tools срез 1**: glob/grep (порт FileSearch) + todo v1 (без EventKind) + think;
   ast_grep — после spike-замера pi-ast `.so` (гейт размера).
4. **C2 Context assembly**: единый маппинг (п.1) → normalization-правила →
   discovery AGENTS.md (OMP clamp/inject приняты) → C4 context_window (P).
5. **Settings**: экран + plugin key injection (независимо, Kotlin-only) →
   применимость настроек без рестарта требует ActorCommand (отдельное ребро).
6. **Attachments** (протокол + picker) → inspect_image (+P capability).
7. **Compaction**: после C1 + trigger (usage или P+tokenizer) + fold в форке.
8. **Срезы 2 Tools**: web_search (порт+креды), ask (канал+UI), ast_edit (pending store).
9. **Rew in-place** → checkpoint/rewind tools; **Sub** (мульти-акторность —
   самый дорогой узел); Memory store; MCP/LSP порт процесса; Extensions.

## Жёсткие запреты

- Не добавлять EventKind до единого fold-маппинга и Kotlin else-веток.
- Не делать compaction-trigger по окну до P; по usage — можно раньше.
- Не делать inspect_image до Attachments + P capability.
- Не делать in-place rewind tools до truncate-примитива (fork-rewind доступен сейчас).
- Не делать subagents до мульти-акторности (active HashMap + fork без switch + изоляция shell).
- Не делать ast_edit до ast_grep + pending store.
- Approvals policy tiers — не делаем вовсе (yolo default, решение пользователя).
