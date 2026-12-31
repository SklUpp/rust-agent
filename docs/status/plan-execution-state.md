---
title: "Состояние исполнения PLAN.md: блоки A–E, дополнения 1–3, остатки"
kind: status
status: active
date: 2026-12-30
updated: 2026-12-31
domain: cross-platform
---

# Состояние исполнения плана

`PLAN.md` в корне — план (норма). Этот документ — факт исполнения поверх
него: что приземлилось (хеши), что осталось, что заблокировано. Датированные
аудиты (`final-audit-2026-12-30.md` и др.) — снимки среза, не живой статус.

## Блоки A–E

| Пункт | Состояние | Ключевые коммиты |
|---|---|---|
| A.1 Токены без `cache_write` (`total_prompt = input + cache_read`) | done | `2be52887` |
| A.2 `step_index` + `TurnSummary` | done | `113ef70b` (engine), `2c6dc998` (Kotlin) |
| A.3 `SkillReader`, 0 `std::fs` в engine, `android-grammars` | done | ревизии Supplement 1 |
| A.4 ScriptedModel delta-скрипты + инварианты | done | `6abff208` |
| B.1 `BandAssembler` (Frozen/Stable/Dynamic/Volatile) | done | `6ffe28d5` |
| B.2 Roster latch + кэш tools по fingerprint | done | `f7f3726c` |
| B.3 Схемы тулов: hashline-ловушка, `todo`-summary, `read`-note | done | `95018434`, `22ec4326` |
| B.4 `prompts/system.md`, steer-текст | done | `40761d6e` |
| C.1 `syntax_check` дельта + CAS re-read skip | done | `522d82cd`, `31114319`, `5a5cba11` |
| C.2 `:outline`, `probe_literal_path`, VFS bounded list | done | `5048c178` |
| C.3 `GitPort::write_tree`, `mutation_epoch`, LoopGuard | done | `db22a24f` |
| C.4 Субагенты PR 4.7a (`TaskTool`, depth 2, salvage) | done | `632fd77d` + Supplement 1 Этап 5 |
| D.1 Футер `in/out/cache_read`, DTO под `step_index` | done | `413926f4` (DTO), ATT-19 п.6 |
| D.2 `Turn → Step` по `step_index` | done | `3ca4850d`, `18494ab9`, `6088e62a` |
| D.3 Визуальные фиксы (`[doc]`, иконки, Find, Write) | done | UI-стек `9299767c…265b2541`, ATT-20 0.2 |
| E.1 `aragent-cli` | done | `6b03dc01`, CI `a26d3ea4` |
| E.2 Рельсы `protected_write` + git rails | done | `29bba2aa`, усилено ATT-19 п.1 и ATT-20 1.3 |
| E.3 `AGENTS.md` + таблица отложенных | done | `0c8e5371` |
| E.3 Контрольный прогон | **in progress** (Фаза 2 ниже) | — |

## Дополнение 1 — Этапы 1–5 (стабилизация)

Done целиком. Этап 5 (reconciliation C.4) приземлён `65011a6e` +
`15f796eb` + `662149cc`; декомпозиция тестов движка завершена
(`ced0a10f`, 14 модулей, 120 уникальных тестов).

## Дополнение 2 — ATT-19 поверх `662149cc`

Done: policy rails (`b8cbcc9f`), LoopGuard/KV/untracked/todo
(`52f61a61`), субагенты (`dd643807`), доки (`f4574569`),
output/pi-ast/syntax (`604b06b8`), Android UI (`f32144bd`),
детект (`de40bd7b`); фиксы `e53ce525`, `9357aac8`, `f92449f5`,
`76a02b6c`, `0b826f8a`, `cd3cf477`. CI `52627285335` зелёный на
`cd3cf477`.

## Дополнение 3 — ATT-20 поверх `cd3cf477`

- Фаза 0: done — 0.1 `5730167a`, 0.2 `3da6a224`, 0.3 `335c35f0`.
- Фаза 1: done — 1.1 `10414932`, 1.2 `8dd53934`, 1.3 `39703783`,
  1.4 `39b12a5e`, 1.5 `f26d49d3`, 1.6 `f515807b`; ревью-фиксы
  `dd47fd1a`, `6d36b5c9`; CI-фиксы `d4738f21`, `5c3b5044`,
  `37f672c6`; публикация CLI-артефактов `0a407c18`, `71362dd6`.
- Гейт Фазы 1: CI run `52636248886` (HEAD `71362dd6`) — **success**,
  все джобы зелёные (cargo test/clippy, gradle, detekt, 16 KB ELF/APK).
