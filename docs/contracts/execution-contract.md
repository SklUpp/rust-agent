---
title: "Исполнение: контракт runtime (активная поверхность + историческое предложение)"
kind: contract
status: active
date: 2026-11-06
updated: 2026-12-29
domain: runtime
---

# Исполнение: контракт runtime (активная поверхность + историческое предложение)

Статус (2026-12-27): историческая основа (D23/D26/D29/D38/D39/D44/D47/D59/D67/D68/D76/D80–D82; исследования execution/shared-fs от 2026-11-06) сохранена как справочная. Для активного Android-контура rust-agent раздел «Протокол движка и встроенные инструменты (фактическая поверхность)» ниже — действующий контракт, подтверждаемый кодом и `scripts/enumerate-contracts.py --check`; legacy-реализация заморожена. Формулировки «предложение на согласование» относятся только к историческим частям, не к фактическим таблицам активного контура.

**Целевой слой 2026-11-29:** при запуске/восстановлении работа автоматически не начинается и не продолжается; восстанавливается только сохранённое состояние (запросы, сообщения, tool calls, результаты). Отсутствующие данные не выдумываются; специальный пользовательский статус «исход неизвестен» не вводится; уже выполненные инструменты не запускаются повторно. Низкоуровневые `StoreError`/MCP/process `UnknownOutcome` — отдельные факты слоёв, не тождественные целевому восстановлению (`omp-discussion-2026-11-29.md:100-101`). Пункты контракта ниже, ссылающиеся на D47, исторические; контракт не считать действующим target без отдельного согласования.

## Назначение

Один runtime flow для CLI/TUI/headless и всех агентов. Не копировать frontend-specific ToolRegistry или JSONL writers. Не требовать второго loop Rig ради MCP/retrieval. Конкретные Rust signatures/SQL и packaging отложены; ниже контракты поведения, не новые crate-per-type.

## Вызов инструмента

1. Loop завершает сборку сообщения модели, включая все tool-call IDs и аргументы. Session owner ожидает запись сообщения в SQLite. Неполный stream не превращается в подтверждённый вызов.
2. Admission связывает call с agent/task/branch и проверяет опубликованный toolset, trust/policy, аргументы на границе инструмента и бюджеты. Неизвестный/скрытый tool не разрешается через lookup имени.
3. Если нужны очередь, writer lease или другой ограниченный ресурс, вызов ждёт. Cancel до допуска завершает ожидание без старта. Начальная проверка policy не выдаёт бессрочного разрешения.
4. После ожидания admission повторно проверяет cancel/current policy/resource ownership; tool-specific writer проверяет актуальность файлов непосредственно при записи. Между сохранением intent и эффектом deny/cancel также проверяются; внешняя гонка этим не устраняется.
5. Session owner сохраняет intent, затем runtime передаёт исполнение конкретному backend. Intent означает «может быть запущен», не доказанный старт/успех. Если запись intent не удалась, действие не запускается.
6. Backend возвращает outcome либо process handle. Outcome и ссылки на готовые artifacts сохраняются до следующего model request. Ошибка сохранения после эффекта не даёт оснований повторить действие.
7. Для batch сохраняются отдельные IDs/outcomes. Batch не обещает параллельность, атомарность или rollback. Действия, зависящие от результата предыдущего, не запускаются как независимые.

Не вводится пользовательское подтверждение записи или TurnAck. Это обычное await persistence внутри runtime.

## Долгая работа

Background handle описывает runtime-owned работу, а не успешное выполнение команды. Выход процесса обновляет exit/result; завершение ответа родителя ничего не меняет в lifecycle. Ограниченный сбор явно отмечает неполноту; полный вывод не обещается при превышении storage/collection limits.

Живой process handle хранится в памяти; SQLite хранит его идентичность и наблюдённое состояние. PID не служит долговременным удостоверением процесса: после restart возможен reuse. Существование строки БД не разрешает посылать сигнал произвольному PID. Как доказать принадлежность surviving process после crash, требует платформенного backend; пока нет доказательства, состояние interrupted/unconfirmed.

Explicit task stop передаётся дочерней ветви и её процессам best-effort: graceful stop, configurable timeout, затем force. Состояние cancelled и фактический exit процесса различаются. Незавершённая остановка должна быть видна; выполненные эффекты не откатываются. Runtime shutdown имеет тот же cleanup contract; crash не гарантирует cleanup.

