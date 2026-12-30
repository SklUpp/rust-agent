---
title: Chat UI Design System — лента, скролл, карточки, диалоги
kind: architecture
status: active
date: 2026-12-28
updated: 2026-12-28
domain: android
---

# Chat UI Design System

Норматив UI чата (`:core:chat-ui` + `agent-app` лента). При расхождении
с аудит-досье (`docs/archive/ui-scroll-cards-audit-2026-12-28.md`,
`docs/archive/cache-tokens-audit-2026-12-28.md`) действует этот документ;
досье — evidence, не норма.
Границы: заморожены `android/feature/*`, `:app`, `:core:data`,
`:core:native`, `crates/pi-agent`. Пути файлов не кликабельны
(слишком мелкие для тапа) — действия даёт long-press меню карточки.

## 1. Лента и ключи

- Лента хронологическая: `LazyColumn(reverseLayout = false)`,
  строки в порядке выдачи проектора, без `.asReversed()`.
- Ключ строки стабилен на всём жизненном цикле: streaming → finalized
  не меняет key (`message.id` / `tool.id` / `digest-header-<turnKey>`).
- `contentType` обязателен в `itemsIndexed` (Message=user/assistant/
  thinking, DigestHeader, DigestTool, Entry, Footer, TodoBar) —
  переиспользование ячеек без reflow-скачков на 90 Гц.
- Раскрытие карточки растёт строго вниз: всё выше заголовка блока
  неподвижно на том же пикселе. Ручных `requestScrollToItem` на
  тогглах нет; `FoldScrollCompensation` отсутствует.
- Единственный якорный случай: сворачивание блока, чей верх уже выше
  экрана (`offset < 0`) — один раз `scrollToItem(index, 0)`.

## 2. FollowState (состояние доводки к концу)

Три состояния в `ChatScrollPolicy.kt`, чистая функция переходов:

| Состояние | Вход | Выход |
|---|---|---|
| `PINNED_FOLLOW` | старт сессии (scroll к концу), отправка (`turn.prompt`), тап FAB, пользователь сам докрутил до `!canScrollForward`, stick-enter (drag отпущен ≤24dp от низа — `FOLLOW_BOTTOM_HYSTERESIS_DP` в `FollowScrollMachine.kt`; FAB-порог показа — `JUMP_TO_LATEST_THRESHOLD_DP`, 160dp, в `ChatScrollPolicy.kt`) | жест вверх (`onPreScroll available.y > 0`) → `USER_INSPECTING`; меню открыто → `USER_INTERACTING` |
| `USER_INSPECTING` | физический жест вверх (nestedScroll onPreScroll, `available.y > 0f`) | докрутка до `!canScrollForward` или stick-enter → `PINNED_FOLLOW`; отправка/FAB → `PINNED_FOLLOW` |
| `USER_INTERACTING` | открыто контекстное меню или сразу после тапа по карточке | закрытие меню / тайм-аут паузы → предыдущее |

Правила, не нарушать:
- Рост/сжатие контента и любое изменение `viewportHeight` (IME,
  ресайз окна) — системные события: `PINNED_FOLLOW` не сбрасывают.
- Пока `PINNED_FOLLOW`: доводка синхронно `scrollBy(+delta)` по
  `snapshotFlow` (рост нижнего края последнего элемента, смена
  фазы `Tools → Thinking → Text → Footer`, сжатие viewport).
  `animateScrollToItem` на стриминг-чанках запрещён.
- Конец ленты = нижний край последнего элемента:
  `scrollToItem(lastIndex, Int.MAX_VALUE)`, признак конца —
  `!listState.canScrollForward`.
- IME: не дёргать скролл на промежуточных кадрах анимации;
  доводить по стабильному изменению высоты.

## 3. Активность: единственный владелец

Инвариант: в каждый момент не более одного соседнего блока имеет
`isActive == true`. Глобальный `turn.isRunning` карточки не читают.