- Фаза 2 (E.3): in progress. Бинарь — CI-артефакт
  `aragent-cli-android-arm64` (arm64 Android, запускается в Termux);
  прогон локальный. Endpoint владельца (`api.orcarouter.ai`,
  `orcarouter/free`) вернул 402: free-квота исчерпана, wallet пуст —
  нужно пополнение владельцем. Контрольный прогон выполнен через
  прямой Gemini OpenAI-compat endpoint: сессия создаётся
  (`[session] <id>`), модель отвечает, инструмент `write` исполняется;
  завершение хода вскрыло пропуск `thought_signature` в replay
  tool-вызовов (Gemini-требование, подтверждено curl-roundtrip) —
  фикс `fix(router)` захватом `extra_content.google.thought_signature`
  в парсере/аккумуляторе и эхом в `wire_message` приземлён в этом стеке,
  перезапуск прогона — после зелёного CI на новом HEAD. x86_64-артефакт
  `aragent-cli-linux` — для Linux-хоста; живой smoke в CI —
  gated-шаг при секретах `ARAGENT_E3_*` (секретов в репозитории нет).
- Фаза 3 (бэклог 3.1–3.6): закрыта составом ATT-21 Волн 1–2
  (Дополнение 4): (1) CLI `--json`/`--continue` + approval-превью —
  Волна 2.4; (2) `ModelInfo.input_limit` + резерв — Волна 1.2;
  (3) единый `secrets.rs` + редакция на экспорте — Волна 2.1;
  (4) warn-only omission-детектор — Волна 2.2; (5) exact-cycle
  capped ≤2 — Волна 1.4; (6) pre-pass компакции — Волна 1.3
  (projection-only схлопывание superseded read внутри
  `compact_history`; замеров `tool_result` не потребовалось —
  объём ограничен маркером, журнал не мутируется).
- ATT-21 Волна 2 (secrets/omission/outline-find/CLI): выполнена,
  WAVE SHIP свежего reviewer; Волна 3 (Approval tiers:
  `AllowAlways`+кэш паттернов после `protected_write`-пересчёта,
  `DenyWithFeedback`, tier/origin на wire, Kotlin-карточка с
  «Разрешать всегда»/причиной/Dismiss/Stop): выполнена, WAVE SHIP
  свежего reviewer.
- ATT-21 Волна 4 (drill-in): выполнена — 4.1 персистентные
  parent-linked child-сессии в общем SessionLog (каскадное удаление,
  `child_session_id` в details task-инструмента), 4.2 Kotlin drill-in
  (task-карточка → стек сессий → плашка родителя); WAVE SHIP.
- ATT-21 Волна 5 (частично): UI-исследование по свежим скринам
  (референс opencode serve) + первая партия правок дизайнера-агента
  (список сессий/инфо-шит, шторка с недавними сессиями, диагностика,
  диалог ключа провайдера) — ревью SHIP, детект/ktlint зелёные.
  Остаются: остальные UI-полировки из списка исследования, дымовой
  прогон на устройстве, E.3-контрольный прогон.
- Дополнение 5 — ATT-22 (комплексная доводка поверх `42334c1b`):
  волны 1–4 — done; волна 5: 5.1–5.3 — done, 5.4 — только мокап
  (реализация остановлена владельцем; вход — сайдбар), 5.5 — outline
  и salvage usage done, fd lazy уже реализован, artifacts scan
  отложен до дизайна порта; 5.6 (E.3/Device Smoke) — гейт квоты
  эндпоинта и живого устройства, `PLAN.md` Дополнение 5.
  Волна 1: 1.1 `23311971` + `9fceab59`; 1.2 `fc415ba9` + `63f5842f`;
  1.3 `0395488f` + `1b73f84b`; 1.4 `a7215e41` + `ce7528db`.
  Волна 2: 2.1 `92e59831` + `3303dab6`; 2.2 `fb7e5464` + `4ddaa130`.
  Волна 3: 3.1 `6b6878d3` + `4cf028cd`; 3.2 `32fb581b` + `320fc701`;
  3.3 `3f83f688` + `d13326a3`.
  Волна 4: 4.1 `97ab2bee` + `675caf49`; 4.2 `358d80ae` + `71e8bd90` + docs-синхронизация
  и bucket-тесты `formatRelativeAge` (этот коммит).
  Волна 5: 5.1 `4550751c`; 5.2 `bc50949d`; 5.3 `7c47a6ad`;
  5.5 outline `e9cfed9e`, salvage `cc9c5e0e`.
  Директива владельца: кнопки — иконками (`contentDescription` —
  текстом), без текстовых подписей; документированное исключение
  Q1 (текстовые кнопки `ApprovalCard`/`AskSheet`) — см. раздел
  «Решения владельца Q1–Q3» ниже.
  Закрыт P3 `InMemorySessionLog::fork`: тест-дубль в коде называется
  `MemorySessionLog` (`crates/aragent-engine/src/engine/tests/harness.rs:166`),
  его `fork` фильтрует `event.seq <= at_seq` без валидации
  (0/вне диапазона молча обрезаются); продакшн `JsonlSessionStore::fork_sync`
  (`crates/aragent-android/src/store.rs:291`, проверки 320–336) отклоняет
  `at_seq = 0` и `at_seq > max_seq` с `InvalidRequest`. Расхождение только
  в тест-дубле; поведение продакшна корректно, Rust в срезе не менялся.