## Shell и FS

Один сохраняемый interpreter state на агента, lazy creation предлагается, не навязывается как принятый default. Общий FS root по D82; cwd проекта/isolated workspace не является sandbox. Вызовы, изменяющие одну shell-state, сериализуются; конкурентный вызов не получает молча временную shell без сохранения state, как в донорском fallback. Background process I/O/control не обязаны удерживать interpreter lock всё время жизни процесса; способ запуска/снимка env требует backend proof.

Shell env составляется явно без массового копирования env runtime. Exported shell variables передаются её external children согласно разрешённой execution policy; credentials provider не входят в shell env. Состояние функций/options нельзя без доказанного совместимого моста переносить между Bashkit/brush/native shell. Ошибка `exit` in-process не должна завершать runtime.

В текущем extraction это `state::platform_env`: allowlist (`PATH`, `HOME`, `PREFIX`, `TMP*`, `LANG`, `LC_*`, `TERM`, `SHELL`, `TZ`, `USER`, `LOGNAME`, toolchain roots вроде `VIRTUAL_ENV`/`JAVA_HOME`/`CARGO_HOME`/`GOPATH`, именованные `XDG_*`-каталоги, `PI_MAX_AST_FILES`) применяется и к `AgentContext`-конструкторам, и к overlay-ветке process broker; произвольное имя ключа провайдера не наследуется, явный `ctx.env` caller override сохраняется. `LD_PRELOAD`/`LD_LIBRARY_PATH`/`NODE_OPTIONS` — явно именованная executable-конфигурация для Termux-старта, не sandbox; `SSH_AUTH_SOCK` не наследуется автоматически (credential capability) и добавляется только явным `ctx.env`. `AgentContext: Debug` печатает ключи env без значений. Это фильтрация источника env, не sandbox и не authority (D92).

Bashkit может выполнить встроенный участок, но его jobs ограничены exec и no-spawn моделью. Для настоящих toolchains и dev server нужен process backend; нельзя выдать его гарантии за гарантии VFS. Поведение при недоступности OS-изоляции явно отложено пользователем.

## Запись и integration

Writer ownership координируется между runtime-процессами, не только mutex одного процесса. Каноническая идентичность workspace должна переживать aliases; механизм lease/recovery не выбран. Неизолированный read других проектов разрешён, write — нет без соответствующего владения. Внешние редакторы могут менять файлы независимо: lease не даёт право затирать такие изменения.

Edit, formatter и merge используют один контракт версии и записи. Hashline 16-bit tag не служит строгим version token. В `VirtualWorkspace` commit перечитывает целевую версию непосредственно перед заменой (expected-bytes compare-and-swap на уровне файла); это не даёт транзакции на весь multi-file набор. Multi-file операция не обещает атомарность: prepare-all + последовательный commit с compensating rollback; частичный эффект (включая `rolledBack`/`notRolledBack`) явно сообщается.

Изолированная задача использует snapshot фактических файлов, не обязательный HEAD/index. Integration использует base/current target/worker result, проверяет версию target перед применением и ограничивает recompute. Неразрешённый конфликт сохраняет варианты и владельца ожидания, не делает ours/theirs автоматически. Правки конфликта не становятся новой базой без явного контракта recheck.

## Восстановление

| Durable evidence | Допустимая трактовка |
|---|---|
| Намерения нет | Runtime не должен был запускать действие; внешние независимые эффекты этим не исключаются |
| Intent есть, outcome нет | **Цель 2026-11-29:** отсутствующий результат не выдумывается, специальный статус не вводится; автоматического replay нет. **Историческое:** прежняя трактовка «tool contract определяет reconcile/idempotent replay либо interrupted/unconfirmed» больше не действует как цель |
| Outcome сохранён | Возвращаем сохранённый результат, не повторяем tool ради восстановления диалога |
| Background handle сохранён, exit нет | Не подтверждает живой процесс и не разрешает blind PID reuse |

**Историческое:** безопасный повтор вычисления/индексирования и неизвестный внешний shell effect считались разными контрактами; rebuildable index допускал повторное применение по стабильному key/revision; произвольный subprocess не становится идемпотентным от записи CallId. Целевое восстановление 2026-11-29 не запускает автоматический replay; эти различия сохраняются как факты слоёв, не как целевое правило.

## Донорские срезы