- `ToolRun` активен ⟺ `status == Running` (пульс/спиннер только там).
- `Actions List` (шапка + внешняя полоса) активна ⟺ в группе есть
  Running-тул. Последний тул завершён → полоса мгновенно `listIdle`,
  даже если ход продолжается (`Размышление` следом).
- `Thinking` активен ⟺ `message.streaming && message.text.isBlank()`
  (этот блок получает reasoning, текст ещё не начался).
- `AssistantText` активен ⟺ именно он получает `assistant.delta`
  (последняя assistant-строка, `streaming && text.isNotBlank()`).

## 4. Анимации (бюджет кадра 11.1 мс @ 90 Гц)

| Поверхность | Политика |
|---|---|
| `FoldVisibility` | Высота меняется мгновенно (без интерполяции 220ms); содержимое — `graphicsLayer { alpha }` fade-in `100ms EaseOutCubic` |
| Шеврон `v` ↔ `^` | `150ms`, `graphicsLayer { rotationZ }` |
| Активная полоса (Actions/Thinking) | draw-only пульс alpha `0.45↔1.0`, `1200ms` reverse, `Modifier.drawWithContent`; угасание в `listIdle` — `180ms` |
| Пульс/спиннер нового ToolRun | показ с дебаунсом `150ms` (Read/Glob за 15–40 мс не мигают) |
| Send ↔ Stop, FAB | `120ms`: `graphicsLayer { alpha; scale 0.88→1.0 }` |
| Reduce Motion | `Settings.Global.ANIMATOR_DURATION_SCALE == 0f` → все длительности `0`, пульсаций нет |

Fade-градиенты — только `drawWithContent` (ноль рекомпозиций при
скролле). Секундные тикеры (`ожидание N с`, live duration) изолированы
в конечные `Text`-листы, не размонтируют карточку.

## 5. Вложенный скролл и softFollow

- Активный `Thinking` (и живые `Bash`/`Eval` в стриминге): внутри
  `ScrollableBlockBody(isActive)` `softFollow = true` по умолчанию;
  рост `maxValue` → `scrollTo(maxValue)`; жест вверх у пользователя
  выключает, докрутка до `maxValue` включает обратно.
- Завершённые карточки (`Bash`, `Eval`, `Glob`, `Grep`, `Read`):
  залипающего вложенного скролла нет — компактное превью до
  10–12 строк + draw-fade снизу; тап открывает `FullTextDialog`.
- Стрим-дельты коалесцируются перед публикацией UI-снимка
  (порядок 50–66 мс) с обязательным flush на границах фаз/конце хода.

## 6. Карточки: пять архетипов и ToolCardSpec

Каждый инструмент — ровно один архетип из `ToolRendererRegistry`
(`ToolCardSpec` декларативно: archetype + фасеты). Новые
`if (canonical == ...)` в `ChatToolCards.kt` запрещены — новый тул
описывается спецификацией, а не веткой рендера.

| Архетип | Инструменты | Тело |
|---|---|---|
| `CodeOutput` | bash, eval | монохромный вывод, structured facts |
| `FilePreview` | read, glob, grep, ast_grep, web_search | список совпадений/строк |
| `DiffCard` | edit, write, apply_patch, ast_edit, xd-apply/reject | +/- строки по файлам |
| `MatchList` | ls, find | список путей |
| `StructuredCard` | ask, todo, think(Note), git, task | семантические фасеты |

### Шапка ATT-24: имя + input + meta pills (supersedes 3-слотовую модель)

Норма с 2026-12-30 — `PLAN.md` Supplement 6 (волны 1.1–1.2),
реализация: `ToolContainer.kt` + `ToolMetaPills.kt`. Прежняя
3-слотовая шапка как модель **удалена** (Слот 1 с иконкой тула,
Слот 3 с `×1`/`[doc] N`); иконка `MatchRing` при этом жива как
глиф grep-групп в теле и в шапке больше не используется.
Правила по тулам из прежней модели не действуют.

