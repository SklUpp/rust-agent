---
title: "Дорожная карта улучшений относительно оригинала (OMP TS)"
kind: archive
status: superseded
date: 2026-12-23
updated: 2026-12-29
superseded_by: "docs/decisions/architecture-decisions.md"
archived_reason: "draft roadmap superseded by recorded decisions (Option B hashline) and the unified plan"
domain: core
---

# Дорожная карта улучшений vs оригинала

> **Superseded (2026-12-27, user decision):** пункты про hashline
> «только если sloppy не хватит» и YAGNI-reject hashline целиком ниже
> устарели: принят полный порт OMP TS `@oh-my-pi/hashline` 18.1.5 в
> `edit_core` (Option B, block ops через одобренный `pi-ast`;
> `status/omp-hashline-reuse-decision.md`, in progress/not landed).
> Отдельный wire-инструмент `apply_patch` + постоянный `patch` алиас
> (D6) решён и реализован в PR 2.3, не «reject».

Исследование 2026-12-23: дельты нашего стека против OMP TS
(`~/omp-work/packages`) и легаси, по шести областям. Каждый пункт
просеян через YAGNI (нет потребителя — reject с триггером
переоткрытия) и SOLID/codebase-design (один адаптер = гипотетический
шов). Полные отчёты: `history://OuterAlligator` (loop/context),
`history://NorthernJay` (tools), `history://EducationalFlamingo`
(wire/providers), `history://CivilKrill` (sessions),
`history://FederalHawk` (UI), `history://DistantCricket` (perf),
`history://VagueHorse` (документация — дополняется).

## Батч I — мёртвые концы и корректность (делать первыми)

> Статус на 2026-12-23: I-7 реализован, I-10 частично; остальные пункты открыты (проверено по коду). Аннотация PR 2.4: дискриминант `ContextOverflow` есть (`domain.rs:35`), summarizer halving×2 landed (`compaction.rs:42-44,360-364`); turn-level force-compact→retry шага по-прежнему tracked (review-registry).
| # | Что | Где | Эффект |
|---|---|---|---|
| I-1 | Overflow → force-compact → retry шага один раз (`ContextOverflow` дискриминант в ошибках роутера по evidence-паттернам легаси `error_flags`) | `router.rs` маппинг + `turn_loop.rs` | Чинит терминальный InvalidRequest на переполнении контекста |
| I-2 | Триггер компакции: `max(provider_used, Σestimate+system)`; ratio-scaled keepRecent | `engine.rs` компакция | Компакция срабатывает без usage в ответе |
| I-3 | Assistant-boundary cut (+ turn-prefix в summary); оконный summarizer input (`last_context.window`), cooldown при фейле | `compaction.rs` (`select_cut` чистая функция — SRP) | Один длинный ход больше не блокирует компакцию навсегда |
| I-4 | `serialize_for_summary`: подписанные части, кап 2 KiB/tool-result, reasoning + плейсхолдеры вложений, экранирование fence, детерминированный `<files>` | `compaction.rs` (`serialize_for_summary` чистая) | Summary перестаёт терять reasoning/файлы/хвост |
| I-5 | Empty-stop: ephemeral developer-напоминание на ретрае, кап 3; кеп retry-wait 60 с (`Retry-After` сегодня безграничен) | `turn_loop.rs` | Детерминированно-пустой провайдер не жжёт ретраи вхолостую |
| I-6 | Length-truncated text-only ответ: bounded continue ≤2 | `turn_loop.rs` | Обрыв посреди предложения не завершает ход |
| I-7 | Re-poll steer-очереди на stop-границе перед `finish_turn` — **реализовано** (`turn_loop.rs`: `absorb_steers` на stop-границе + post-assistant проверка) | `turn_loop.rs` | Поздний steer не уходит в новый ход |
| I-8 | Исключить голову summary из date/cwd-препенда | `context_build.rs` | Summary не получает чужой префикс |
| I-9 | Stats split: `session_stats_active` (после компакционного капа) рядом с lifetime | `ports/folds.rs` | «400 msgs» после компакции перестаёт врать |
| I-10 | `sync_dir` единая политика — **частично**: враппер есть (`store.rs`), места вызова по-прежнему отбрасывают ошибки индивидуально | `store/` | Durability-политика в одном месте |
| I-11 | Footer overflow: priority-drop метрик <~360dp (скриншот: клиппинг) | `ChatTurnFooter.kt` | Метрики не режутся по краю |
| I-12 | Collapsed diff preview = первая изменённая строка ±1 вместо первых 3 | `ToolPresentation.kt` | Свёрнутый edit информативен |
| I-13 | Raw-JSON echo в expanded grep/ast_grep/bash убрать (header уже декларирует) | `ToolPresentation.kt` | Шум на скринах |