- Rust `AgentLoop`/`ToolRegistry`/scheduler: управление вызовами; admission/resource coordinator придётся дополнить.
- `ProcessBackend`, `ReadSnapshotSink`, `InternalUrlRouter`/`ProtocolHandler`, `ToolApprover`, `AskChannel`: существующие seam, не основание копировать frontend runtime.
- Original Rust shell/edit/isolation engines: перенос адресно; proc/temp/native fast paths требуют отдельной классификации.
- Fork `pi_shell::Shell::{new,run,abort}`: API постоянного состояния; current foreground tool wiring не доказывает его применение.
- Session owner и durable deliveries — собственная интеграция SQLite, не донорский in-memory mailbox.

Подробные pins/source — архив вне git: `docs/archive/research-2026-11-06-execution.md`, `docs/architecture/core-extraction-design.md`, `docs/archive/agent-shared-fs-research-2026-11-06.md`.

## Протокол движка и встроенные инструменты (фактическая поверхность)

Перечисление ниже — факт текущего минимального контура, не предложение: источники истины — dispatch `AppHost::execute` в `crates/aragent-engine/src/engine.rs` и `default_registry()` в `crates/aragent-engine/src/tools/mod.rs`. Сверку с кодом выполняет `scripts/enumerate-contracts.py --check` (шаг docs-lint); при расхождении правятся код или эта таблица, а не отчёт скрипта.

| Метод | Назначение |
|---|---|
| `session.list` | Список сессий с метаданными |
| `session.create` | Создать сессию в workspace по умолчанию и открыть её; возвращает snapshot |
| `session.open` | Закрыть активную, открыть указанную; возвращает snapshot истории |
| `session.status` | Read-only статус активного актора: `{running, turn_id}`; не открывает/не закрывает сессию |
| `session.delete` | Идемпотентно удалить сессию; при lock-ошибке — `Conflict` |
| `session.rename` | Durable-переименование; пустой после очистки title отклоняется |
| `session.fork` | Скопировать журнал источника от `at_seq` и открыть новую сессию, источник не меняется |
| `session.rewind` | Откатить сессию к `seq`: `mode` = `both` (по умолчанию, журнал + файлы), `chat_only` (только журнал), `files_only` (только файлы, журнал не меняется, `mutation_epoch` растёт); возвращает текст точки возврата |
| `session.rewind_preview` | Ограниченный (≤64 КиБ) diff файлов, которые восстановит `session.rewind` из чекпоинта `seq`; `{session_id, seq, diff, truncated, skipped_nested_repos?}`; `skipped_nested_repos` перечисляет вложенные репозитории, пропущенные shadow-снимком (не восстанавливаются), и опускается при пустом списке |
| `session.compact` | Ручная single-flight компактизация активной сессии (вызов во время активного хода — ошибка; повторный вызов при идущей ручной компактизации сериализуется в mailbox актора и выполняется после неё, как правило no-op); `{session_id, compacted}` |
| `turn.prompt` | Принять prompt; в idle выполняется, во время хода ставится в очередь; возвращает `turn_id` |
| `turn.cancel` | Отменить активный turn; идемпотентно |
| `queue.list` | Список queued-steer prompt'ов активного хода |
| `queue.drop` | Удалить queued prompt по `prompt_id` |
| `approval.respond` | Одноразовый ответ по `request_id` на запрос подтверждения |
| `ask.respond` | Ответы на запрос уточнения у пользователя |
| `models.list` | Модели с metadata (context window, display name, owner) |
| `policy.set` | Установить permission-mode пресет (`yolo`/`accept`/`prompt`/`readonly`) на живой policy; неизвестный режим отклоняется |
| `hooks.set_enabled` | Kill-switch всех hook-слоёв активной сессии (`{session_id, enabled}`); выключение пропускает observers/mutators/gates/stream-rules и проектные hooks без изменения счётчиков |
| `hooks.trust` | Явное подтверждение доверия к текущему снимку проектных hooks сессии (`{session_id}`): хост-загрузчик хэширует валидный unbroken `hooks.json` со скриптами и пишет trust под lock; битый/отсутствующий снимок отклоняется; активной сессии нужен reopen, чтобы новый pipeline попал в actor |
| `mcp.list` | Ростер MCP-серверов (`{}` → `{servers}`): доверие, включённость, инструменты, предупреждения; без настроенного хост-порта — пустой список |
| `mcp.set_enabled` | Включить/выключить MCP-сервер (`{server, enabled}`); пустой `server` отклоняется; после мутации реестр инструментов перестраивается и подталкивается активной сессии |
| `mcp.trust` | Подтвердить доверие снимку конфигурации MCP-сервера (`{server, expected_hash}`); пустой хэш отклоняется движком до вызова порта, точное совпадение хэша обеспечивает порт |
| `mcp.refresh` | Перечитать конфигурацию/переподключить MCP-серверы (`{server?}`; без `server` — все); пустой `server` отклоняется; после обновления реестр перестраивается и подталкивается активной сессии |

