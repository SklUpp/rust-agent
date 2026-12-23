---
title: "Реестр агентов проекта"
kind: status
status: active
date: 2026-12-22
updated: 2026-12-23
domain: core
---

# Реестр агентов

Все субагенты и ревьюеры, работавшие над проектом (2026-12-22).
Транскрипт каждого — `history://<имя>` (или `agent://<имя>` для
последнего вывода). Исследования — read-only scout'ы; реализации —
изолированные срезы (автомердж в `agent/main`, кроме оживлённых через
IRC — те мерджатся вручную).

## Исследования (scout, read-only)

| Агент | Тема | Транскрипт |
|---|---|---|
| BackendUiAudit | Аудит backend/UI (верификация батчей UI) | `history://BackendUiAudit` |
| SteerAndRestore | Steer в текущий ход + восстановление черновика при ошибке отправки | `history://SteerAndRestore` |
| ParallelReadOnlyTools | Параллельные read-only инструменты | `history://ParallelReadOnlyTools` |
| CpaModelsPassthrough | CPA `/v1/models` pass-through (патч 0006) | `history://CpaModelsPassthrough` |
| ToolElapsedTimes | Время выполнения инструментов в заголовках | `history://ToolElapsedTimes` |
| ToolUpdateWiring | `tool.update` стриминг вывода bash | `history://ToolUpdateWiring` |
| QueueVisibility | Видимость очереди (chips, queue.list/drop) | `history://QueueVisibility` |
| HeaderCorruptListing | Corrupt-сессии в листинге | `history://HeaderCorruptListing` |
| ToolImages | Картинки из details инструментов в UI | `history://ToolImages` |
| ContextAssemblyDepth | Сборка контекста (файлы инструкций) | `history://ContextAssemblyDepth` |
| ModelMetadataPicker | Метаданные моделей в пикере (бейджи) | `history://ModelMetadataPicker` |
| UsageDepth | TTFT/длительности/cache-split в статистике | `history://UsageDepth` |
| StreamingToolArgs | Стриминг аргументов инструментов | `history://StreamingToolArgs` |
| RewindImpl | Rewind сессии (исследование + реализация) | `history://RewindImpl` |
| CompactionImpl | Компакция контекста | `history://CompactionImpl` |
| AttachmentsImpl | Вложения в промптах | `history://AttachmentsImpl` |
| ToolsSlice2 | Срез2: web_search/ask/ast_edit/eval | `history://ToolsSlice2` |
| MistySilverfish | Почему eval не находит python3 (PATH/PREFIX); данные для diff в `edit` | `history://MistySilverfish` |
| UnusualOtter | Показ инструментов: текущее vs OMP TS (collapsed/expanded/args/длительность/группы) | `history://UnusualOtter` |
| UnawareTurtle | Логи CPA-роутера (viewer/ротации) + жизненный цикл роутера и ключ (гипотезы H1/H2) | `history://UnawareTurtle` |
| ViciousGazelle | Цепочка подсчёта in/out/cacheRead/cacheWrite от SSE до футера; формулы и расхождения | `history://ViciousGazelle` |
| TragicSparrow | Состав префикса контекста, точки волатильности кэша, происхождение модуля (OMP TS/legacy/с нуля) | `history://TragicSparrow` |
| CourageousBobcat | Глубина инструментов: недокументированные расхождения с OMP TS | `history://CourageousBobcat` |
| PowerfulWoodpecker | Глубина ядра/сессий: недокументированная поверхностность (компакция, журнал, prompt-records) | `history://PowerfulWoodpecker` |
| CuddlyShrew | Механизм вложенности инструментов OMP TS (registry/xd:// /eval-bridge) и шов для нашего движка | `history://CuddlyShrew` |
| PastViper | Модульное переиспользование в OSS-экосистеме (аналоги OMP TS: pi/OpenCode/Aider/Cline/SWE-agent/skills/MCP/OTel) + второй глубокий проход (API-поверхности rmcp/pi/OpenCode/skills, сигнатуры портов) | `history://PastViper` |
| SlightSailfish | Расширяемость OMP TS изнутри (extension points, custom-tools loader, MCP/LSP, trust-модель) + второй глубокий проход (механики) | `history://SlightSailfish` |

Ранние безымянные сессии (батчи 1–28): `history://AttractiveTakin`,
`history://DangerousPlatypus`, `agent://FewCrow`, `agent://OldWhippet`,
`agent://DefeatedFrog`, `agent://MuddyApe`, `agent://UsefulTahr`,
`agent://MagnificentFish`, `agent://OrganisationalReptile`,
`agent://ConsciousCod`, `agent://ConfusedDeer`, `agent://GratefulFish`.

## Реализации (изолированные срезы)

| Агент | Срез | Коммит(ы) |
|---|---|---|
| (slice) | SteerAndRestore (heap) | `46131e9` |
| (slice) | ParallelReadOnlyTools | `4e8b237` |
| (slice) | ToolElapsedTimes / ToolUpdateWiring / QueueVisibility / HeaderCorruptListing | `2772e87`, `117af48`, `6a37b90`, `4327ec9` |
| (slice) | ToolImages / ContextAssemblyDepth / ModelMetadataPicker | `572a2bd`, `205191c`, `9a809bc` |
| (slice) | CPA patch 0006 (модели) | `6aa74f7` |
| (slice) | StreamingToolArgs | `950d4a0` |
| omp/task/UsageDepth | UsageDepth (ручной мердж TTFT+attempt) | `0c49bba` |
| (slice) | Rewind | `8c12727` (мердж `3cd4f16` Tools2) |
| (slice) | Compaction | `e6d70a3` (ручной мердж `705d5dd`) |
| (slice) | Attachments | `ca5e14d` (ручной мердж `d7cc4da`) |
| (slice) | ToolsSlice2 | `9ed874a` (ручной мердж) |
| ResidentialBobcat | Показ инструментов вариант A (UI) | `ea90165` |
| ModernElk | Numbered diff в движке (`edit`/`ast_edit`) | `ffa6df1` |
| SpareBobcat | pi-shell: `$PREFIX/bin` в PATH + eval hint 127 | `db4fffd` |
| ShallowMockingbird | Ключ роутера: stored key при connect + Go fingerprint-restart | `b97e936` |
| PotentialChimpanzee | Логи: ротации lumberjack + timestamp + раскрываемые строки (`:app`) | `cd3aaf8` |
| VitalTiglon | Батч A (корректность инструментов) | `fdeb0c3` |
| MarxistFinch | Батч C (хранилище: журнал/meta/prompt-records) | `e0ad1d4` |
| StraightTurtle | Векторизация глифов (footer/иконки/шевроны) | `5042db2` |
| NarrowFirefly | Фиксы loop/context аудита (retry veto, empty terminal, steer skip, cancel, ask abort, reasoning replay, sanitize) | `75e4198`+`ca6ebf0` (merge `36b9eff`, конфликты разрешены родителем) |
| DueGull | Фиксы wire/SSE аудита (grace, DONE-only, error classes, object args, image gate, Go F10) | `73c8dc5965` |
| IntellectualCrow | Фиксы инструментов аудита (read 1-based, eval 30s, notices OMP, glob/grep/ask/ast/todo) | `6741f3bbb5` |
| YawningBobolink | Фиксы журнала аудита (torn tail, salvage heal, rename, corrupt list, fsync, streaming) | `55a7d877c6` |
| SaltyCaterpillar | Фиксы UI/VM аудита (compaction role, drafts, cold-start, rewind epoch, ask empty) | `fb5773ca44` |
| UnhappyScorpion | Фиксы UI-ревью (stale-batch epoch target, rewind attachments, resync guard) | `a36b964cfa` |
| ArmedAnglerfish | Остаток №1: non-delta drop в stale-batch | `36794b42e1` |
| GrotesqueBoa | Чистка: снят delta-exemption (phantom preview) | `17914f1ad0` |
| GeneralHawk | Фиксы backend-ревью (compile test, corrupt flip, cancel arms, synthetic usage row, windowed CRLF/EOF, sanitize collision) | `f009e72`+`a8ab0ee` |
| StillChimpanzee | Scout: edit diff трасса (write diff отсутствует, edit re-read пропуск) | — |
| SocialistKoi | Scout: отступы/плотность UI vs OMP скриншоты | — |
| MuteSilkworm | Scout: дублирование аргументов/текстов (явное+неявное) по всем поверхностям | — |
| ColdDonkey | Scout: кэш-учёт B1–B6 (context pre-fold, zero-skip, billed usage, compaction usage) | — |
| AestheticMarmot | Scout: eval python (standalone APK без python; легаси-пайплайн осиротел) | — |
| CurvedPrawn | Diff в движке: write overwrite numbered_diff + edit fallback при failed re-read | `07f9393` |
| SpontaneousSloth | UI: дедуп двухсекционная схема + трим отступов + badge + TodoFloatingBar compact | `373a3ac` |
| AtomicHaddock | Eval: PythonProvisioning в agent-app + CI-стейджинг в обоих workflow + env passthrough | `9eabc5e` |
| CasualSquirrel | Кэш B1–B6 фиксы (pre-fold context, normalize_usage, billed usage exits, compaction usage, timeline synthetic) | `5f0dad8` |
| ShyMollusk | Collapsed diff preview (отменён пользователем: «сам бы сделал» — сделано родителем) | отменён |
| (parent) | Collapsed diff preview руками: single take(3), grouped take(2) | `59827f6` |
| HiddenLion | Исследование: монолиты движка (инвентарь секций engine.rs, швы) | — |
| AdverseSquirrel | Исследование: perf hot paths (history clone, estimate, journal) | — |
| CoolFalcon | Исследование: UI/VM/router/store декомпозиция | — |
| UnconsciousSawfish | Исследование: карта ours vs OMP TS, целевая архитектура | — |
| PainfulGuan | Исследование: легаси-паттерны pi-agent/aragent/omp2 (adopt/avoid) | — |

## Ревьюеры (по областям, переиспользуются до сильных изменений зоны)

| Агент | Зона | Вердикты |
|---|---|---|
| ApparentHedgehog | Общий (батчи 32–33, CPA, steer/parallel, audit-remainder) | approve ×5 |
| BatchReviewer12 | Audit-remainder (свежий) | approve + P2 (merge_prompt_records) |
| BatchReviewer013 | Большой аудит-ба́тч (свежий) | approve |
| BackendReviewerA | `crates/**` + `router-android` | approve ×4 (секции → фиксы → A/C → чисто) |
| UiReviewerA | `android/**` Kotlin | approve ×2 (секции; глифы — блокеры импорта + 2×P2 футера, в работе) |
| BroadAlligator | `android/**` аудит-фиксы + пакет жалоб (свежий) | blockers→approve (P2 epoch-гард; +2 микро-фикса, пере-ревью approve ×2); пакет жалоб: approve-with-P2 (first-arg drop) → фиксы `1b7ae24`+`b0d0ab5` → approve |
| MightyCarp | `crates/**`+`router-android` аудит-фиксы + пакет жалоб (свежий) | blockers (compile test, 2×P2, 2×P3) → фиксы `f009e72` → блокер порядка параметров → `5f8bad2` → approve; пакет жалоб: approve (3 P3, synthetic live skip закрыт родителем `32e87ea`) |