## Батч II — инструменты (по ценности)

1. Edit fuzzy/sloppy fallback за швом `Workspace::edit_text`
   (донор — легаси sloppy; hashline — только если sloppy не хватит).
2. Read selectors `:N-M`/multi/`:raw` — чистый парсер.
3. Grep: не тримить context-строки (потеря данных в
   `file_search.rs`) + предупреждение о скипах >4 MiB.
4. `ast_edit`: единый кап ops (16/64 vs 200 — три источника правды; PR 2.4 этим не занимался — `StagingStore` cap 4 — другой кап, не путать).
5. Ask timeout + auto-select recommended (висящий диалог = висящий ход).
6. `read xd://` — генерируемые из реестра доки диспетча.
7. Bash `env` аргумент (ISP: Shell-порт +1 опциональный параметр).
8. Fetch-инструмент (один бэкенд): обещание «use read for URLs»
   сейчас невыполнимо — `read` URL не умеет.
9. Eval: persistent py kernel — **отклонено сужением движка** (`tools/eval.rs`: stateless, persistent kernel сознательно не нужен); пересмотр — только по наблюдаемой потребности в состоянии между eval-вызовами. js/rb/jl и `tool.<name>()` мост — reject.
10. Engine details supply для UI: счётчики grep/ast_grep/glob,
    bash `exitCode/wallTimeMs/timedOut`, read resolvedPath,
    thinking `reasoningTokens` (без этого UI-строки 3/7 мертвы).

## Батч III — производительность (measure-first)

| # | Что | Ожидаемый выигрыш |
|---|---|---|
| III-1 | Слияние фолдов открытия сессии в один проход (`ports/folds`: сейчас 7–9 проходов + удержание events+history+timeline ⇒ ~3× payload RSS; 50 MiB журнал ≈ LMK на 2–3 GB) | Пик RSS ~3×→~1×, открытие ~2× быстрее |
| III-2 | Router: прямая сериализация wire без промежуточного `Value`-дерева; не-картиночные вложения — один раз в текст при apply истории (сейчас base64-декод 8 MiB на КАЖДЫЙ шаг) | ~2–3× меньше аллокаций/попытку |
| III-3 | Heal-cursor в sidecar — **в основном реализовано**: sidecar fast-path (bounded header + агрегаты, пересчёт при несовпадении) есть в `store/meta.rs`; `parent_session_id` есть только в `SessionHeader` (`domain.rs:394-396`) и в `SessionSummary`/store не проброшен; остался инкрементальный heal-cursor | Пикер O(unchanged) вместо O(file) |
| III-4 | TTL/эвикшн двух кэшовых мест (`image_cache`, `model_windows`) + SRP-вынос каталога | Устаревший/фейлящий каталог не пинится навсегда |
| III-5 | `spawn_blocking` для синхронных сканов (2 воркера tokio) — если Tier-1 открытие >~200 ms | Без голодания стрима |

## Батч IV — условные фичи (только с названным триггером)

- Nested `xd://` отображение в UI (supply уже есть в
  `details.nested` — рендерить inner-карточку в write-блоке).
- Per-tool header meta (counts/errors) — после II-10 supply.
- Session export (local, проекция из timeline) — если в UI
  появится точка шаринга; sealed gist-share — reject.
- Read view: номера строк (после проверки, что движок не нумерует).
- A11y: 48dp hit-area карточек, `stateDescription`, одна semantics-
  нода на diff; reduced-motion гейт pulse-анимации.
- `parent_session_id` бейдж + status badge в пикере (если рендерит UI).
- Pin тестами семантику compaction×rewind (resurrection) — дёшево.

## Батч V — документация (аудит `history://VagueHorse`)