| Payload | Поля |
|---|---|
| `ContextUsage` | Авторитетные `used_tokens` (последний ответ провайдера), `window?`, `percent?`, `input_limit?`, `max_output_tokens?` и опциональный `breakdown` `{system, tools, conversation, tool_results, summary, estimated:true}` — локальная оценка `chars/4`, не влияет на `used_tokens`/процент; присутствует в снимках `session.create`/`session.open`/`session.fork` и живом `assistant.message.context`; `tools` кэшируется в `roster_latch` до смены ростера, старые payload без поля декодируются |

Встроенные инструменты — в порядке регистрации `default_registry()`, затем хост-регистрируемые (вне `default_registry()`, allow-list в `scripts/enumerate-contracts.py`):

| Инструмент | Назначение |
|---|---|
| `read` | Чтение UTF-8 файла внутри workspace |
| `write` | Атомарная запись UTF-8 файла внутри workspace; перед записью (кроме `xd://`-ветки) снимает скопированные моделью hashline-префиксы `N|`/`N:` |
| `edit` | Замена ровно одного вхождения старого текста в файле (или batch `edits[]`, prepare-all + compensating rollback); в режиме `EditMode::Hashline` принимает mode-gated `{input}` hashline (полный порт OMP TS 18.1.5: `xxh32` tag, PUT/CUT/block/REM/MV, clipboard-регистры per-session, recovery, body-prefix stripping; `PUT >0` удалён, head — `<1`), в остальных режимах `{input}` отклоняется; строго одна форма входа, closed schema |
| `apply_patch` | Вариация `edit` для multi-file патча (не отдельная система; в UI — `Edit` multi-file); канонический `{input}` + постоянный алиас `{patch}` (D6: ровно один ключ, оба даже равные — ошибка), envelope V4A (`*** Begin Patch`/Add/Update/Delete/Move/`*** End Patch`), prepare-all + compensating rollback |
| `bash` | Shell-команда в workspace с лимитами вывода |
| `glob` | Поиск файлов по glob-паттерну; `details.count`/`details.limit`, глобальный лимит по всем корням (`;`-список) |
| `grep` | Поиск по regex в обычных файлах; типизированный `GrepOutput`, глобальные `skip` (по совпадающим файлам) и `limit` по всем корням, `details` с `matches`/`matchingFiles`/`filesSearched`/`skippedUnreadable`/`oversizedFiles`/`cappedFiles`/`limitReached` (2000-file scan cap)/`outputTruncated`/`skip`/`limit` |
| `ast_grep` | Структурный поиск по AST-паттернам; типизированный `AstGrepOutput`, глобальные `skip`/`limit` (окно 50) по всем корням, `details` с `totalMatches`/`matchesReturned`/`filesSearched`/`parseErrorsTotal`/`limitReached`/`skip` |
| `todo` | Phased todo-список многошаговой работы |
| `think` | Приватный scratchpad модели; в чате показывается компактной карточкой `Think` (иконка psychology), не смешивается с thinking-блоком агента |
| `web_search` | Веб-поиск актуальной информации |
| `web_fetch` | Загрузка http(s)-URL в процессе хоста: HTML→markdown (fallback-конвертер `eval_kernel/output.rs`, без новой зависимости), ручной redirect-loop (cap 5), post-DNS SSRF-проверка каждого hop (loopback/private/link-local/multicast/unspecified/CGNAT/metadata/IPv4-mapped IPv6), тело ≤4 MiB; URL-селекторы строк `:N`/`:N-M`/`:N+K`/`:N-`/`:-N`/списки/`:raw`/`:raw:N-M`, превью 300 строк по умолчанию; `details`: `url`, `finalUrl`, `contentType`, `status`, `raw`, `ranges`, `truncated` |
| `memory_edit` | Правка/удаление/инвалидация записи по id (`update`/`forget`/`invalidate`, closed schema; видимость записи проверяется в банке) |
| `session_search` | Подстрочный поиск (без учёта регистра) по всем журналам сессий: потоковый line-capped скан (≤512 сессий, ≤500k строк, свежие первыми), `query`/`limit` (1–100, default 20, clamp); `details.hits[]`: `session_id`/`seq`/`ts`/`kind`/`snippet`; хост-порт `SessionSearchPort`, на Android — `JsonlSessionStore` на `spawn_blocking` |
| `session_export` | Экспорт одного журнала сессии: `session_id`, `format` (`markdown` default|`jsonl`); Markdown — транскрипт по событиям (tool-результаты в fence, обрезка 8 KiB), JSONL — сырые строки событий без заголовка; потолок вывода 16 MiB |
| `reflect` | Синтез ответа из памяти детерминированно из `recall` (без вызова LLM) |
| `recall` | Поиск по памяти (FTS5/BM25 в пределах банков user + текущего проекта); возвращает id/scope/body/context |
| `retain` | Запись факта в долговременную память (closed schema `{items:[{content,context?}]}`); хост-порт `MemoryPort`, на Android — SQLite `memory.db` в app-private каталоге агента (банки user/project) |
| `find` | Ранжированный поиск по файлам/содержимому: `FileSearch::list_files` (gitignore уважается) + `GitPort::files_for_scope` (`git_scope`: all/tracked/changed/staged/diff:<rev>/recent:<N>, default `all`), лексический скоринг + ограниченный RepoMap boost (`pi_ast::map::RepoMapBuilder`, ≤16 source-файлов/≤128 символов); `semantic`-слот отложен (нет embedding-порта/исполнителя в `pi_ast`); `pattern`/`path`/`limit` (1–50, default 20)/`hidden`; `details`: `query`, `scope`, `candidates`, `scanned`, `boosted`, `count`, `results`, `truncated` |
| `ask` | Запрос уточнения или ввода у пользователя в ходе задачи |
| `ast_edit` | AST-переписывание; closed schema `{ops,paths}` (внутренней формы `{op}` нет: неизвестный ключ отклоняется); staging — `StagingStore` cap 4, монотонная generation, stop-on-stale (resolve предпроверяет хэши всех файлов до первой записи); применение/отброс — только прямой диспетч `write xd://resolve|reject` без nested-invoker/policy round-trip |
| `eval` | Python-ячейка (session-mode по умолчанию; stateless fallback остаётся в контракте хоста); stdout/stderr, IPython-магики удалены |
| `task` | Хост-регистрируемый (не в `default_registry()`): запуск изолированного read-only субагента `explorer`/`reviewer` в свежем контексте и в workspace-бандле родителя; `agent_type`/`prompt`/`context` (closed schema); роль-промпт (`prompts/explorer.md`/`reviewer.md`), read-only подмножество инструментов, лимит глубины `MAX_SPAWN_DEPTH=2` (на пределе `task` исключён из subset); модель ребёнка наследуется от родителя (`Explorer` — `fast_model` с fallback на модель родителя, `Reviewer` — модель родителя; `list_models()` только если обе пусты); host-wide семафор `max_concurrent_subagents` с политикой `Reject` (low-RAM Android) / `Queue` (host profile по `HostRamProfile`), вложенные спавны (`depth > 0`) никогда не ставятся в очередь — при занятом слоте возвращают overflow-ошибку; свежий `InMemorySessionLog` для дочернего журнала (не попадает в общий стор); оборванный дочерний ход отдаётся salvage-конвертом `[subagent incomplete: …]`; usage ребёнка записывается synthetic usage-строкой с моделью родителя (суммируется в `TurnFinished.summary.usage`, не раздувает `ContextUsage` родителя) |

