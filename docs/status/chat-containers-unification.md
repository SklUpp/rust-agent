---
title: "Унификация контейнеров чата: нормы UI и план бэкенда (read/bash/edit)"
kind: status
status: active
date: 2026-12-26
updated: 2026-12-26
domain: android
---

# Унификация контейнеров чата

Нормативный + плановый документ по подтверждённым пользователем решениям
2026-12-26 об устройстве тул-блоков чата и разрывам бэкенда, без которых
часть фактов показать нельзя. Краткие нормы оформления продублированы в
`docs/architecture/design-patterns.md` §18; инвентарь facts здесь — полный.

**Цель vs Факт (обязательно читать так).** **Цель** — подтверждённые
решения пользователя ниже; реализация pending, если не сказано иное.
**Факт** — что реально в коде сейчас (цитаты `file:line`); код и тесты —
единственный источник факта. Разрыв «цель — не реализовано» фиксируется
явно (§3), а не выдаётся за работающее поведение. UI не выдумывает
отсутствующие данные: details-зависимые facts рендерятся только когда
бэкенд их отдаёт.

## 1. Цель: нормы контейнеров (подтверждено 2026-12-26)

### 1.1 Связанные контейнеры input/output у тул-блоков

- Тул-блок — **два связанных контейнера**: вход (команда/аргументы/facts)
  и выход (результат). Input — прозрачный (transparent), output —
  `surfaceContainerHigh`; между ними — **общая граница 1dp** (не две
  обводки, не зазор).
- **Свёрнуто**: контейнер команды/facts — одна строка, обрезанная по
  краю (**без ellipsis** — глиф может быть срезан на границе). Никакого
  `…`/`...` вместо обрезанного хвоста.
- **Развёрнуто**: input-контейнер уходит **под шапку на всю ширину**,
  текст переносится (wrap) и скроллится **вертикально**, высота
  ограничена `LocalBlockMaxHeight` (default **280dp**). Настройка уже
  заведена проводкой `LocalBlockMaxHeight` / `AgentChatScreen(blockMaxHeight)`
  — пользовательская настройка появится позже поверх этой проводки.
- **Горизонтального скролла внутри тул-контейнеров нет** — ни у входа,
  ни у выхода (это отменяет прежнее «тела bash/eval — горизонтальный
  скролл без переноса»).
- Иконка viewer **всегда в углу развёрнутого блока**, тач-цель **48dp**,
  открывает `FullScreenDialog` с полным содержимым.
- В карточке **нет stop/status-текста** (ни «остановлено», ни статусная
  строка хода): stop живёт только в композере.
- Статусы тоном/контуром: **pending — приглушён** (dim),
  **running/success — обычный**, **failed / interrupted / benign-skip —
  красный контур** (contour, не цветная заливка).
- Текст **Proposed убирается**: staged diff-контейнеры `ast_edit`
  выделяются warning-тинтом с alpha **12%** вместо подписи «Proposed».

### 1.2 Правила по инструментам

- **read**: счётчик файлов + цели `path:ranges` (путь с его диапазонами
  строк); ranges не прячутся молча в тело.
- **edit**: single — один diff-контейнер; multi-file — по
  контейнеру на файл; статистика — ASCII-токен `+A/-R` (added/removed),
  тем же токеном в шапке и в своём контейнере.
- **ask**: сырой вывод как есть (raw output) + контейнер ответов
  **нумерованным списком**, без заголовка «User answers».
- **todo**: прогресс `done+current/total`; **abandoned считается как
  done**; **blocked — отдельным сегментом**, не смешан с done/current.
- **thinking**: заголовок + **preview первой строки** в свёрнутом виде;
  развёрнуто — полное тело.

### 1.3 Ответы агента

- Специальные блоки ответа агента (code/pre-подобные) — **горизонтальный
  скролл**; обычные абзацы — **wrap**. Это правило ответов агента, не
  тул-контейнеров (§1.1: у тулов горизонтального скролла нет).

### 1.4 Факты: компактный инвентарь (Цель)