Паттерны сети для доков: Diátaxis-формы, durable anchors
(`path#symbol` вместо `path:line`), ADR supersede-механика,
индекс из frontmatter, derive-don't-duplicate. Находки: таксономия
`kind` перегружена (architecture=status-план+reference в одном),
`status: superseded` не используется, `domain: router` декоративен,
индекс линтится substring-проверкой (уже был orphan — этот файл),
README `updated` отстаёт от строк, §14 append-only противоречит
нормативному телу (кап 4 MiB в §4.4 vs 64 MiB в §14; grace;
retry-слои; fingerprint только env-ключ, конфиг-смена — ошибка;
orphan-stop блокирует следующий старт), `path:line` provenance
гниёт (c4-codegraph: `engine.rs:764` vs факт `:1735`), донорные
пути мертвы, `specs/` — вторая нелинтящаяся вселенная.

| # | Что | Где |
|---|---|---|
| V-1 | Durable anchors: lint запрещает `path:line` в live-доках (archive exempt), требует `path#Symbol`; пилот — c4-* | `check-docs.py` + конверсия горячих файлов |
| V-2 | Механический индекс и гигиена дат: `updated >= date`, строки из frontmatter, blurb руками | `docs/README.md` + lint |
| V-3 | §14: стабильные id пакетов + `Status:` landed/open; нормативное тело правится на месте в том же изменении, §14 только ссылка | `../architecture/minimal-agent-router-implementation.md` |
| V-4 | Один канонический Router Interface (state machine, stop/orphan, fingerprint scope, SSE grace/caps, слои retry) — остальные документы ссылаются, не пересказывают | §4.4+§6.4 |
| V-5 | Owners для status-доков, freshness warn (handoff замёрз 2026-12-09), выброшенные пункты планов — в «conscious residue» списки (напр. `validate.rs` не извлечён) | frontmatter `owner:` |
| V-6 | `form:` dimension опционально (reference/explanation/plan/snapshot/ledger) — только на новых/тронутых, без bulk-миграции | lint + конвенция |
| V-7 | `specs/` якоря — на heading-anchors, верификация в lint | `specs/*.yaml` + lint |

## YAGNI-reject — явно, с причиной и триггером переоткрытия

Правило (`yagni` + one-adapter тест из `codebase-design`): пункт
строится только при названном триггере. «Причина» — почему сейчас
нет; «триггер» — наблюдаемое событие, которое переоткрывает пункт.

### Loop/context/compaction

| Пункт | Причина отказа сейчас | Триггер переоткрытия |
|---|---|---|
| Стратегии компакции shake/prune/snapcompact/OpenAI-remote/V2/handoff + enum/registry стратегий | Ноль текущих адаптеров; extension-point ради ничего (OCP-for-nothing); prune к тому же мутирует журналированное — конфликт с append-only fold | Вторая реализованная стратегия с реальным потребителем |
| Настоящий токенизатор (cl100k/o200k) как порт | Новый native-dep на одного потребителя; эвристики (I/9a/9b) закрывают решающую точность | Замеренная доминирующая ошибка cut-point после I-2/9b |
| Halve-and-replan summarizer (полная машина OMP) | Один overflow-retry достаточен; рекурсивный реплан — спекуляция | Третье наблюдённое переполнение (three strikes) |
| Credential rotation / model fallback / usage-limit saga | Нет второго креда, фолбэк-модели и quota-стора ни за одним портом | Теелеметрия: повторные quota-429 на одном ключе |
| Reasoning-only retry-исключение | Вето-на-любой-дельте безопасно; нет доказательства replay-безопасности per-provider | Инцидент/тест: reasoning-only ретраи ошибочно ветятся |
| Steer modes (all/one-at-a-time), asides, interruptible-tool abort, pause gate | Нет продюсера asides, кооперативного cancel-контракта и UI-запроса режимов | Конкретное требование хоста/UI |
| Unexpected-stop LLM-классификатор | Провайдеры не эмитят pause-семантику; лишний LLM-вызов на каждый стоп | Гейтвей реально отдаёт pause-подобные сигналы |
| Dialect/Harmony рендер summary, useless-фильтр, read-selector grammar в summary | Нашего wire/домена эта проблема не касается (нет диалект-рендерера и флага `useless`) | Тест компакции покажет selector-дубли в summary |
| Branch summarization | Нет tree-навигации в сторе (см. sessions) | Появление branching в продукте |
| Skills listing в system prompt (сейчас) | Нужен host/skills-discovery seam — проектировать оттуда, не из промпта | Появление skills-механизма |
| Tool-projected templating промпта, reset-boundary fold | Статический промпт без tool-условной подсказки; линейный журнал без reset | Вторая конкретная ветка промпта |

