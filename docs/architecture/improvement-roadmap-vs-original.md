---
title: "Дорожная карта улучшений относительно оригинала (OMP TS)"
kind: architecture
status: draft
date: 2026-12-23
updated: 2026-12-23
domain: core
---

# Дорожная карта улучшений vs оригинала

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

| # | Что | Где | Эффект |
|---|---|---|---|
| I-1 | Overflow → force-compact → retry шага один раз (`ContextOverflow` дискриминант в ошибках роутера по evidence-паттернам легаси `error_flags`) | `router.rs` маппинг + `turn_loop.rs` | Чинит терминальный InvalidRequest на переполнении контекста |
| I-2 | Триггер компакции: `max(provider_used, Σestimate+system)`; ratio-scaled keepRecent | `engine.rs` компакция | Компакция срабатывает без usage в ответе |
| I-3 | Assistant-boundary cut (+ turn-prefix в summary); оконный summarizer input (`last_context.window`), cooldown при фейле | `compaction.rs` (`select_cut` чистая функция — SRP) | Один длинный ход больше не блокирует компакцию навсегда |
| I-4 | `serialize_for_summary`: подписанные части, кап 2 KiB/tool-result, reasoning + плейсхолдеры вложений, экранирование fence, детерминированный `<files>` | `compaction.rs` (`serialize_for_summary` чистая) | Summary перестаёт терять reasoning/файлы/хвост |
| I-5 | Empty-stop: ephemeral developer-напоминание на ретрае, кап 3; кеп retry-wait 60 с (`Retry-After` сегодня безграничен) | `turn_loop.rs` | Детерминированно-пустой провайдер не жжёт ретраи вхолостую |
| I-6 | Length-truncated text-only ответ: bounded continue ≤2 | `turn_loop.rs` | Обрыв посреди предложения не завершает ход |
| I-7 | Re-poll steer-очереди на stop-границе перед `finish_turn` | `turn_loop.rs` | Поздний steer не уходит в новый ход |
| I-8 | Исключить голову summary из date/cwd-препенда | `context_build.rs` | Summary не получает чужой префикс |
| I-9 | Stats split: `session_stats_active` (после компакционного капа) рядом с lifetime | `ports/folds.rs` | «400 msgs» после компакции перестаёт врать |
| I-10 | `sync_dir` единая политика (7 разбросанных `let _ =` → один враппер) | `store/` | Durability-политика в одном месте |
| I-11 | Footer overflow: priority-drop метрик <~360dp (скриншот: клиппинг) | `ChatTurnFooter.kt` | Метрики не режутся по краю |
| I-12 | Collapsed diff preview = первая изменённая строка ±1 вместо первых 3 | `ToolPresentation.kt` | Свёрнутый edit информативен |
| I-13 | Raw-JSON echo в expanded grep/ast_grep/bash убрать (header уже декларирует) | `ToolPresentation.kt` | Шум на скринах |

## Батч II — инструменты (по ценности)

1. Edit fuzzy/sloppy fallback за швом `Workspace::edit_text`
   (донор — легаси sloppy; hashline — только если sloppy не хватит).
2. Read selectors `:N-M`/multi/`:raw` — чистый парсер.
3. Grep: не тримить context-строки (потеря данных в
   `file_search.rs`) + предупреждение о скипах >4 MiB.
4. `ast_edit`: единый кап ops (16/64 vs 200 — три источника правды).
5. Ask timeout + auto-select recommended (висящий диалог = висящий ход).
6. `read xd://` — генерируемые из реестра доки диспетча.
7. Bash `env` аргумент (ISP: Shell-порт +1 опциональный параметр).
8. Fetch-инструмент (один бэкенд): обещание «use read for URLs»
   сейчас невыполнимо — `read` URL не умеет.
9. Eval: persistent py kernel (донор легаси `eval/kernel.rs`);
   js/rb/jl и `tool.<name>()` мост — reject.
10. Engine details supply для UI: счётчики grep/ast_grep/glob,
    bash `exitCode/wallTimeMs/timedOut`, read resolvedPath,
    thinking `reasoningTokens` (без этого UI-строки 3/7 мертвы).

## Батч III — производительность (measure-first)

| # | Что | Ожидаемый выигрыш |
|---|---|---|
| III-1 | Слияние фолдов открытия сессии в один проход (`ports/folds`: сейчас 7–9 проходов + удержание events+history+timeline ⇒ ~3× payload RSS; 50 MiB журнал ≈ LMK на 2–3 GB) | Пик RSS ~3×→~1×, открытие ~2× быстрее |
| III-2 | Router: прямая сериализация wire без промежуточного `Value`-дерева; не-картиночные вложения — один раз в текст при apply истории (сейчас base64-декод 8 MiB на КАЖДЫЙ шаг) | ~2–3× меньше аллокаций/попытку |
| III-3 | Heal-cursor в sidecar (инкрементальный): открыть пикер после хода сейчас = полный скан журнала; + `parent_session_id` в summary (одной миграцией) | Пикер O(unchanged) вместо O(file) |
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
| V-3 | §14: стабильные id пакетов + `Status:` landed/open; нормативное тело правится на месте в том же изменении, §14 только ссылка | `minimal-agent-router-implementation.md` |
| V-4 | Один канонический Router Interface (state machine, stop/orphan, fingerprint scope, SSE grace/caps, слои retry) — остальные документы ссылаются, не пересказывают | §4.4+§6.4 |
| V-5 | Owners для status-доков, freshness warn (handoff замёрз 2026-12-09), выброшенные пункты планов — в «conscious residue» списки (напр. `validate.rs` не извлечён) | frontmatter `owner:` |
| V-6 | `form:` dimension опционально (reference/explanation/plan/snapshot/ledger) — только на новых/тронутых, без bulk-миграции | lint + конвенция |
| V-7 | `specs/` якоря — на heading-anchors, верификация в lint | `specs/*.yaml` + lint |

## YAGNI-reject (не строить без нового доказательства)

Стратегии компакции как реестр/enum (shake/prune/snapcompact/remote/
handoff), настоящий токенизатор как порт, retry-classifier/credential-
rotation/model-fallback швы, steer modes/asides/interruptible abort,
OMP tree-journal и labels (нет потребителя — гипотетический шов),
gist-share инфра, hashline-движок целиком, patch-mode wire-инструменты,
bash pty/async, eval js/rb/jl + tool-мост, read images/PDF/archive/
sqlite/delimited-recursion, custom tool loading, syntax highlighting
диффов/кода, fuzzy session search, editor shapes, restore токенов в
статус-бар, пустые микро-оптимизации перфа за пределами III-1/III-2 без
замеров. Каждый пункт переоткрывается названным в отчёте триггером.

Связанные документы:
[проект декомпозиции](decomposition-optimization-plan.md),
[минимальная реализация](minimal-agent-router-implementation.md).