- **Слева иконки тула НЕТ.** Имя тула — жирное тусклое
  (`onSurfaceVariant`), рядом главный аргумент обычной яркости;
  `SmartPathText` — единственный `…` (U+2026, никогда `...`),
  всегда сохраняет `basename.ext`.
- **Справа**: мета-пилюли (`ToolMetaPills`: `surfaceContainerHigh`,
  r6dp, без рамки, `tnum`, иконки 12–13dp — `FileSheet`/`SubjectLines`/
  `GrepMatch`/`MemoryChip`/`Folder`; время `Bash`/`Eval` — без иконки
  и без `×1`) + ошибка красной пилюлей одним словом/числом
  (кап ≤2× числовой) + динамическая `↗` **только в шапке** при
  реальном overflow (`TextMeasurer`-замер с учётом пилюль/шеврона)
  + постоянный шеврон. Плавающих `↗` поверх тел нет.
- **Тело** — единый `ToolContainer`: один тонкий бордер
  `outlineVariant` r8dp вокруг header+input+output (без двух карточек с щелью);
  input без фона, всегда wrap; output тональный приглушённый,
  компактный gutter номеров для Read/Write/Edit, плавающая Wrap-иконка;
  ошибки — красный текст на обычном фоне секции. Скролл
  `input`/`output` — настоящий nested (потолки ~120/~232dp,
  перехват жеста только при `maxValue>0` в направлении жеста,
  горизонтальный скролл при `wrap=false`).
- При раскрытии переполненный в 1 строке input целиком переезжает
  в верхний отсек input; шапка+тело — один `item(key=callId)`,
  toggle переводит ленту в `USER_INSPECTING` **до** flip состояния
  (без прыжка доводки).
