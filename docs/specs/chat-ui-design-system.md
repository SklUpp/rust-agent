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

### Единая 3-слотовая шапка (высота строки 34–36dp)

- **Слот 1**: иконка 14dp + EN-имя инструмента (`theme` — только там,
  где имя не дублирует Слот 2).
- **Слот 2** (`weight(1f)`): главный аргумент; `SmartPathText` —
  единственный `…` (U+2026, никогда `...`), всегда сохраняет
  `basename.ext` (сначала отбрасываются ведущие сегменты, затем
  middle-truncate имени с сохранением расширения).
- **Слот 3** (≤48dp): итог цифрами и/или 12dp монохром-иконкой;
  дефолтные и шумные подписи запрещены (см. правила ниже).
- **Row 2 при раскрытии**: если Слот 2 поместился в Row 1 без обрезки
  и доп. аргументов нет — Row 2 не рендерится, сразу тело. Row 2 —
  только для реальных доп. аргументов.

### Правила по инструментам (Слот 3 / тело, zero-duplication)

- `Eval`: нет `py постоянный`. Слот 3 — только не-дефолт: `↺` (reset),
  `js` (не Python), время при `>200ms`, `×` при ошибке.
- `Git`: `op` живёт в Слоте 2; Слот 3 — итог (`✓` чисто / `N` изм. /
  `×`); Row 2 — только `rev`/`path` доп. аргументы.
- `Glob`: Слот 2 — путь (паттерн только если `!= "**/*"`); Слот 3 —
  `N`, при достижении лимита `N+` (янтарь). Слов «лимит» нет.
- `Grep`/`AST grep`: Слот 3 — иконка «кольцо с точкой» (`MatchRing`, только
  grep) перед `N`/`0`/`N+` без «совпадения»/«лимит»;
  AST-grep без строк `meta: ARGS=...` в превью (только FullTextDialog).
- `Web search`: Слот 3 — число источников (`3`/`0`/`×`), не лимит.
- `Read`: 1 файл — путь в Слоте 2, `13L` в Слоте 3, тело — превью
  первых строк; >1 файла — `[doc] N`, тело — список путей с длинами.
- `Write`/`Edit`/`Apply patch`/`AST edit`: без «строк»/«изменено» →
  `13L`, `+1/-1`, `[doc] 2 · +5/-2`, `[amber ●] +1/-1`; у single-file
  `Edit` путь в Слоте 2.
- `xd resolve`/`xd reject` отображаются как **`Apply AST`** /
  **`Discard AST`**; `1 строка` убрать → `✓`/`×` или `+1/-1`.
- Инструмент `think` отображается как **`Note`** (иконка заметки),
  не конфликтует с модельным `Размышление`.
- `Ask`: вопрос один раз сверху (не повторять внутри контейнера
  ответа), варианты `✓`/`○`; Слот 3 — `✓`/`×`/`…`.
- `Bash`: Слот 3 — длительность (`131ms`; ошибка `×1 · 131ms`);
  `timeout` скрыт.
- `Todo`: Слот 3 — `7/8`; в теле скрывать 0-счётчики и пустые фазы.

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
поля по контракту или явный отказ; (3) Слот 2/Слот 3 по правилам §6;
(4) тесты Presentation (collapsed/expanded/running/error);
(5) иконка только из `AragentIcons`; (6) ноль новых `if (canonical`.

## 8. Компоновка 392dp, ритм, полосы

- Top App Bar 44–48dp. Композер padding 4–6dp; статус-бар 26–28dp.
- `TodoFloatingBar`: плоская полноширинная полоска 34dp, hairline
  `1dp #1F1F1F` снизу; скрыта при `turn.finished` или `done == total`.
- Внешняя полоса группы действий (`x=0`, 4dp) всегда единого цвета:
  `listActive` пока есть Running-тул, иначе `listIdle`. Ошибка —
  компактный красный `×N` в шапке группы; красная внутренняя полоса
  — только у упавшего тула при раскрытии (`2dp`, `verticalInset=0`).
