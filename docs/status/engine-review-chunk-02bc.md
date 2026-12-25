---
title: "Ревью crates/aragent-engine — кусок 02b/c"
kind: status
status: active
date: 2026-12-25
updated: 2026-12-25
domain: core
---

# Ревью crates/aragent-engine — Кусок 02b/c (сквозной реестр ревью)

> Сохранено 2026-12-25 по указанию пользователя («запиши и сохрани пока»).
> Текст ниже — дословная сводка внешнего ревью; реализация находок отложена.
> Кусок 02a ранее разобран — вместе с этим закрывает весь крейт
> `crates/aragent-engine` (29 файлов). Следующий кусок (не начат):
> `crates/aragent-android` (или router-android / Android UI).

---

Весь крейт crates/aragent-engine (29 файлов, Куски 02a + 02b/c) разобран полностью и записан в сквозной реестр ревью. Соблюдение внутренних правил из patterns.md в новых файлах высокое: в прод-коде 0 unwrap()/expect(), единый ApiError, единообразный PoisonError::into_inner и чистое разделение #[async_trait] на портах против boxed futures на Tool/ToolInvoker.
Ниже — разбор оставшейся части крейта (Кусок 02b/c) и краткий сводный итог по всему aragent-engine.
Зафиксировано в реестр ревью — Кусок 02b/c (aragent-engine: turn_loop, ports, policy, protocol, todo, tools/*)
1. Подтверждённые баги, контракты и риски безопасности
 * Убийство persistent shell на fallback-пути и ложный дефолт в схеме tools/eval.rs:
   * В shell-fallback формируется команда "{interpreter} -u {quoted}; __ec=$?; exit $__ec". Поскольку хост-адаптер запускает команды в persistent pi_shell::Shell, явный exit $__ec завершает саму shell-сессию и сбрасывает накопленные cd/export пользователя (достаточно выполнить {interpreter} -u {quoted} без exit).
   * В EvalTool::schema() задокументировано timeout ... default 120, тогда как engine.rs (DEFAULT_EVAL_TIMEOUT_SECS) и args.rs фактически используют 30 секунд — модель получает неверный контракт.
 * Дефекты цикла ретраев, TTFT и событий в turn_loop.rs:
   * Retry-After не ограничен сверху (backoff = ...max(retry_after)): сервер, приславший большой заголовок, повесит ход в tokio::time::sleep на часы (подтверждает roadmap I-5).
   * DeltaCollector фиксирует first_delta_at до проверки !text.is_empty(), поэтому пустой чанк от провайдера преждевременно проставит ложный ttft_ms.
   * В run_tool_batch ветки truncated, cancelled и steer mid-batch пишут ToolResult без предварительного ToolStarted, нарушая инвариант спаривания событий, задокументированный в execute_call.
   * Отсутствуют ContextOverflow → force-compact → 1 retry и bounded continue для text-only ответа с finish_reason=length (подтверждает roadmap I-1, I-6).
 * Дублирование (и экспоненциальный рост 2^d) details в tools/write.rs#wrap_nested:
   * wrap_nested кладёт inner.details.clone() внутрь entry["details"], а затем вставляет "nested": [entry] прямо в копию inner.details. В результате тяжёлые многофайловые диффы из ast_edit сериализуются в журнал и Binder-parcel дважды на глубине 1 и 2^d раз при вложенных вызовах xd://.
   * Там же код ошибки в entry["error"] форматируется через Debug (format!("{:?}", error.code)) вместо error.code.as_str(), а строка Some(std::mem::take(&mut details)) избыточна.
 * Незажатый cwd в tools/bash.rs:
   * BashTool напрямую заворачивает cwd в строку (cd -- '<dir>' && <cmd>\n) и явно разрешает в schema() абсолютные пути (и не фильтрует ..). После упаковки в строку хост-адаптер уже не сможет пропустить cwd через ContainedRoot без повторного парсинга bash — проверим, как это решено в aragent-android/src/{policy,shell}.rs.
 * Вводящее в заблуждение описание инструмента в tools/web_search.rs:
   * description() предписывает модели: «Never use for known URLs (use read directly)», хотя ReadTool не умеет читать URL (подтверждает roadmap II-8) — это провоцирует модель на гарантированно падающие вызовы read.
 * Асимметрия и пропуск проверки границ в tools/ask.rs:
   * parse_ask_questions не проверяет, что индекс recommended попадает в 0..options.len() — отрицательные или запредельные значения доходят до UI.
   * В format_ask_answers при 1 вопросе возвращаются и selected_options, и custom_input, а при ≥2 вопросах (функция one) наличие custom_input молча отбрасывает selected_options.
 * Преждевременный Policy::Ask на нелегальный вызов в tools/ast_edit.rs:
   * validate() принимает внутреннюю форму {"op": "resolve"|"reject", "reason": "..."} без учёта глубины, а execute() отвергает её при ctx.depth == 0. При политике Ask пользователь сначала получит запрос подтверждения на невалидный вызов и только после одобрения увидит ошибку.
 * Опасный дефолт «применить ко всему списку» в todo.rs:
   * Для Block/Unblock отсутствие task и phase даёт ошибку, а для Done/Drop/Rm — todo_task_targets и remove_todo_tasks молча применяют операцию ко всем задачам всех фаз (случайный {"op": "rm"} без цели очищает весь план).
 * Дрейф контракта offset в tools/read.rs:
   * schema() объявляет "offset": {"type": "integer", "minimum": 0} (0-based, как и MemoryWorkspace в тестах engine.rs), тогда как minimal-agent-router-implementation.md §14 утверждает 1-based — проверим фактическую реализацию в aragent-android/src/workspace.rs.
 * Молчаливое игнорирование опечаток в protocol.rs:
   * Ни одна *Params-структура не помечена #[serde(deny_unknown_fields)]. Для команд с опциональным session_id (turn.cancel, queue.list, queue.drop) опечатка вроде {"sessionId": "s-2"} молча десериализуется в session_id: None и выполнится над активной сессией.
2. Производительность и лишняя работа
 * Двойной парсинг аргументов во всех 13 инструментах: незакрытый пункт фазы 1.4 из decomposition-optimization-plan.md — Tool::validate разбирает и проверяет JSON (включая полные массивы в ask, ast_edit, todo), отбрасывает результат, а Tool::execute разбирает тот же Value заново.
 * Тройное чтение файла в tools/edit.rs: execute читает файл (pre_edit), передаёт в workspace.edit_text (который снова читает файл), а затем ещё раз читает post_edit (до 12 МБ I/O на 4-мегабайтном файле), хотя pre_edit.replacen(old, new, 1) уже детерминированно даёт post_edit (либо edit_text может возвращать (before, after)). Попутно edit_context оставляет \r в CRLF-строках, а numbered_diff его обрезает.
 * Излишняя сериализация web_search и think: оба инструмента не переопределяют concurrency() и наследуют ToolConcurrency::Exclusive, хотя не мутируют workspace. Серия параллельных web_search или последовательность read → think → read принудительно сериализуется.
 * Спорный дефолт hidden = true в tools/glob.rs: противоречит KDoc FileSearch::list_files в ports.rs («Hidden entries are included only when hidden is set») и не упомянут в schema(), при этом дедупликация путей идёт через Vec::contains (O(N^2)).
3. Архитектура, паттерны и типизация (aragent-engine целиком)
| Проблема | Где в крейте | Влияние и целевое исправление |
|---|---|---|
| Нарушение OCP (хардкод 13 инструментов) | policy.rs (PolicyConfig с 13 полями + match в ToolPolicy), args.rs#summarize_tool_capped | Добавление 14-го инструмента требует правок в 3 модулях. Перенести summarize в trait Tool, а PolicyConfig перевести на default: PolicyAction + overrides: HashMap<String, PolicyAction> |
| Загрязнение слоя A (ports.rs) деталями инструментов | ports.rs держит TodoStatus/TodoItem/TodoParams/TodoOp, StagedAstEdit*, ToolProgressBuffer | Смешение стабильных портов с приватными структурами TodoTool/AstEditTool + круговой реэкспорт ports → engine → todo. Вынести типы состояния в todo.rs и tools/ast_edit.rs |
| Толстый ToolContext (21 поле, нарушение ISP) | ports.rs#ToolContext, engine.rs#make_tool_context, tools/ask.rs | cancel_slot прокинут в ToolContext ради одного AskTool (инструмент напрямую дёргает отмену актора); мёртвые поля model (всегда None), outer_approved (нигде не читается) и фиктивный PhantomData<&'a ()>. Заменить отмену из AskTool на флаг/вариант в ToolExecution, убрать мёртвые поля и lifetime 'a |
| Асимметричная типизация протокола | protocol.rs + engine.rs#AppHost::execute | Команды (*Params) и события (AgentEvent) типизированы, а ответы методов собираются руками через json!({...}) (Result<Value>). Из-за этого gen-protocol-dto.py не может сгенерировать response DTO и unit-params для Kotlin. Ввести типизированные *Result и пустые SessionListParams/ModelsListParams |
| Утечка внутренностей в публичный API крейта | lib.rs (pub mod на все 12 модулей + pub use domain::*; pub use ports::*;) | Внутренние args, compaction, context_build, diff, todo, turn_loop открыты наружу, хотя почти всё в них pub(crate). Скрыть внутренние модули за pub(crate) mod |
| Слабая типизация уровня A | domain.rs (SessionId/TurnId = String, Attachment.kind: String, TimelineItem.role/status: String, TurnSummary.status: String), параллельные history + history_seqs | Заменить строковые статусы/роли на уже существующие MessageRole/TurnStatus и новый AttachmentKind, а history + history_seqs объединить в Vec<HistoryEntry> |
| Мелкий техдолг | turn_loop.rs (мёртвая инициализация attempt_started_at), ports.rs (обрыв doc-комментария FileSearch::list_files), ast_edit.rs (truncate_head на константе "No replacements made"), engine.rs (нечитаемый running: Arc<AtomicBool>) | Быстрая зачистка при следующем проходе |
4. Сводка по crates/aragent-engine (зафиксировано в реестр)
 * Что сделано сильно: реальная гексагональная изоляция (0 зависимостей от Android/HTTP/FS), 0 unwrap()/expect() в проде, единый ApiError, однопроходный fold_open_session, Cow<[Message]> + sanitize-once на горячем пути, продуманные инварианты эвизии Binder-parcel и сильные unit-тесты на конкурентность, steer, rewind и xd://-политику.
 * Главные точки доработки перед стабилизацией ядра:
   * P0 (корректность/надёжность): убрать exit $__ec в eval.rs, ограничить Retry-After капом (60 с) в turn_loop.rs, закрыть гонку session.fork поверх живого актора и ранний cancel до валидации в session.rewind (engine.rs), убрать двойную вложенность details в write.rs#wrap_nested, исправить группировку (cd -- ... && { ... }) в args.rs, не проглатывать ошибку append_event в run_queued.
   * P1 (компакция и контракты): доделать Батч I (I-1..I-6, I-8: overflow-retry, cooldown, ContextCompacted не получает Date/Workspace, экранирование </conversation>, фикс first_delta_at, исправление schema() у eval/web_search/read, deny_unknown_fields + типизированные *Result в protocol.rs, фикс call_id-коллизий в folds.rs).
   * P2 (чистота и перф): убрать двойной парсинг аргументов (типизированный ParsedArgs / парсинг один раз), вычистить ToolContext/ports.rs от внутренних структур todo/ast_edit, убрать тройное чтение в edit.rs, добавить prefix/suffix trim перед LCS в diff.rs, открыть Shared concurrency для web_search/think.
Крейт aragent-engine закрыт целиком. Готов принимать следующий кусок — crates/aragent-android (или router-android / Android UI). Если снова будешь слать несколькими пачками, просто напиши «подожди с анализом», и я молча соберу весь крейт перед разбором.