- ATT-24 (полная доводка UI/UX, `PLAN.md` Дополнение 6) — волны
  1.1–4.2 — done (все SHIP; компиляция и тесты подтверждены CI,
  см. ниже); волна 5 — docs-sync трёх файлов выполнен, чеклист
  приёмки: 7 PASS, 2 PENDING (360dp+1.3x, обе темы — визуальные
  проверки на устройстве); CI — run `52782231176` на `0551ae15df`:
  success (Rust, Gradle compile/tests, detekt, ktlint, lint, APK).
  1.1 включает фикс
  `Some(128)`: exit-сообщение
  `crates/aragent-engine/src/tools/bash.rs:241` —
  `format!("command exited with code {code}")`, тест `bash.rs:411`
  проверяет `!error.message.contains("Some(")`.
  Хеши (каждый проверен `git cat-file -t` = commit):
  1.1 — `17259119`, `57d90635`, `79358561`;
  1.2 — `8f718c76`, `3c0799a5`;
  1.3 — `a4c05752`, `d3b3abf2`;
  2.1 — `66e3e83b`, `f50cc28d`, `8444ca62`;
  2.2 — `aa8b5337`;
  2.3 — `fdd0e1af`, merge `29414adf`, `75f1d8de`, `69276624`;
  3.1 — `623e1337`, `168c93cc`;
  3.2 — `4aa30e9b`, `83f9b1cc`;
  4.1 — `749842ad`, `5950b37a`, `b61b8fa3`, `ea96a720`, `6f8c45d3`;
  4.2 — `2568d6a1`, merge `0615f229`;
  detekt baseline — `b591dc93`; compile-фиксы — `4fc5cddc`, `c3468684`,
  `f58e1735` (FAB AnimatedVisibility в ColumnScope).
  Docs-sync волны 5 (эта правка): `pr-d-interface-rules.md` — раздел
  ATT-24 переведён в факт по коду волн 1.1–4.2 с зафиксированными
  отклонениями/открытыми пунктами; `PLAN.md` — статус Supplement 6
  и нерешённые пункты (владелец pending); этот файл — хеши, чеклист
  и отклонения. Ранее выполненная docs-синхронизация `a8c001f9`
  (design-system §§6/8/9/12, chat-containers, minimal-agent) —
  по отдельному поручению владельца вне объёма волны 5, в силе.
  Отклонения/интерпретации плана (факт по коду):
  - `⋮` у ассистента: меню «Копировать как текст» (strip-markdown
    в буфер обмена) + «Ответвить отсюда» (fork) — по решению
    владельца 2026-12-30; `??Ответвить` снят, `Fork` привязан к
    существующему ресурсу `message_branch_here`.
  - `MessageActionBar` — верхний бар в слоте TopBar (заменяет его на
    время выбора сообщения), кнопки только иконками с текстовым
    `contentDescription`; выделение — модальный лист
    `MessageSelectionSheet`.
  - FAB `[↓]`: «>240dp/>1 экрана» — `min(240dp, viewportHeight ленты)`
    (`scrollFabThresholdPx`, `ChatScrollPolicy.kt`).
  - TopBar: ctx-бар доли `context_window` с мин. видимым риском 2dp;
    деление cache/fresh оценочное (последний
    `cacheReadTokens/usedTokens`); кнопка сжатия — контурный
    `AragentIcons.Outlined.ServerStack` (стек серверных блоков,
    по решению владельца); scrim — hairline + 10dp fade
    (`TOPBAR_SCROLL_SCRIM_HEIGHT`) при `canScrollBackward`.
  - `SyntaxHighlighter`: палитра — 4 роли и 4 фактических оттенка
    (keyword 100% + SemiBold, plain/идентификаторы
    88%, string/number 72%, comment 48% — ATT-32 волна 1.2); подсвечиваются
    Read/Write, диффы и `input` у Bash/Eval,
    вывод прочих инструментов (включая stdout) — plain без языка;
    синхронный `CodeHighlight` удалён.
  - `CodeBlockCard`: шапка/тело по ролям
    `codeBlockHeaderColor`/`codeBlockBodyColor` (AMOLED:
    `surfaceContainerLowest`/`surfaceContainerLow`, Light:
    `surfaceContainerLow`/`surfaceContainerHigh` — инверсия); в AMOLED шапка темнее output и светлее чата
    (`#0E0E11` / `#17171C` / `#000000`), в Light — инверсия
    (`#F2F2F2` светлее `#E8E8E8`).
  - `FullViewSheet`: заголовок `%1$s · %2$s` (`tool_full_view_title`)
    — разделитель `·`, а не вертикаль; `SelectionContainer` остаётся
    в самом листе (не в ленте).
  - Иконки файлов (добавка ATT-25/26): конфликт §1.1 (контурный лист
    везде) с добавкой «по примеру VS Code» разрешён владельцем в
    пользу добавки для шапок файлов; пилюли остаются контурными.
    vscode-icons арт — CC BY-SA 4.0, запрещён; аналоги MIT:
    Material Icon Theme, Catppuccin (проверено по `LICENSE` в
    репозиториях-источниках). Набор рисует отдельный дизайнер-агент
    (MIT-векторы или оригинальные), прежний `FileIcons` удалён как
    осиротевший (`307d1864`).
  - Разделителя ходов нет (правка владельца 2026-12-31): между
    ходами только верхний отступ `md` у старта хода.
  - Ложное `Прервано` (2.1): исправлено в движке (`folds.rs`, ход с
    завершённым ответом на `fork_boundary` → `completed`; тест
    `fork_boundary_completed_answer_folds_completed_not_interrupted`),
    не в `TimelineProjector`/`AgentChatViewModel`, как предполагал план.