### PR 2.3 edit details (один источник для model/UI)

- `edit` replace single success: `path`, `diff`, `firstChangedLine?`.
  `edit` replace batch success adds `entries` (`[{index, applied, error}]`),
  `appliedCount`; prepare failure returns `ToolExecution::failed` with
  `path`/`diff`/`entries`/`appliedCount: 0`/`failedIndex` (no file written);
  commit failure has the batch details plus optional `rolledBack`/
  `notRolledBack`. Single replace prepare failure returns `Err` without
  details.
- `edit` hashline (`{input}`, only in `EditMode::Hashline`; full port of
  fresh OMP TS `@oh-my-pi/hashline` 18.1.5 per
  `status/omp-hashline-reuse-decision.md`, block ops via approved pure
  workspace dep `pi-ast`): success has `path`, `diff`, `perFileResults`,
  `applied`, `failed`, `mode: "hashline"`; commit failure keeps that
  shape plus `rolledBack`/`notRolledBack`; per-file entry is `{path,
  diff, op, isError, errorText}` with optional `firstChangedLine`.
  Prepare failure returns `Err` without details. Payload BOM is
  stripped; body rows are stripped single-pass per OMP TS; seen-line
  guard (40 lines / 512 columns, PR 2.4 tails — row cap 80/wide
  branches, см. ниже) is ported; `enforce_seen_lines=true` fails
  closed for lines not recorded as seen (PR 2.5 minting wired).