- Сохраняются из прежних правил только: `xd resolve`/`xd reject` как
  **`Apply AST`**/**`Discard AST`**, `think` как **`Note`** (не
  конфликтует с модельным `Размышление`), Ask-вопрос один раз сверху,
  скрытие 0-счётчиков Todo в теле.

### Проектор и шум

- Все `Todo` внутри одной группы действий схлопываются в один ряд:
  контент/статус — от последнего, `tool.id` и `turnKey` группы —
  от первого (expansion-состояние переживает приход следующего Todo).
- Подряд идущие thinking-блоки без текста/тулов между ними —
  один блок с тонким разделителем шагов.
- Assistant-строка с пустым текстом (и пустым thinking) не эмитится —
  пустых зазоров между дайджестом и `Размышление` нет.

## 7. Контракт ToolDetails (Rust → Kotlin)

Движок-производитель обязан отдавать в `details` (где применимо):

```json
{
  "files": ["..."],
  "count": 0,
  "count_unit": "matches",
  "truncated": false,
  "duration_ms": 0,
  "exit_code": 0,
  "staged": false,
  "summary_badge": "optional short slot-3 text"
}
```

Семантика: `count` без `count_unit` не рендерится; `truncated=true`
→ Слот 3 показывает `N+`; `duration_ms` форматируется единым
форматтером (`131ms`, `2.3s`); `summary_badge` — единственный
канал для кастомного итога, Presentation его не выдумывает из
сырого output. Коалесценция дублей живёт в Presentation/проекторе,
а не в рендере.

**DoD нового инструмента**: (1) архетип в реестре; (2) `ToolDetails`
поля по контракту или явный отказ; (3) шапка и тело по правилам §6
(мета-пилюли, единый контейнер);
(4) тесты Presentation (collapsed/expanded/running/error);
(5) иконка только из `AragentIcons`; (6) ноль новых `if (canonical`.

## 8. Компоновка 392dp, ритм, полосы

- Top App Bar 44–48dp. **Цель волны 3.2:** ctx-бар реальной доли
  контекста и попап `Context used` по тапу (`ContextUsedPopup.kt`
  пока отсутствует). **Цель волны 3.1:** композер — единый 2-рядный
  контейнер в окне с рамкой (цвет рамки планом не задан), 4-state
  индикатор и блок модель+thinking в нижнем ряду (ComposerPanel.kt
  пока отсутствует; сейчас статус-строка `ChatStatusBar.kt` есть).
- `TodoFloatingBar`: плоская полноширинная полоска; **цель волны 3.1 —
  48dp** (в стеке над композером), сейчас 30dp. Hairline `1dp #1F1F1F`
  снизу; скрыта при `turn.finished` или `done == total`.
- Вертикальная полоса группы — **волна 2.2 (приземлено, `aa8b5337`):**
  только вдоль вложенных карточек (не вдоль семантической шапки
  группы), единого цвета (`listActive` пока есть Running-тул, иначе
  `listIdle`).
  Ошибка — компактный красный `×N` в шапке группы; красная внутренняя
  полоса — только у упавшего тула при раскрытии (`2dp`, `verticalInset=0`).
- Ритм: 2–4dp между свёрнутыми тулами внутри раскрытой группы,
  8dp вокруг раскрытой карточки, 12dp между самостоятельными
  блоками ленты. Группа ≥8 элементов при раскрытии — строка
  `Свернуть (N)` внизу.
- FAB `[↓]` — **цель волны 3.1:** переносится в низ по центру над
  доком, показ только при отрыве >240dp / >1 экрана (план задаёт
  только позицию и порог). Сейчас: внизу справа, 36dp, порог 160dp
  (`JUMP_TO_LATEST_THRESHOLD_DP`).
- Turn Footer — **цель волны 2.1:** один сжатый футер под каждым
  ходом; слева только время `HH:mm:ss` без длительности, справа
  `↑in ↓out [cache] скорость` — дословно по плану 2.1 (разделители планом не
  заданы; `·` в футерах запрещены §12 ниже); `tnum`; при нехватке
  ширины первой скрывается скорость, время/in/out/cache не режутся.
  Копирование из футеров удаляет волна 2.3. Сейчас: `ChatTurnFooter`
  склеивает время с длительностью, `AssistantMessageFooter` жив.
  Cache-read: backend-значение хода, без слова «кэш» и без локального
  суммирования; префикс провайдера опускается при совпадении модели.

## 9. Меню, диалоги, листы

- **Цель волны 2.3** (`MessageActionBar.kt` пока отсутствует):
  long-press по сообщению открывает верхний контекстный action bar
  поверх TopBar. Дословно по плану 2.3: пользователь — `[←]
  [Копировать] [Выделить/??Ответвить] [Перемотать без History]`;
  ассистент — `[←] [Копировать Markdown] [Выделить] [⋮]`.
  Содержимое меню `⋮` планом не раскрыто; механика закрытия бара
  планом не специфицирована. Модальный лист выделения одного
  сообщения (Копировать/Цитировать `> ...` в композер) — по плану
  2.3. Сейчас: `UserMessageActionsRow` и `SelectionContainer`
  в ленте на месте. Карточка тула: `Копировать ввод`,
  `Копировать вывод`, `Открыть целиком` — как прежде.
- Хаптик дозированно: `LongPress` на меню; лёгкий `Confirm` при
  отправке, копировании, появлении Approval/Ask.
- Отправка оптимистична: поле очищается и бабл/чип очереди виден в
  том же кадре; ошибка RPC возвращает текст в черновик. Идёт ход:
  пустое поле → `Stop` (с `Остановка…`); текст → `Send (Steer)` +
  чип «В очереди» с `×` (`queue.drop`) над композером.
- `AskSheet`/`ApprovalCard`: сворачивание свайпом вниз в компактную
  полоску (вернуться в 1 тап); акценты — AMOLED-палитра темы
  (без дефолтного Material-сиреневого на radio; активная кнопка
  `Ответ` не приглушена).
- `FullViewSheet` (ATT-24 волна 1.3, supersedes `FullTextDialog`):
  модель `FullViewTab`; шапка — имя тула + путь активной вкладки +
  `[Wrap][Copy][×]` + тонкий разделитель; вкладки multi-file и
  Bash/Eval (Команда/Вывод) с позицией `1/N` (при одной вкладке
  полосы нет), gutter строго по цифрам max-строки, копирование
  только активной вкладки, `wrap=false` по умолчанию для
  Bash/Eval/Git; виртуализация по строкам, без `Note:`-мусора.
- Листы (модель и др.): скролл внутреннего списка не закрывает и не
  двигает лист. Guard — только `onPostScroll`/`onPostFling` с
  `available.y > 0` при списке вверху (поглотить остаток после
  списка); закрытие за DragHandle сохраняется.
- `↗` открытия — **только в шапке** тула при переполнении/обрезке/
  нескольких вкладках (ATT-24 волна 1.2); плавающих бейджей поверх
  тел нет. Тач-цель стрелки — невидимая зона ≥48dp.

## 10. Рознь и проверки

- Ноль raw-путей/кред в model-visible выводах; пути в шапках —
  только `SmartPathText`.
- Каждый блок стандарта покрыт unit-тестом (FollowState,
  isActive-инвариант, turnKey-коалесценция, blank-строки,
  per-tool мета-пилюли, footer cache, sheet guard, walker skip).
- Никаких новых значений без источника: размеры/длительности —
  только из этого документа, токенов темы или существующих
  констант в тех же файлах.

## 11. Диагностика (PR-L): логи, краши, экспорт

Норматив: `docs/archive/master-plan-pr-l-pr-d-2026-12-28.md` §II.
Дословная дельта с unified-планом: `docs/archive/master-plan-pr-l-pr-d-delta-2026-12-28.md`.

- Модуль `:core:diagnostics` (без Compose): один NDJSON-поток на
  процесс (`logs/current/{ui,server-kt,server-rs,router-svc}.jsonl`),
  формат `{ts,mono,boot,lvl,proc,mod,sid,tid,cid,ev,msg,kv}`.
- Асинхронная запись: `Channel(512, DROP_OLDEST)` + writer (flush
  500 мс / 32 записи, немедленно на ERROR/FATAL), счётчик потерь.
  Flight Recorder: 256 DEBUG в RAM; на диск в обычном режиме только
  INFO+; ring сбрасывается на диск при ERROR/FATAL, краше, ANR, экспорте.
- Редакция безусловна (диск и Logcat): ключи секретов (`Authorization`,
  `Bearer`, `x-api-key`, `api_key`, `secret`, `token`, `password`,
  `managementSecret`, `http.extraHeader`, `sk-…`, `ghp_…`, `gho_…`)
  и абсолютные пути `filesDir` → `<app>`. Сырые промпты и контент
  файлов в логи не пишутся никогда.
- Квоты: ротация 2 MiB (ui, server-rs) / 1 MiB (server-kt, router-svc)
  → `archive/*.jsonl.gz` (до 4 на поток); каталог `logs/` ≤ 20 MiB;
  `crashes/` — последние 20; `exports/` TTL 24 ч.
- Краши: UncaughtExceptionHandler ставит `DiagLog` в onCreate каждого
  процесса (init ленивый, без I/O на главном потоке) — дамп стека +
  последние 100 записей Flight Recorder; Rust-паники — синхронный
  `crash-<ts>-server-rs.json` из panic hook.
- Телеметрия UI: FrameMetrics jank (>2×frameBudget, тег фазы) на
  HandlerThread; логируются только переходы FollowState с причиной;
  PSS трёх процессов на старте/onTrimMemory/экспорте; main-stall
  watchdog >2.5 с; historical exit reasons на API 30+.
- Экспорт: `DiagnosticsExporter` → `logs/exports/aragent-diag-*.zip`
  (meta.json, crashes, merged-timeline.jsonl по ts/mono, current,
  свежие archive, router `main.log*` через повторную редакцию);
  шаринг только через FileProvider на `logs/exports/`.
- UI «Настройки → Диагностика» — ровно 4 элемента: переключатель
  подробных логов (30 мин), объём `X.X / 20 МБ`, экспорт .zip,
  очистка. Никаких баннеров/бейджей состояния логов в чате.

## 12. Визуальная система (PR-D): тема, шрифты, разделители

Норматив: мастер-план §III. Дословная дельта — там же.

- Палитра: основной акцент `#8AB4F8` (без Material-сирени);
  тёмных режима два — AMOLED `#000000` и Graphite `#0D0F14`
  (плюс Light и Dynamic); лестница без теней: холст → контент
  `#111318`+hairline `#1E222B` → User Landmark `#151E2E`+`#24344D`
  (верхний отступ бабла 20dp) → листы/композер `#181B22`+`#2A303D`.
- Роли акцентов: нейтральный серый (чтение/готово), `#8AB4F8`
  (работа/фокус), `#89D281`/`#FC3A4B` (diff/ошибки), `#E4C00F`
  (Ask, Approval, staged AST edit, кап 50+, ctx ≥65%; ≥85% — красный).
- Шрифты: официальные static TTF Inter regular/italic/semibold +
  JetBrains Mono regular/medium (OFL-1.1) в `res/font/` (snake_case);
  `fontFeatureSettings = "tnum"` на всех живых счётчиках.
- Разделители без точек: текстовые пары без иконок — `MetaDivider()`
  (1dp×10dp, отступы 6dp); метрики с иконками/цветом — только воздух
  8–10dp; разрывы ханков диффа — горизонтальная 1dp линия;
  диапазоны/иерархия — `:` и `/`. Символы `·`/`•` в шапках, футерах
  и слотах фактов запрещены (кроме маркеров Markdown-списков).
- Иконки файлов в шапках/пилюлях тулов: контурные монохромные
  `FileSheet` (`AragentIcons.Outlined.FileSheet`), 12–13dp
  (ATT-24 волна 1.1, приземлено). Цветной MIT Material Icon Theme
  (`FileIcons.kt`, tint Unspecified, резолв до `:ranges`) —
  единственный call site сейчас file-head строка `EditPathRow`
  внутри DiffCard. Графика vscode-icons (CC BY-SA 4.0) запрещена.
- Подсветка синтаксиса — **цель волны 4.1** (`SyntaxHighlighter.kt`
  пока отсутствует; текущий путь синхронный): **монохромная foreground**
  (3–4 тусклых оттенка темы, 0 цветных фонов), асинхронно на
  `Dispatchers.Default` с LRU `(lang, hash)`, порог ≤500 строк/≤64КБ
  (выше — plain) — цифры по плану. Текущий `CodeBlockCard` уже
  монохромен; «4-цветная» характеристика была старой спекой, не кодом.
  На дифф-строках `+`/`-` приглушённые зелёный/красный главенствуют.
- Ссылки Markdown `[label](url)` кликабельны только для
  `http://`/`https://` через `LocalUriHandler`; прочие схемы — текст.
- `detailsFactsOf` читает готовые поля `details` grep/ast_grep
  (matches, limitReached, skippedUnreadable, totalMatches…)
  вместо regex-разбора вывода; `web_search` отдаёт `sources[]`+`count`
  для компактных строк источников в MatchList.
- Лицензии шрифтов/иконок (OFL-1.1, MIT) — полными текстами в
  `THIRD-PARTY-NOTICES.apk.txt` с пин-версии/SHA-256 и grep-проверкой
  в license-audit (§I.8 unified-плана, D83).