**ATT-24 — чеклист приёмки волны 5 (`PLAN.md` Supplement 6):**

| Пункт | Проверка | Результат |
|---|---|---|
| `AssistantMessageFooter` | `rg -n "AssistantMessageFooter" android -g '*.kt'` | PASS: 0 совпадений |
| Плавающие `↗` | `rg -n "↗" android -g '*.kt'` + `rg -n "OpenInNew" android -g '*.kt'` + вызовы `ScrollableBlockBody`/`OutputBlockSlot` | PASS: 1 совпадение — комментарий `ChatToolCards.kt:567` («No in-body ↗»), использований нет; `OpenInNew` в шапках (`ToolContainer.kt:758,779`, `ChatToolCards.kt:927,3403`), тело `BlockViewerButton` (`BlockContainers.kt:498`) недостижимо при null-callbacks, определение глифа — `AragentIcons.kt:97` |
| `UserMessageActionsRow` | `rg -n "UserMessageActionsRow" android -g '*.kt'` | PASS: 0 совпадений |
| `SelectionContainer` вокруг `LazyColumn` ленты | `rg -n "SelectionContainer" android/agent-app/src/main/kotlin/dev/aragent/agent/AgentChatScreen.kt android/core/chat-ui/src/main/kotlin/dev/aragent/core/chatui/ChatTimelineComponents.kt` | PASS: 0 совпадений; остаётся не в ленте: `FullViewSheet.kt:409`, `MessageActionBar.kt:276`, `RichContent.kt:389`, `RichContent.kt:84` (`MaybeSelectableContainer`), `AgentSheets.kt:2229,2260`, `ChatToolCards.kt:3500`, `StatusComponents.kt:233` |
| `Some(` в exit-сообщениях | `rg -n 'format!.*Some\(' crates -g '!crates/vendor/**'` + `rg -n "command exited with code" crates/aragent-engine/src/tools/bash.rs` | PASS: 0 `format!` с `Some(`; `bash.rs:241` — `format!("command exited with code {code}")`; тест `bash.rs:411` |
| Захардкоженные `#000/#FFF` в новых файлах | `rg -n -e '#000' -e '#FFF' -e 'Color\(0x' -e 'Color\.Black' -e 'Color\.White'` по 7 новым файлам (`ToolContainer.kt`, `ToolMetaPills.kt`, `SyntaxHighlighter.kt`, `FullViewSheet.kt`, `MessageActionBar.kt`, `ContextUsedPopup.kt`, `ComposerPanel.kt`) | PASS: 0 совпадений |
| 360dp + 1.3x | живая проверка не выполнялась; unit-уровень: `ChatTurnFooterMetricsTest.selectKeysHidesSpeedFirstUnderWidthPressure` | PENDING (визуально — CI/устройство) |
| Обе темы (AMOLED + Light) | живая проверка не выполнялась; код: 0 хардкод-цветов в новых файлах (строка выше) | PENDING (визуально — CI/устройство) |
| CI (Rust + Gradle + detekt + ktlint) | GitHub Actions run `52782231176` на `0551ae15df` | PASS: success (все джобы зелёные); предшественники `52777941485`/`52776244680` — failure компиляции, закрыты `c3468684`, `f58e1735`, `0551ae15df` |