### Инструменты

| Пункт | Причина отказа сейчас | Триггер переоткрытия |
|---|---|---|
| Hashline-движок целиком | Другой интерфейс (anchored edits), не фолбэк; сначала sloppy (батч II-1) | Замерянный failure rate sloppy недостаточен |
| `apply_patch`/`patch` как отдельные wire-инструменты | Один edit с фолбэком покрывает; лишние инструменты стоят токенов и путают выбор | Модель явно требует patch-форму |
| Bash pty | Нет интерактивного потребителя на headless Android | Интерактивная TUI-сессия в продукте |
| Bash async background jobs | Нет названного застрявшего сценария (dev-серверы) | Конкретный заблокированный воркфлоу |
| Eval js/rb/jl kernels | Нет нужды в не-py ячейках; OMP сам держит rb/jl off | Пользовательская задача на другом языке |
| Eval `tool.<name>()` мост из ячеек | Гипотетический шов: ни один воркфлоу не зовёт инструменты из ячейки | Конкретная оркестрация из ячейки |
| Read images/PDF/archive/sqlite/summary/URL routing | Нет падающего потребителя; vision не гарантирован хостом | Пользователь суёт PDF/URL агенту (URL — в fetch II-8) |
| Read delimited multi-path self-recursion | Модель может N read'ов параллельно (Shared); механизм OMP — для его TUI-группировки | — (UI-группировка закрыта generic-группами) |
| Grep before/after split, column-truncation метаданные, virtual resources | Нет модельно-видимой ошибки от симметричного `-C` | Наблюдаемая путаница модели |
| Glob timeout-partial + mtime-sort notices | Наш walk ограничен и быстр в масштабе воркспейса | Замеренные таймауты на больших деревьях |
| Ast_grep настраиваемый limit | Фиксированный 50 не давал промахов | Реальный усечённый поиск посреди ответа |
| Ast_edit conflict-detect view | Hash-гейт уже fail-safe; UI без инцидента — спекуляция | Инцидент stale-preview |
| Todo ID-адресация | Exact-content addressing работает; rename-фейлов не было | Наблюдаемые rename-ошибки |
| Custom/extension tool loading | Нет кастомных инструментов и sandbox-истории на Android | Появление доверенных кастомных инструментов |
| `convertToToolPayload`, обогащение trait рендерерами/approval | В OMP-чек-ауте такого нет (0 совпадений); потребителя нет, текущий `definition()` проходит deletion test при N=13 | Второй потребитель (напр. renderer-реестр) |
| Зоопарк недостающих инструментов (browser/computer/tts/debug/gh*/lsp/memory) | Ни для одного не назван заблокированный сценарий | Именованная потребность на каждый |

### Wire/providers

| Пункт | Причина отказа сейчас | Триггер переоткрытия |
|---|---|---|
| Bundled models.dev снапшот + `(models, Source, stale)` интерфейс | Нет свидетельства модели в реальном использовании с `context_window=None` от CPA | Пустое окно/контекст-% для реальной модели в пикере |
| `UsageLimit` дискриминант (non-retryable) | Ущерб ограничен бюджетом ретраев; CPA может ротировать креды сам upstream | Лог повторных quota-429 ретраев |
| `reasoning_effort`/`max_tokens`/`cache_control` на проводе | Нет полей в `ModelRequest` и настройки в UI — интерфейс без вызывающих; `max_tokens` дополнительно рискует резать reasoning | Настройка effort в UI или замер `cache_write≡0` у Anthropic-семьи через CPA |
| Rust OAuth целиком | CPA уже проксирует auth; дублирование | CPA не покрывает провайдера |
| Derived cost из `ModelCost` rates | UI-потребителя нет; провайдерный cost уже течёт в usage | Появление cost-бейджа в UI |
| Webpki-каденс/«bad record mac» ретрай-текст | Рутина зависимостей, не архитектура; TLS-транзиенты на loopback-леге невидимы | Наблюдаемый TLS-обрыв на Rust↔CPA |