Facts — приглушённые meta-токены в шапке после аргументов (§3/§17
design-patterns); пустые/default значения не рендерятся. База «Факт» —
текущая реализация в `ToolPresentation.kt#factsPresentation` /
`headerPartsPresentation`, если не оговорено иное.

| Инструмент | Compact facts (Цель) | Факт сейчас |
|---|---|---|
| `bash`/`shell` | `$ <команда>`; при наличии details — exit/timeout/cancel meta-суффиксы; `timeout` не-default — `<N>s`; `pty`/`async` — голый ключ | Команда — в шапке; details с exit/timeout/cancel бэкенд не отдаёт (§3.2), есть только `ToolRun.isError/errorCode` |
| `eval` | `Eval: <язык> >>> <код>`; `timeout` не-default — `<N>s`; `reset` — голый ключ | Шапка по коду — только язык; код — collapsed input (§3.2 тот же разрыв) |
| `grep` | `<pattern> in <path>`; `<N> matches` (>0); `<N> skipped` (>0, из трейлера вывода); `case:insensitive`, `gitignore:false`, `skip:N`, `context:N`, `limit:N` | Совпадает; счётчики выводятся клиентски из текста, engine totals нет |
| `glob` | `<pattern>`; count непустых строк вывода (>0); relpath если не `.`; `limit:N`, `gitignore:false` | Совпадает |
| `web_search` | `<query>`; `recency` голым значением; эффективный limit (предпочтение `limit` перед `num_search_results`, default 10 скрыт) | Совпадает |
| `ast_grep` | `AstGrep: <pat> <relpath?>`; `skip:N` (>0) | Совпадает; count совпадений в facts нет |
| `ask` | Число вопросов голой цифрой; `multi` если хоть один вопрос multi | Совпадает в facts; тело — см. Цель §1.2 (сырой вывод + нумерованные ответы без «User answers») |
| `todo` | Операция (кроме default `init`) + прогресс | Факт: `done/total` из details; Цель: `done+current/total` + отдельный blocked, abandoned→done (§1.2) |
| `read` | `Read (N files)` + `path:ranges` по целям | Факт: только счётчик в скобках, facts пуст, ranges в теле; multi-target/range-данные бэкенд не отдаёт (§3.1) |
| `edit`/`apply_patch`/`ast_edit`/`write` | Путь; diff-статистика `+A/-R`; staged `ast_edit` — warning-тинт 12% без «Proposed» | Факт: путь + diff-статистика есть; «Proposed» ещё рендерится (`showsProposedDiffSegment`, `tool_proposed`); multi-file batch/per-file фактов нет (§3.3) |
| прочие (generic) | `Имя: <target>` (path/query/url/pattern/command), иначе голое имя; bare scalar facts по whitelist, без `hidden`, без header-declared ключей, без raw JSON при непарсибельных args | Совпадает |

## 2. Цель vs Факт: что уже есть, что pending

- **Цель (§1) целиком pending**, пока не подтверждён кодом/тестами:
  связанные input/output, clip без ellipsis, `LocalBlockMaxHeight`,
  viewer 48dp всегда в развёрнутом углу, красный контур
  failed/interrupted/benign-skip, удаление «Proposed» + тинт 12%,
  `path:ranges` у read, `+A/-R` multi-layout у edit, ask-ответы без
  «User answers», todo `done+current/total` + blocked, thinking
  first-line preview, горизонтальный скролл спецблоков агента.
- **Факт (точки опоры)**: `FullScreenDialog` и viewer-путь в
  `ChatToolCards.kt` уже есть; `ToolRun.isError/errorCode` и
  `isBenignSkip()` (`ChatModels.kt:119`) уже различают benign-skip;
  facts-матрица §1.4 в основном реализована в `ToolPresentation.kt`.
  Это не закрывает §1 — меняет только объём оставшейся работы.

## 3. Факт: бэкенд-исследование (OMP TS vs текущий код)

Источник OMP: pinned `~/omp-work @ 8cff3d48`. Источник фактов по нашему
коду — цитаты ниже; это снимок разрыва, не обещание сроков.

### 3.1 read: OMP кодирует всё в одной строке `path`