- Ритм: 2–4dp между свёрнутыми тулами внутри раскрытой группы,
  8dp вокруг раскрытой карточки, 12dp между самостоятельными
  блоками ленты. Группа ≥8 элементов при раскрытии — строка
  `Свернуть (N)` внизу.
- FAB: `BottomCenter`, 32dp, `bottom=8dp`, показ при отрыве от низа
  >120dp (гистерезис). Правые шевроны `v` не перекрывает.
- Turn Footer: `08:31 · 8.1s ↑1.9k ↓577 ⚡79/s` — время без пилюли,
  без пробелов после стрелок; префикс провайдера опускается, если
  модель совпадает с активной. Cache-read: 12dp иконка + цифры
  рядом с токенами при `cacheRead > 0` (backend-значение хода,
  без слова «кэш» и без локального суммирования).

## 9. Меню, диалоги, листы

- Кнопки `⋮` нет нигде. Единое long-press меню (`combinedClickable`
  + `HapticFeedbackType.LongPress`):
  - карточка тула: `Копировать ввод` (чистый input),
    `Копировать вывод` (чистый output, без `ok`/`Note:`),
    `Открыть целиком` (если есть вывод);
  - сообщение: `Копировать текст`, `Копировать Markdown`,
    `Выделить фрагмент` (SelectionContainer в sheet/диалоге, не в
    ленте), `Перемотать сюда`/`Ответвить` — если доступны строке.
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
- `FullTextDialog`: виртуализация `LazyColumn` по строкам (не один
  Text на 50–200 KiB); шапка — `[Копировать]` (тост+хаптик) и
  `[Перенос строк]`; multi-file Read — заголовок `N файла(ов)`,
  разделители `── path ──`, номера строк, без сырой строки
  `Note: interpreted as N paths:`.
- Листы (модель и др.): скролл внутреннего списка не закрывает и не
  двигает лист. Guard — только `onPostScroll`/`onPostFling` с
  `available.y > 0` при списке вверху (поглотить остаток после
  списка); закрытие за DragHandle сохраняется.
- Бейдж просмотрщика `[↗]` — чистый оверлей `TopEnd` (иконка 14dp,
  бейдж 26dp в невидимой 48dp тач-зоне), end-паддинг текста не меняет.

## 10. Рознь и проверки

- Ноль raw-путей/кред в model-visible выводах; пути в шапках —
  только `SmartPathText`.
- Каждый блок стандарта покрыт unit-тестом (FollowState,
  isActive-инвариант, turnKey-коалесценция, blank-строки,
  per-tool Слот 3, footer cache, sheet guard, walker skip).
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
- Иконки файлов: только MIT Material Icon Theme (`FileIcons.kt`,
  tint Unspecified, резолв до `:ranges`), 14dp в FilePreview/DiffCard.
  Графика vscode-icons (CC BY-SA 4.0) запрещена.
- `CodeBlockCard`: компактная метка языка + 4-цветная подсветка
  (подсветка считается вне Composable, кэш, кап превью 4 KiB/15 строк);
  существующие Wrap/Copy не переписывать.
- Ссылки Markdown `[label](url)` кликабельны только для
  `http://`/`https://` через `LocalUriHandler`; прочие схемы — текст.
- `detailsFactsOf` читает готовые поля `details` grep/ast_grep
  (matches, limitReached, skippedUnreadable, totalMatches…)
  вместо regex-разбора вывода; `web_search` отдаёт `sources[]`+`count`
  для компактных строк источников в MatchList.
- Лицензии шрифтов/иконок (OFL-1.1, MIT) — полными текстами в
  `THIRD-PARTY-NOTICES.apk.txt` с пин-версии/SHA-256 и grep-проверкой
  в license-audit (§I.8 unified-плана, D83).