### Сессии/стора

| Пункт | Причина отказа сейчас | Триггер переоткрытия |
|---|---|---|
| Tree-journal (`parent_seq`+leaf вместо truncation) |Sibling-exploration UX — продуктовый коммит, не неизбежность; journal-миграция с одним адаптером = гипотетический шов | Продукт называет sibling-ответы/навигацию по дереву |
| Labels как события | Нет потребителя (ни picker, ни checkpoint UI) | Именованный UI-потребитель |
| Branch-summary маркер на rewind | Зависит от labels/tree; у rewind семантика — draft-restore, summary читать некому | Появление дерева |
| Sealed gist-share (AES-GCM+relay+obfuscator) | Нет relay-инфры, gist-auth и запроса; 687 строк OMP ради нуля спроса | Продуктовый запрос шаринга + инфра |
| Warning-поле на create/fork RPC при фейле sync_dir | Поверхность без потребителя; внутреннее логирование достаточно | Наблюдаемые потери durability |
| Search-корпус `allMessagesText` в sidecar | Нет full-text поиска; корпус растёт без-bound | Появление поиска по сессиям |
| Compaction-title fallback | Непринятое продуктовое решение (summary — не title) | Решение владельца |
| Расширение `SessionLog` интерфейса (export/branch/labels методами) | Один адаптер (Jsonl) заплатил бы за все; новые возможности — новыми fold'ами (OCP политикой) | Второй реальный бэкенд |

### UI

| Пункт | Причина отказа сейчас | Триггер переоткрытия |
|---|---|---|
| Syntax highlighting diff/read | Цвет gutter уже несёт сигнал; подсветка стоит перфа скролла на слабом телефоне | Жалобы читаемости |
| Thinking pulse-анимация, expand/collapse motion | Полировка без нужды; на слабых телефонах мгновенное состояние правильно (reduced-motion гейт принят отдельно) | Запрос пользователя |
| Клон OMP read-tool-group (per-file code cells) | Generic same-name группировка уже покрывает burst; per-file cells дублируют expanded-карточки | Появление aggregate-мета по жалобам читаемости (supply II-10 открыт: engine `exitCode`/`wallTimeMs`/`resolvedPath`/`reasoningTokens` не эмитит) |
| Fuzzy session search | Substring+recency достаточно для телефонного списка | Жалобы на поиск |
| Переписывание settings на статические defs OMP | Наш catalog-driven глубже; риск — полнота каталога (supply), не UI | — |
| Composer editor shapes / snapcompact превью | Desktop-TUI концепции без телефонной нужды | — |
| Возврат токенов в статус-бар | Info-sheet уже служит; сдержанность бара — фича (restraint) | Перепроектирование статус-бара целиком |
| Bash notice-stripping в UI | Движок не эмиттит exit/wall notices — стрипить нечего | Появление полей в details (II-10) |
| Tap-to-open картинок на полный экран | Low priority без жалоб (borderline YAGNI) | Пользователь не может рассмотреть скриншот |

### Perf/документация

| Пункт | Причина отказа сейчас | Триггер переоткрытия |
|---|---|---|
| Async-инициализация старта | Нет замеров (`StartupBenchmark` есть — мерить раньше) | `Bridge::new` >~50 ms по бенчмарку |
| Fold-during-parse журнала (Tier-2) | Средне-высокий риск при неизвестном выигрыше после III-1 | RSS Tier-1 всё ещё убивает |
| Микро-оптимизации за пределами III-1/III-2 (spawn_blocking, markdown lock, image LRU) | Measure-first: без замеров — спекуляция (YAGNI) | Замер >порога из отчёта perf-scout |
| Полная Diátaxis-перекладка доков (tutorial/how-to/…) | Churn раскладки, ломает все ссылки; проблему чинит дешевле поле `form:` (V-6) | Наблюдаемые сбои маршрутизации читателей |
| Генерация доков из кода оптом | Корпус — решения и леджер; код их не эмитит (генерировать только индекс/якоря — V-1/V-2) | — |
| Переписывание `path:line` в архиве | Замороженные свидетельства; braid exempt point-in-time записей | Только баннер при риске путаницы |

Связанные документы:
`проект декомпозиции` (архив вне git),
[минимальная реализация](../architecture/minimal-agent-router-implementation.md).