- OMP: схема принимает только `path` (`read.ts:531-539`); multi-range
  грамматика — `path-utils.ts:217-283`; предпочтение literal-разбора —
  `path-utils.ts:374-400`; delimited-пути — `read.ts:724-770`,
  `path-utils.ts:794-975`; `displayReadTargets` (`read.ts:541-570`)
  разворачивает строку в список целей `path:ranges` для показа.
- Факт (наш код): `read.rs:61/127/155-172/185` — один диапазон,
  details не отдаётся. Следствие: UI не может честно показать
  multi-range/multi-path `path:ranges` — данных нет, только парсинг
  collapsed-строки.
- **Запланированный срез**: read multi-range/multi-path + details
  (структурированные цели/диапазоны в результате инструмента).

### 3.2 bash: OMP отдаёт details, у нас — только error-флаги

- OMP: details/exit/timedOut/cancel — `bash.ts:347-364,671-768,
  698-705,733-750,1421-1436`.
- Факт (наш код): `bash.rs:64-140`, `shell.rs:312-314` — details с
  exit/timeout/cancel не формируется; Kotlin replay
  (`TimelineProjector.kt:319,332,347-352`) и модель
  (`ToolRun.isError/errorCode`, `isBenignSkip`) восстанавливают исход
  только по error-флагам и эвристикам benign-skip. Следствие: exit-код
  и различение timeout/cancelled в compact facts (§1.4) показать
  нечем — UI их не выдумывает.
- **Запланированный срез**: bash details/exit/timeout/cancel в
  результате инструмента (+ проброс в replay/модель).

### 3.3 edit: OMP — batch, у нас — single + staged ast_edit

- OMP: multi-file edit как batch/apply_patch с `perFileResults` —
  `index.ts:261-373,168-259`, рендер — `renderer.ts:83-117,933-941`.
- Факт (наш код): edit — single (`edit.rs:13-81`, `diff.rs:182-185`);
  `ast_edit` staged (`ast_edit.rs:40-47,164-237,272-345`) — отсюда
  текущий UI-костыль с «Proposed» (§1.4). Следствие: multi-layout
  `+A/-R` по файлам и per-file статусы показать нечем.
- **Запланированный срез**: multi-file edit batch + `perFileResults`.

### 3.4 Открытые решения бэкенда (не выбраны здесь)

- **read scope A/B** — вариант объёма среза §3.1 не зафиксирован этим
  документом; выбрать до реализации.
- **bash**: missing-exit (exit не пришёл — что показываем), cancel,
  timedOut-warning, env.
- **edit**: naming/default и судьба `apply_patch` как имени/пути.
- **ast_edit**: continue-vs-stop при ошибке в batch (продолжать ли
  остальные файлы после первой неудачи).

### 3.5 Вне workspace: абсолютные пути (future)

Сейчас пути строго relative-only: `AbsPath::Reject` для абсолютных.
Future-работа по out-of-workspace absolute-path — отдельный пункт,
в срезы §3.1–3.3 не входит и §1 не блокирует.

## 4. Порядок работ (план)

1. UI-срезы, не требующие новых бэкенд-данных: связанные контейнеры
   §1.1, clip без ellipsis, `LocalBlockMaxHeight`, viewer 48dp,
   удаление «Proposed» + warning-тинт 12%, thinking preview,
   ask/todo-правила §1.2, спецблоки агента §1.3.
2. Бэкенд-срезы §3.1–3.3 (каждый — с решением открытых пунктов §3.4
   своего инструмента), затем facts, которые без них закрыты:
   read `path:ranges`, bash exit/timeout/cancel, edit multi `+A/-R`.
3. UI-правки, зависящие от п.2, — только после того, как код/тесты
   подтвердят новые details; до этого соответствующие строки §1.4
   остаются «Цель», а не «Факт».

## 5. Приёмка

- Каждый пункт §1 подтверждён кодом + тестом (скриншот/CI — по
  процессу проекта); пункты §3 — закрыты срезами §4.2 с явным
  решением §3.4.
- `docs/architecture/design-patterns.md` §18 и §1.4 здесь не
  расходятся; при конфликте приоритет — этот документ по фактам
  инвентаря и этот же §1 по нормам, design-patterns — по токенам/цвету.