- `apply_patch`: success has `path`, `diff` (aggregate), `files`,
  `perFileResults` (same per-file shape), `applied`, `failed`. Prepare
  failure has `path`/`diff: ""`/`files`/`perFileResults` up to the failing
  section (earlier entries marked not applied, failing one carries the
  error)/`applied: []`/`failed: [failing dest]`. Commit failure keeps the
  full shape plus optional `rolledBack`/`notRolledBack`.
- Commit-error semantics: compensating rollback runs in reverse order with
  cancellation disabled; `rolledBack` (bytes and POSIX mode restored) and
  `notRolledBack` appear only when rollback ran or partially failed; error
  text honestly lists rolled-back and non-rolled-back files. Deleted/moved
  files are restored through `Workspace::file_mode` +
  `write_text_with_mode`; `write_text`/`edit_text` retain normal mode
  policy.

### PR 2.4 hooks, TTSR and compaction

- Параллельные `Shared`-вызовы (прогон >1) проходят последовательный
  pre-pass в исходном порядке: L1-мутаторы → `tool.started` →
  проверка id → подготовка → L2-гейты → policy; `Allow` запускается
  конкурентно (окно 4), `Ask` исполняется последовательно в pre-pass,
  `Deny`/ошибка подготовки/блок гейта синтезируются на месте; все
  результаты журналируются через after-хуки и L0-observer в исходном
  порядке под итоговыми (post-mutation) аргументами.
- L3 stream rules (TTSR): совпадение по накопленному тексту/reasoning/
  фрагментам tool-аргументов или по итоговой проекции (`write`
  content, `edit` new/input, `apply_patch` input) прерывает поток,
  журналирует durable `ttsr_injection{turn_id,rules,injection}` и
  повторяет шаг; прерванный шаг возвращается бюджету (`refund_step`).
  Live-событие `AgentEvent::TtsrInjection` несёт только `rules` (без
  текста `injection`; `domain.rs:587-594,1682-1690`, эмиссия
  `engine.rs:3196-3202`). Повтор: `repeat_gap=None` — один раз на
  сессию; `Some(gap)` — снова допустимо после ≥`gap` завершённых ходов
  (`Some(0)`≡`Some(1)`, ≤1/ход; `hooks.rs:157-170,211-218`).
  `reset_buffer()` — no-op (repeat-состояние не трогает),
  `reset_session(session)` — только на rewind/compaction
  (`hooks.rs:428-442`); состояние ограничено 64 сессиями, старейшая
  вытесняется (`hooks.rs:196-198`). Fold: journal-событие
  материализуется в `<system-reminder>` в history+timeline и не
  считается user-сообщением (`ports/history.rs:230-235`,
  `ports/folds.rs:402-421`); journal watermark включает все события,
  включая TTSR (`folds.rs:145-152,562-584`), но live seq
  `ttsr_injection` не продвигает клиентский replay watermark
  (`ProtocolEventDecoder.kt:86-91`, как `SessionRenamed`).
- `ast_edit` staging (D7): `StagingStore` cap 4 (старейший
  вытесняется), монотонная `generation` бампится на
  stage/pop/clear/finish; `finish_resolve(started_generation,…)`
  не воскрешает superseded batch (`ast_edit.rs:18,62-66,114-170,559`).
  Resolve предпроверяет хэши всех файлов до первой записи — любой
  stale/too-large/unreadable → 0 записей, все причины перечислены
  (`ast_edit.rs:468-526`); write-failure сохраняет failed +
  непопытные (`:528-559`); reject — симметричный JSON (`:337-374`).
  Внутренней формы `ast_edit {op}` нет (closed schema отклоняет `op`
  как неизвестный ключ, `ast_edit.rs:231-233`); resolve/reject —
  прямой диспетч write-инструмента (`write.rs:21-23,113-116`).
