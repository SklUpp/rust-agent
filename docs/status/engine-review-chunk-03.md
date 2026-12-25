---
title: "Ревью crates/aragent-android — кусок 03"
kind: status
status: active
date: 2026-12-25
updated: 2026-12-25
domain: core
---

# Ревью crates/aragent-android — Кусок 03 (сквозной реестр ревью)

> Сохранено 2026-12-25 по указанию пользователя («запиши это тоже»).
> Текст ниже — дословная сводка внешнего ревью; реализация находок отложена.
> Куски 02a + 02b/c закрывают `crates/aragent-engine`
> (`engine-review-chunk-02bc.md`), этот кусок — `crates/aragent-android`.
> Следующий кусок (не начат): router-android (Go/JNI) или Android UI.

---

Весь крейт crates/aragent-android (32 файла, Кусок 03) разобран полностью и добавлен в сквозной реестр ревью. Соблюдение базовых правил из patterns.md в целом хорошее: в прод-коде 0 unwrap(), единый PoisonError::into_inner, качественные адаптеры paths.rs (ContainedRoot), router/sse/usage.rs (формы A–G), router/tls.rs и eval_kernel/session.rs (RAII BusyLease).
При этом в слое адаптеров обнаружены серьёзные дефекты — от сломанной компиляции на host-таргете и обхода eval-политики до потенциального deadlock’а на 2-поточном Tokio runtime и регрессии аллокаций в новом SSE-парсере.
Зафиксировано в реестр ревью — Кусок 03 (crates/aragent-android)
1. Критические и высокие дефекты (баги, гонки, безопасность)
 * Ошибочный #[cfg]-гейт crate::jni::log_error (ломает host-сборку/тесты):
   * В lib.rs объявлено #[cfg(target_os = "android")] mod jni;, при этом store/blob.rs (resolve_events) безусловно вызывает crate::jni::log_error(...) (а внутри jni.rs даже написана ветка #[cfg(not(target_os = "android"))] pub(crate) fn log_error, которая никогда не компилируется из-за гейта на mod jni).
   * Нужно вынести log_error и sanitize_log_message в отдельный безусловный модуль log.rs.
 * Дыра в eval-политике через IPython-магики runner.py (обход BashAwarePolicy):
   * В policy.rs написано ~450 строк ручного Python-токенизатора, чтобы ловить os.system, subprocess.*, shutil.rmtree("/") и eval(x) в ячейках eval.
   * Но eval_kernel/runners/runner.py#transform_cell до парсинга Python AST транслирует !cmd в __omp_shell(cmd) (subprocess.Popen(..., shell=True)), %%bash\n<body> в /bin/bash -c <body>, а также %pip, %run, %writefile, %load.
   * policy.rs не проверяет ни !cmd, ни %%bash, ни %pip/%run/%writefile/%load: команда !sh -c "rm -rf /" или %%bash\n... проходит с вердиктом PolicyAction::Allow под YOLO в обход и BashPolicy, и eval Prompt-уровня.
   * Дополнительно в runner.py: _resolve_bash() хардкодит /bin/bash (на Android его нет), _process_output_decoder использует errors="strict" (не-UTF-8 байты из !cmd/%pip роняют ячейку), а в _magic_who баг приоритета операторов not callable(value) or hasattr(value, "__class__") (всегда True).
 * Deadlock и голодание 2-поточного Tokio runtime в bridge.rs + approval.rs / ask.rs:
   * Bridge::new создаёт Tokio runtime всего на 2 воркера, а ChannelSink::emit вызывает блокирующий std::sync::mpsc::SyncSender::send() (кап 1024) прямо на вызывающем Tokio-воркере.
   * ApprovalQueue::request и AskQueue::ask вызывают self.sink.emit(...) удерживая self.inner.pending.lock().
   * Если Kotlin-клиент приостановил опрос событий и канал заполнился:
     * emit() намертво вешает Tokio-воркер (вплоть до полной остановки обработки turn.cancel и request());
     * при вызове из ApprovalQueue/AskQueue мьютекс pending остаётся захваченным, и последующий set_foreground(false) (при сворачивании приложения) уходит в вечный deadlock (в отличие от shutdown(), он не дропает receiver).
   * Фикс: либо заменить SyncSender::send на try_send с политикой drop/resync-marker (как на границе Binder), либо вынести sink.emit из-под pending.lock() и не блокировать Tokio-воркеры.
 * Гонки на фиксированных temp-файлах и синхронный FS на Tokio-воркерах (store/, workspace.rs, eval_kernel/):
   * store/meta.rs#write_meta пишет во временный файл с фиксированным именем path.with_extension("meta.tmp") без уникального суффикса. Два параллельных session.list() (или list + open_writer) перетирают один и тот же .meta.tmp и падают на rename (ENOENT). Та же проблема в store/journal.rs#heal_header_file (heal.tmp) и eval_kernel/languages.rs#stage_runner (прямой fs::write в runner-{hash}.py без temp+rename — два параллельных per-call ядра могут прочитать недописанный runner.py).
   * JsonlSessionStore::{create, delete, fork} и AppPrivateWorkspace::write_text (resolve_new_file → resolve_parent_create) и Kernel::start_with_timeout (stage_runner) выполняют синхронные std::fs-вызовы прямо на 2-поточном Tokio runtime без spawn_blocking.
 * Неограниченный канал кадров в eval_kernel/kernel.rs и незакрываемый фоновый task в port.rs:
   * kernel.rs использует tokio::sync::mpsc::unbounded_channel() между read_frames и execute(): быстрый цикл print в Python может бесконтрольно раздуть RAM процесса.
   * В kernel.rs#shutdown фоновые таски reader и stderr_drain не абортятся (только в Drop).
   * В port.rs#ensure_sweeper запускается бесконечный tokio::spawn с Arc<SessionRegistry>, который не останавливается при dispose_all().
 * Подтверждённый дрейф контракта offset в workspace.rs и незащищённый URL в web_search.rs:
   * AppPrivateWorkspace::read_text_sync трактует offset как 1-based (offset.saturating_sub(1)), а aragent-engine/src/tools/read.rs объявляет в JSON-схеме "minimum": 0 (и MemoryWorkspace в тестах engine.rs трактует offset как 0-based).
   * GatewayWebSearch::new не проверяет loopback-ограничение URL (в отличие от RouterConfig::new), не проверяет content_length() до чтения тела и не схлопывает управляющие символы в деталях ошибок (в отличие от router.rs#sanitize_error_detail).
 * Учёт synthetic-сообщений в store/meta.rs:
   * SessionMeta::apply увеличивает message_count и перезаписывает model даже для AssistantMessage { data: { synthetic: true } } (тех же биллинг-строк упавших попыток, которые folds.rs скрывает из таймлайна).
2. Производительность и ресерч переиспользования кода
 * Анти-оптимизация в router/sse/framing.rs («типизированный» envelope поверх Value):
   * ChunkEnvelope и почти все его поля (ChoicesWire, ToolCallsWire, de_delta, de_message, de_function, de_lenient_*) внутри кастомных десериализаторов вызывают Option::<Value>::deserialize(deserializer)? и затем serde_json::from_value::<...>(...).
   * В итоге каждый SSE-кадр проходит многократную десериализацию через промежуточные serde_json::Value (хуже по аллокациям и CPU, чем прямой Value-путь), при этом в файле сохранена и полная копия parse_sse_data_value / parse_completion_json_value (~300 лишних строк). Либо переписать десериализаторы на настоящие serde::de::Visitor без промежуточного Value, либо не держать двойную прослойку.
 * Двойная сериализация на каждый append() в store/journal.rs:
   * JsonlSessionWriter::append на каждое событие (ToolResult, AssistantMessage, TurnFinished и т.д.) делает serde_json::to_value(&event) → blobs.extract_value → serde_json::to_string(&value), хотя extract_value трогает только EventKind::UserMessage с вложениями. Для 99% событий достаточно прямого serde_json::to_string(&event) (и переходить в Value только при UserMessage с крупными вложениями или при line.len() > bound).
 * Холостой парсинг 28 КБ мёртвого prelude.py на каждый eval:
   * В дефолтном per-call режиме Kernel::start на каждую ячейку загружает и исполняет целиком prelude.py (28.4 КБ), скопированный 1-в-1 из pi-agent. Большая часть файла (tool.*, completion, agent, budget, output, local://, parallel, pipeline) на aragent-android неработоспособна (нет host tool bridge) и только тормозит cold-start каждого вызова Python.
 * Повторное декодирование вложений и отсутствие TTL кэшей в router.rs:
   * wire_content заново декодирует base64 не-картиночных файловых вложений на каждом шаге хода (пункт roadmap III-2 остаётся открытым).
   * image_cache и model_windows не имеют TTL/инвалидации: если модель ответила до загрузки плагина/метаданных, негативный результат (false) прилипает на всё время жизни процесса (пункт III-4).
 * Подтверждённые очаги дублирования внутри aragent-android и между крейтами:
   * bridge.rs#parcel_cost — копия aragent-engine/src/domain.rs#json_string_utf16_units.
   * eval_kernel/languages.rs#runner_hash — копия aragent-engine/src/ports.rs#stable_text_hash (тот же FNV-1a 64).
   * approval.rs (ApprovalQueue) и ask.rs (AskQueue) — почти идентичный код (~100 строк каждый); схлопываются в один generic PendingGate<T>.
   * eval_kernel/port.rs#CellCollector делает O(\text{cap}) drain(..cut) на каждый чанк вместо переиспользования уже написанного O(1) BoundedText (VecDeque<TextChunk>) из shell.rs.
   * router.rs#parse_models#positive дублирует router/sse/usage.rs#integral_count.
   * eval_kernel/* целиком продублирован из crates/pi-agent/src/eval/* (при этом внутри session.rs и types.rs остались мёртвые методы/типы: adopt, execution_lease, live, evict, touch, generation, EvalBackendId, EvalLanguage::parse/from_wire, 4 неиспользуемых варианта EvalError).
3. Паттерны, шаблоны и типизация
| Узел | Проблема | Рекомендация |
|---|---|---|
| shell.rs#parse_wrapped_cwd ↔ engine/args.rs | Антипаттерн «упаковка в строку + обратный парсинг»: движок заворачивает cwd в (cd -- '<cwd>' && cmd\n), а PiShellAdapter парсит эту строку обратно ради ContainedRoot::resolve_cwd (хрупко при правке обёртки и цепляет пользовательские команды, начинающиеся с (cd -- '...' &&) | Передавать cwd: Option<&str> отдельным типизированным полем в Shell::exec_with_progress / ShellExecRequest |
| store/journal.rs + store/meta.rs | Копипаста парсера цикла строк (parse_body, truncate_before, compute_meta_parts) и несогласованные политики sync_dir (ошибки let _ = sync_dir(...) глушатся в 7 местах) | Вынести общий итератор строк журнала JournalLineScanner и единый хелпер sync_dir_best_effort с логированием |
| eval_kernel/types.rs | EvalLanguage — одноэлементный enum (Py), передаваемый аргументом во все функции languages.rs как _language | Упростить до явного Python-модуля (либо вынести общий multi-lang крейт aragent-eval для обоих стеков) |
| policy.rs | Асимметрия политики: rm -rf ~ в bash получает Allow (YOLO), а shutil.rmtree("~") в eval — Deny; при этом !cmd/%%bash в eval не проверяются вообще | Явно синхронизировать правила eval и bash и либо отключить shell-магики !/%%bash в runner.py на Android, либо прогонять их через BashPolicy |
| lib.rs | Все 12 внутренних модулей объявлены pub mod (утечка реализации наружу, хотя наружу нужен только Bridge и адаптеры сборки) | Свести публичную поверхность к pub use bridge::Bridge + явно нужным для тестов модулям |
4. Сводка по crates/aragent-android (зафиксировано в реестр)
 * P0 (исправить немедленно):
   * Убрать #[cfg(target_os = "android")] с log_error (вынести в log.rs), иначе store/blob.rs не компилируется на non-Android host.
   * Закрыть обход BashAwarePolicy через !cmd, %%bash, %pip, %run, %writefile, %load в eval (отключить shell-магики в Android-раннере или проверять их в policy.rs).
   * Устранить deadlock ChannelSink::emit (SyncSender::send на 2-поточном Tokio runtime под ApprovalQueue/AskQueue pending.lock()).
   * Сделать уникальными temp-имена в store/meta.rs#write_meta, store/journal.rs#heal_header_file и атомарной запись в eval_kernel/languages.rs#stage_runner.
   * Выровнять offset (0-based vs 1-based) между workspace.rs и aragent-engine/src/tools/read.rs.
 * P1 (производительность и надёжность):
   * Переписать router/sse/framing.rs (убрать Value внутри ChunkEnvelope десериализаторов) или вернуть единый быстрый путь без двойного парсинга.
   * Убрать serde_json::to_value на каждый append() в store/journal.rs (делать только для UserMessage с вложениями или при переполнении).
   * Перевести store::{create, delete, fork}, workspace::resolve_new_file и stage_runner в spawn_blocking; ограничить frames-канал в eval_kernel/kernel.rs (bounded).
   * Урезать prelude.py для aragent-android от мёртвого bridge-кода (ускорит каждый per-call eval), починить errors="replace" в runner.py и добавить loopback-проверку в GatewayWebSearch::new.
 * P2 (чистота и переиспользование):
   * Убрать parse_wrapped_cwd (передать cwd типизированно в Shell), схлопнуть ApprovalQueue/AskQueue в generic PendingGate<T>, переиспользовать BoundedText, json_string_utf16_units, stable_text_hash, integral_count, вычистить мёртвые методы eval_kernel/{session,types}.rs.
Оба Rust-крейта активного контура (aragent-engine и aragent-android) полностью разобраны и записаны в реестр. Готов принимать следующий кусок — router-android (Go/JNI) или актуальный Android UI (android/core/{ui,chat-ui,router-ui} + android/agent-app). Если снова по частям — пиши «Жди».