Итог чеклиста: 7 PASS, 0 FAIL, 2 PENDING (живые визуальные проверки).

## Дополнение 9 — ATT-27 Фаза 2 (2026-12-31)

- 2.3 storage/memory/vcs/shell/CLI cleanup: done — `artifacts.rs`
  (стартовый свип сирот `artifacts/<sid>`, LRU только неактивных без
  `pin`, `AtomicU64` трекер размера), `store/blob.rs` (свип
  `.gc-*`/`.evict-*` старше grace, `evict_to_budget` на dedupe-hit
  overflow), `eval_kernel/languages.rs` (чистка старых `runner-*` +
  свип `.aragent-tmp` >24ч), `memory_store.rs` (recall без
  `UPDATE access_count`, DEFERRED, TTL-batch cleanup,
  `auto_vacuum=INCREMENTAL`, `wal_checkpoint(TRUNCATE)` на Drop),
  атомарный `<ref>.lock` в pi-vcs
  `mutate.rs` + чистка `refs/aragent/checkpoints/<sid>/*` через
  `GitPort::dispose_session` на `session.delete`,
  `BoundedText` head+tail (ceil boundary, точный omitted bytes),
  CLI `ask` переспрос multi-select, осиротевший
  `packages/coding-agent/` удалён (rg по коду: 0 живых ссылок).

## Решения владельца Q1–Q3 (2026-12-31, ATT-30)

- **Q1 (icon-only):** текстовые кнопки `ApprovalCard`/`AskSheet` —
  документированное исключение (см. `pr-d-interface-rules.md`).
- **Q2 (Hooks/TTSR):** вне Фаз 1–2; Фаза 4 — единая система
  agent + project hooks с полным SHA-256 trust (PLAN.md §0 Q2, §4/4A).
- **Q3 (checkpoint GC):** сейчас — страхующий `<ref>.lock` +
  чистка на `session.delete`; полная GC-политика и Shadow Git —
  Фаза 4. Источник решений — PLAN.md §0.
- **Config-запись без `toml_edit` (осознанный компромисс):**
  `config.patch` сливает патч в существующий файл по секциям:
  нетронутые секции сохраняются verbatim (комментарии целы),
  затронутые перестраиваются построчно (sibling-ключи целы,
  комментарии на перерендеренных строках нормализуются).
  `toml_edit` в `Cargo.lock` не добавляется; полный комментарий-
  сейф путь — отдельной зависимостью при необходимости.

## Отложенные модули

Не начаты и не планируются без решения владельца (таблица PLAN.md §6 —
единственный источник; здесь только синхронный перечень):
`aragent-mcp`, `5.4 All files` / `C6` in-file find, `aragent-host`,
`aragent-daemon`, `aragent-ssh`, `aragent-codegraph`, `Hash-Todo`,
PR 4.7b, `memory.allow_from_external_content`, доп. грамматики,
UI-троттлинг 1000+ tok/s, `hooks.soft_double_remind`, расширение
`EmbeddingPort` на `session_search`/URL. `SettingsCatalog`/`AutoProfile`
в PLAN.md §6 отсутствуют — в коде их нет, как и в плане.

## Унаследованные P3-риски (не блокируют)

- `outline_code`: bracket-aware skip приземлён (`e9cfed9e`); остаточный
  риск — raw-строки/char-литералы со скобками в атрибутах;
  per-declaration clone/hash — perf-наблюдение.
- Salvage usage: compaction/synthetic закрыты (`cc9c5e0e`); остался
  TTSR/retry conflation дельт в partial text.
- Stage 2.4: ошибка режима edit может всплыть после approval под Ask.
- Untracked-мутации невидимы для checkpoint tree OID (policy).
- Lazy memory store: `SqliteMemoryPort` лениво открывает один fd на
  время жизни порта (by design; внешних `MemoryStore::open` нет).
- `restore_inactive_rewind_checkpoint` не сканирует artifacts: порт
  умеет `list`, но нет per-artifact delete; сироты после inactive
  rewind недостижимы из оставшегося журнала (ссылки срезаны rewind),
  цена — только storage (design отложен).