- Compaction: single-flight RAII `CompactionGuard`
  (`compaction.rs:49-65,296`); вход суммаризатора обрезается с головы
  до 256 KiB символов (`256*1024`, свежий хвост + маркер
  `[earlier conversation truncated for summarization]`,
  `compaction.rs:24,47,84-99`); `max_output_tokens=4096`
  (`compaction.rs:41,356`); при `ContextOverflow` вход уполовинивается
  (хвост сохраняется), повторы — 2 после первого вызова
  (`COMPACTION_OVERFLOW_RETRIES=2`, `compaction.rs:42-44,360-364`);
  модель — `fast_model`, пустая строка откатывается к модели хода
  (`compaction.rs:337-341`, конфиг `engine.rs:81`).
- edit_core hashline tails: `SEEN_LINE_REVEAL_ROW_CAP=80` (2×40;
  `hashline/mod.rs:223`); wide unseen со snapshot — hard reject для
  `:raw` re-read, без snapshot проверяются только wide-якоря
  (>512 колонок, колонки не байты; `mod.rs:227-251,310-320`), reveal
  с ±2 контекстом; write-strip гейтится `numbers_count_up_by_one`
  (`mod.rs:159-175,196`); `is_read_metadata_line` покрывает
  `N-M: ...`, «More lines in…», oversized notice и re-read suffix
  (`parser.rs:1065-1132`); indent (`adjust_indentation`,
  tab↔space) уже в `text.rs:595-599`/`replace.rs:463-467`
  (pre-PR 2.4, только верифицирован).

## Proof до принятия реализации

Нужен runnable smoke с fake backend для orchestration boundaries и настоящими subprocess для lifecycle, не source-text assertions: queued cancel; deny после ожидания; persistence failure до запуска; crash после эффекта до outcome; отдельные cwd/env; долгий процесс после ответа; stop ветви без stop соседа; stale edit и partial multi-file outcome; cross-runtime writer exclusion; dirty/non-Git snapshot integration. Проверки engines на Bionic и тяжёлые builds — CI, не телефон. Часть проверок выполнена CI legacy/Android-контуров (`android-apk.yml`, после консолидации 2026-12-27 единственный CI-workflow; `agent-ci.yml` удалён); живой Termux smoke набора целиком остаётся открытым.
PR 2.4 (`cb93ba5d..665ef4ecee`) и PR 2.5 (`631e69ba..80c6350e` + `8c00d5d3`..`32801670`) закрыты и верифицированы на зелёном CI `52121037351` (`32801670`, APK `~/apk/agent-32801670/agent-app-release.apk`, sha256 `573d95a97bfc9f5389634e02132130f4c69139be5d9c1e155ed493f584ec81ff`): `SnapshotStore` (instance cap 8 MiB/24 MiB по RAM-профилю, `LineIntervalSet`, единый xxh32 `content_tag`, сброс на rewind); минтинг в `read` (только Hashline mode, заголовок `[path#TAG]`, sentinel `NO_FULL_LINE=0`, seen только по фактически выведенным строкам) и post-commit publish в `edit`/`apply_patch`/`write`/`ast_edit` (move сохраняет provenance через `relocate`); `GitPort` в `aragent-android` поверх `pi-vcs` (gix 0.91, сетевые транспорты выключены), read-only инструмент `git` (info|status|diff|log|show|files, Shared, bounded), checkpoint-хук на каждый ход (seq = user seq хода, состояние до хода, `refs/aragent/checkpoints/<session>/<seq>`, HEAD/index не трогаются; untracked не захватываются; unmerged index — отказ); `SessionMeta`/`SessionSummary` аддитивные поля `pinned`/`archived`/`fork_of`/`last_turn_status`; native bionic git ELF (D83): `scripts/build-native-git.sh` + CI job + `GitProvisioning` (dashed helpers, `PI_GIT_BIN`, cacert; mbedTLS по GPL-2.0-or-later). Отложено: undo-лог вне Git (rewind вне репо восстанавливает только журнал), сетевые git-операции через ELF и Keystore-токены для них.
