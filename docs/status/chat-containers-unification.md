---
title: "Унификация контейнеров чата: нормы UI и план бэкенда (read/bash/edit)"
kind: status
status: active
date: 2026-12-26
updated: 2026-12-27
domain: android
---

# Унификация контейнеров чата

Нормативный + плановый документ по подтверждённым пользователем решениям
2026-12-26 об устройстве тул-блоков чата и разрывам бэкенда, без которых
часть фактов показать нельзя. Этот документ — норматив UI/контейнеров
(старый `design-patterns.md` — архив вне git); инвентарь facts здесь — полный.

**Цель vs Факт (обязательно читать так).** **Цель** — подтверждённые
решения пользователя ниже; основная UI/бэкенд-реализация подтверждена
кодом/ревью через `171dadd7` и L10b remainder `bbe346d8`, остаточные
разрывы и открытые вопросы — §2/§3.4 (не считать всё в §1 реализованным
по умолчанию). **Факт** — что реально в коде сейчас (цитаты `file:line`);
код и тесты — единственный источник факта. Разрыв «цель — не реализовано»
фиксируется явно (§2/§3), а не выдаётся за работающее поведение. UI не
выдумывает отсутствующие данные: details-зависимые facts рендерятся
только когда бэкенд их отдаёт.

## 1. Цель: нормы контейнеров (подтверждено 2026-12-26)

**Решения QA 2026-12-27 (supersede при конфликте):**
- **Write** — per-file full write, не edit: single — шапка `Write: <path>` +
  ASCII-статистика, тело Output — обычный diff (`details.diff` от бэкенда,
  иначе все строки как `Added`, cap `WRITE_DIFF_VISIBLE_LINES=40` + footer
  «more lines»/viewer), без Input-контейнера с путём. Multi — шапка
  `Write: N files` + общая статистика; раскрыто — на каждый файл Input с
  путём и Output с diff. Служебные `Applied/rejected/reason` не выводятся.
- **Read** — в шапке/фактах только счётчик файлов и диапазоны в body;
  `notes` (`1 note`/`N notes`) удалены.
- **Список actions**: одиночный инструмент остаётся standalone-карточкой
  (без «1 actions»); 2+ — плоские строки `TurnDigestHeader` + `DigestTool`
  в LazyColumn; в шапке нет пилюль времени; левая полоса одна непрерывная
  4dp на всю группу (collapsed = высота шапки), цвет группы active/idle.
- **Автоскролл**: `timelineDataRevision` учитывает только структурные
  изменения (append/run/flags/summary), не длины streaming-текста; якорь
  toggle считается по нижним кромкам в reverse-layout:
  `S_item = S_first + itemBottom - firstBottom` (с размерами айтемов).
- **Правило добавлений**: любые новые UI-элементы/тексты/поведение требуют
  второго подтверждения пользователя понятным списком; QA-удаления можно
  делать сразу. Новые планы приоритетнее прототипа и исполняются строго.

**Reference-прототип (подтверждено 2026-12-26).** Визуальный и
интерактивный ориентир для UI проекта — `docs/Chat Containers Interactive
Prototype.html` (интерактивный HTML). История прототипа (`Chat Containers
Interactive Prototype (1).html` и промежуточные mockups) — архив вне git.
UI следует прототипу как ориентиру, но не
копирует служебный хром самого прототипа:
- НЕ переносить в приложение: переключатели темы/режимов «Одиночный:
  Без рамки + полоса / С рамкой 1dp» и «В списке: Вложенная линия /
  Только отступ / Карточка 1dp», песочницу «1 → 2+» (`+2: Read`,
  `+3: MultiFileEdit`, `+4: Failed Bash`, `Сброс`, `Running/Idle`),
  демо-кнопки (`Показать pending`, кнопка **«Открыть всплывающее окно
  Ask»**, прочие Ask-триггеры и отладочные переключатели) — это только
  инструмент демонстрации прототипа и в UI проекта не переносится.
- `apply_patch` **отдельно не отрисовывается**: в UI это `Edit`
  multi-file (в прототипе собственной строки `ApplyPatch:` нет); как
  режим edit он скрыт от глаз и виден только в настройках
  (`docs/status/edit-modes-design.md`).

### 1.0 Принцип: шаблонный UI на единых примитивах

Цель — не набор отдельных реализаций под каждый инструмент, а
**шаблонный код**: один набор типизированных примитивов и одна схема
сборки блока, где различия инструментов задаются небольшими
адаптациями (данные/слоты/политика), а не копированием вёрстки.

- Базовые примитивы `core/ui`: `BlockSlot` (роль Input/Output/Error/Meta и
  заливка), `ScrollableBlockBody` (wrap + вертикальный скролл с капом
  `LocalBlockMaxHeight` и порогом вложенного скролла), `BlockViewerButton`
  (48dp viewer в углу). `BlockStack` удалён в Wave 1 (историческое имя).
- Общие части блока: шапка `Icon + Name`, однострочный обрезанный
  контейнер превью/команды/facts, развёрнутое тело с переносом, общий
  viewer. Различия — иконка/имя/контент-слоты/цвет контура/обработчик
  viewer.
- Адаптации под `read`/`edit`/`ask`/`todo`/thinking/команды допустимы,
  но не должны превращаться в отдельные несвязанные layout-реализации.
  Строгое следование эскизу не самоцель: структура должна оставаться
  единой и не разваливаться от особых случаев.
- **Факт (2026-12-26, `171dadd7`):** `core/ui/BlockContainers.kt` и
  `Tokens.kt` (`blockMaxHeight = 280.dp`, `LocalBlockMaxHeight`) добавлены
  и интегрированы: тул-/thinking-карточки в `core/chat-ui` переведены на
  `BlockSlot`/`ScrollableBlockBody`/`UnifiedBlockCard`
  (`BlockStack` использовался при интеграции `9fea897f`/`dbf52471`, позже
  удалён в Wave 1), текст агента — bare `BlockSlot` (`fdd975a2`),
  `AgentChatScreen` прокидывает `blockMaxHeight` и `stripeColors`.
  Остаточные расхождения прототипа/плана перечислены в §2.

### 1.1 Плоская модель тул-блока (supersedes связанные контейнеры)

- **Факт (`e15c346c`, уточнено Wave 1):** тул-блок — плоская модель
  `UnifiedBlockCard(bordered = false)`: без внешней скруглённой карточки/рамки;
  развёрнутое тело — прямой вложенный левый рельс 2dp (~11dp inset) на
  поверхности чата, output-слоты прозрачны (`LocalBlockFlatBody`); failed —
  прямой красный рельс + красный title/icon вместо полной рамки.
  `BlockSlot` остаётся примитивом; `BlockStack` удалён, `ApprovalArgsPreview`
  использует `Surface`.
- **Свёрнуто**: одна строка шапки; вторичная подсказка/превью обрезается
  с ellipsis (`OneLinePreviewText`), длинные аргументы шапки — clip.
- **Развёрнуто**: input уходит под шапку на всю ширину, текст
  переносится (wrap) и скроллится вертикально, высота ограничена
  `LocalBlockMaxHeight` (default 280dp; проводка `AgentChatScreen(blockMaxHeight)`).
- **Горизонтального скролла внутри тул-контейнеров нет** (отменяет
  прежнее «тела bash/eval — горизонтальный скролл без переноса»).
- Viewer `[↗]` показывается **только при реальном переполнении/обрезке**
  (`blockViewerShouldShow`: `hasViewerAction && (scrollMaxValue > 0 || truncated)`),
  тач-цель 48dp; короткие однострочные блоки его не резервируют и не раздувают
  высоту. Полный текст открывается также тапом по телу; `FullScreenDialog`.
- В карточке **нет stop/status-текста** (ни «остановлено», ни статусная
  строка хода): stop живёт только в композере.
- Статусы тоном/рельсом: **pending — приглушён** (dim),
  **running/success — обычный**, **failed / interrupted / benign-skip —
  прямой красный левый рельс + красный title/icon** в плоской модели
  (`e15c346c`; прежний красный контур/card superseded, цветной заливки нет).
- Текст **Proposed убирается**: staged diff-контейнеры `ast_edit`
  выделяются **warning-полосой** (3px, цвет из `AragentStripeColors.staged`)
  на нейтральном фоне `surfaceContainerLow`, без жёлтой заливки и без
  подписи «Proposed» (по reference-прототипу). **Факт (`171dadd7`):**
  fill и полоса перенесены на контейнер `BlockSlot`
  (`containerFill`/`leadingRailColor`), старый `StagedDiffContainer`
  удалён; полоса идёт по ведущему краю всего diff-контейнера (RTL-aware)
  и не скроллится вместе с содержимым.

### 1.2 Правила по инструментам

- **read**: в шапке (свёрнут/развёрнут) только количество прочитанных
  файлов; input-контейнера нет; output-контейнер показывает цели
  `path:ranges`: `path:130-150,200-210` (без пробелов после запятых,
  без диапазона — только путь; путь как передан агентом, относительный),
  перенос по ширине, без горизонтального скролла.
- **edit**: single — путь в нераскрываемом контейнере с обрезкой начала
  `…` (имя файла сохраняется целиком, если помещается), справа через
  общую границу ASCII-статистика `+A/-R` (без скобок, slash) и кнопка
  раскрытия diff; развёрнуто — output-контейнер diff с реальными
  номерами строк файла (номер один раз слева, продолжения перенесённой
  строки — пустой gutter). Multi-file (`ast_edit` и будущий `edit`):
  шапка `Edit` + `N modified` + общий `+A/-R` + кнопка раскрытия списка;
  развёрнуто — по контейнеру на файл, каждый со своим путём, статистикой
  и кнопкой diff.
- **ask**: facts `N`/`multi` убираются; свёрнуто — первый вопрос в
  однострочном обрезанном контейнере; развёрнуто — output-контейнер с
  сырым выводом агенту как есть + следующий output-контейнер с
  нумерованными ответами пользователя (`1. <answer>`), без текста
  «User answers». У вопросов с готовыми вариантами в шторке Ask есть
  пункт **«Свой вариант…»** (radio для одиночного q1, checkbox для
  мультивыбора q2) с полем ввода: пустое поле при выбранном пункте
  показывает подсказку и блокирует «Отправить ответы»; выбранный свой
  ответ выводится в read-only карточке строкой
  `✓ Свой вариант: <текст>` после готовых опций; q3 остаётся свободным
  текстом. В прототипе по умолчанию показаны оба случая (свой ответ
  для q1 и свой вариант в мультивыборе q2). Идея отдельного контейнера
  на каждый вопрос/варианты — на будущее, не текущий срез.
- **todo**: прогресс `done/total` и отдельно `N blocked` (только если
  >0), например `9/10 1 blocked`. В числитель входят completed,
  skipped/abandoned и just-completed; in-progress и blocked учитываются
  только в знаменателе (общий total). Blocked не входит в числитель и не
  смешивается с done/current; failed-статус пока не моделируется отдельно.
- **thinking**: заголовок — фиксированный `Thinking` в стиле заголовка
  инструмента (`Icon + Name`, как `Read`/`Edit`/`Bash`); однострочный
  контейнер содержит первую строку агентского thinking-текста с
  обрезкой с ellipsis (`OneLinePreviewText`, `e15c346c`) в той же строке
  шапки. При раскрытии этот контейнер уходит под шапку на всю ширину,
  показывает весь thinking (курсив) с переносом/выравниванием по ширине,
  ограничением высоты `LocalBlockMaxHeight` и вертикальным скроллом.
  Заголовок из текста thinking не генерируется; раскрытие и сворачивание —
  тапом и кнопкой-шевроном; viewer для thinking не показывается.

### 1.3 Ответы агента

- Специальные блоки ответа агента (code/pre-подобные) — **горизонтальный
  скролл**; обычные абзацы — **wrap**. Это правило ответов агента, не
  тул-контейнеров (§1.1: у тулов горизонтального скролла нет).
- **Единый контейнерный транскрипт (подтверждено 2026-12-26):** все блоки
  хода — thinking, tool-блоки, список actions, обычный текст агента и
  спец-блоки — являются контейнерами на общем примитиве (`BlockSlot`/
  `ScrollableBlockBody`; `BlockStack` удалён в Wave 1), чтобы анимация
  между контейнерами инструментов/actions и текстом делалась одной механикой.
  - Текст агента — **bare-контейнер** (`bounded=false`, wrap, без
    ограничения высоты); thinking/tool — bounded scroll с
    `LocalBlockMaxHeight`.
  - Анимация — только на границах контейнеров (появление/раскрытие/
    сворачивание), не на каждом токене стрима; `animateContentSize` не
    применять к стримящемуся содержимому.
  - Стриминг текста/thinking обновляет содержимое контейнера с
    коалесцированием обновлений и tail-follow по стабильному ключу;
    парсинг markdown/спец-блоков не перезапускать без нужды. Это
    архитектурная политика, а не замена замеров плавности.
  - Границы, рамки и заливки контейнеров (особенно bare-контейнера
    текста) — **отдельный проход проектирования**; текущие
    `BlockSlot` уже умеет опциональные fill/border (а `BlockStack` удалён),
    но финальные правила для текста не фиксируются этим документом.

### 1.4 Факты: компактный инвентарь (Цель)

Facts — приглушённые meta-токены в шапке после аргументов (§1/§3 этого
документа); пустые/default значения не рендерятся. База «Факт» —
текущая реализация в `ToolPresentation.kt#factsPresentation` /
`headerPartsPresentation`, если не оговорено иное.

| Инструмент | Compact facts (Цель) | Факт сейчас |
|---|---|---|
| `bash`/`shell` | Контейнер команды (свёрнуто — первая строка команды, clip); `timeout` не-default — `⏱ <N>s`; `pty`/`async` — иконки; при наличии details — компактные exit/timeout-суффиксы; details-ошибка (exit!=0/timeout/cancel) переводит карточку в failed даже при `isError=false` | `detailsFactsOf` потребляет `exitCode`/`timedOut`/`cancelled`/`timeoutSeconds`/`requestedTimeoutSeconds`/`timeoutDisabled`/`wallTimeMs` (`3fe7275f`); backend `bash.rs` отдаёт эти поля (`3b777f37`), cancel partial — `7ab83cf1`/`5912efa3`; failed-стиль по details — `ToolPresentation.kt:365-370,2539-2564`; `pty`/`async` compact-иконки пока текстовые/базовые |
| `eval` | Контейнер кода (свёрнуто — первая строка); входной код — моноширинный как у `Bash`/`Output`; `timeout` не-default — `⏱ <N>s`; `reset` — иконка | Команда/код в шапке + details facts (`exit`, `timed out`, `cancelled`, `persistent`); входной код переведён на mono (`e15c346c`); compact-иконки еще не перенесены полностью |
| `grep` | `case`/`gitignore`/`multiline` — иконки; числа `skip`, `ctx`, `limit` без слов `pattern limit` | `factsPresentation`: `aa` (case=false), `!gi` (gitignore=false), `≣` (multiline=true), `skip N`/`ctx N`/`lim N`; счётчики matches/skipped клиентские |
| `glob` | `limit <N>` + иконка `gitignore`; count/relpath в шапке | `factsPresentation`: `lim N`, `!gi` (gitignore=false); count/relpath в шапке; hidden подавляется |
| `web_search` | Короткое значение `recency` + `limit <N>` | `⏱ h/d/w/m/y` (сокращение recency) + `lim N` (алиас limit/num_search_results, default 10 скрыт) |
| `ast_grep` | `<pat>` + `skip <N>` | Паттерн/путь в шапке; `skip N` в `factsPresentation` (0 скрыт) |
| `ask` | Без `N`/`multi` facts; свёрнуто — первый вопрос с обрезкой; у вопросов с готовыми вариантами есть «Свой вариант…» (radio/checkbox + input, валидация, `✓ Свой вариант: <текст>` в read-only карточке); в шторке — опциональный `hint`, черновики сохраняются, пустой custom-текст блокирует отправку | Реализовано: `factsPresentation` `ask -> emptyList()`; «Свой вариант…» в шторке (`733cfea6`), read-only строка + локализация (`e9eeddbe`, `e6e46d37`, `ef5e8fc5`), бэкенд-формат `selected_options`+`custom_input` (`04c465c8`); `hint` парсится в `AskCoordinator.kt:161`, отображается в `AgentSheets.AskCard`, шторка с `skipPartiallyExpanded`+`imePadding`+saveable drafts (`e15c346c`); остаются reserved label/optionless/id-дубли в engine `ask.rs` |
| `todo` | `done/total` (done = completed+skipped/abandoned+just-completed; in-progress и blocked только в total) и отдельно `N blocked` (например `9/10 1 blocked`); операция `op` не входит в компактную шапку | Реализовано: `todoHeaderProgress`/`todoBlockedSegment`, `op` не в шапке; тело-статус (`N in progress \| N pending \| N done`) одной строкой; тесты `ToolPresentationTest` (`e15c346c`) |
| `read` | В шапке только `Read N files` (или `Read (N files)` по локали); output — `path:ranges` | Счётчик берётся из resolved `readTargets` (`171dadd7`), output — `path:ranges`; `notes` удалены из UI по QA 2026-12-27 |
| `edit`/`ast_edit`/`write` (`apply_patch` — режим edit, в UI как `Edit` multi-file) | Путь/файлы; ASCII `+A/-R`; staged `ast_edit` — warning-полоса без жёлтой заливки и без «Proposed»; отдельной карточки `ApplyPatch` нет; multi-file секции файлов по умолчанию развёрнуты | Реализовано: путь + diff-статистика; staged rail/fill на контейнере (`171dadd7`), «Proposed» удалён, прямой warning-рельс без сырого `xd://resolve` текста (`e15c346c`); multi-file batch `edit.edits[]`/`apply_patch` `perFileResults` в бэкенде (`58c0cef6`, `147750e2`) и UI-layout потребляет `files`/`perFileResults`; `editFileExpanded` по умолчанию true; `apply_patch` Add-парсинг исправлен (`e15c346c`); `apply_patch` отдельной строкой не рендерится; naming `apply_patch` `{input}` отложен (`edit-modes-design.md` §10) |
| прочие (generic) | `<Имя> <target>` (path/query/url/pattern/command; без двоеточия и `snake_case`, с `e15c346c`), иначе голое имя; bare scalar facts по whitelist, без `hidden`, без header-declared ключей, без raw JSON при непарсибельных args | Совпадает; заголовки нормализованы (`toolIdentity`, `Web search`), счётчики не обрезаются |

### 1.5 Вертикальные полосы и настраиваемые цвета

- **Thinking:** без внешней рамки/фона; слева вертикальная полоса 4px во
  всю высоту блока (скругление 2px), серого оттенка в обоих режимах:
  active (стриминг) ярче, idle (завершён) тусклее; заголовок и текст
  thinking — курсивом; содержимое без фона с отступом от полосы.
- **Actions list:** без внешней рамки и без фона; слева вертикальная
  полоса 4px во всю высоту (скругление 2px), синий цвет с двумя
  оттенками активности: idle тусклее, active ярче (пока список
  выполняется/активен); вложенные элементы списка без border, у
  свёрнутых фон прозрачный, input без фона, output с собственной
  подложкой ниже/тусклее; раскрытый child получает свою нейтральную
  подложку.
- **Diff/error/staged:** полосы `+`/`-` строятся только внутри
  собственного diff-контейнера (не общий с путём/шапкой контейнер);
  staged `ast_edit` — warning-полоса на собственном контейнере без
  жёлтой заливки; текста «Proposed» нет; `error`-полоса слева у
  вложенного блока и красный контур при failed/interrupted.
- **Цвета полос настраиваемые (settings-ready):** в прототипе это
  CSS-переменные `--stripe-*` (dark/light); в Compose — токен-палитра
  `AragentStripeColors` + `LocalAragentStripeColors`, прокинутая через
  `AragentTheme(stripeColors = …)` и `AgentChatScreen(stripeColors = …)`
  (та же схема проводки, что у `LocalBlockMaxHeight`). Будущие settings
  передают сюда override; семантические цвета текста/статусов
  (`StatusColors`/`colorScheme`) при этом не меняются.

| Stripe | Dark default | Light default |
|---|---|---|
| thinking active | `#A8A8A8` | `#666666` |
| thinking idle | `#4F4F4F` | `#A6A6A6` |
| list active | `#7AA2F7` | `#3B6FD8` |
| list idle | `#46597A` | `#A9BEDF` |
| diff add | `#89D281` | `#2E7D32` |
| diff del | `#FC3A4B` | `#B3261E` |
| staged | `#E4C00F` | `#8A6500` |
| error rail | `#FC3A4B` | `#B3261E` |
| rail (neutral) | `#2E2E2E` | `#C8C8C8` |

## 2. Цель vs Факт: что уже есть, что pending

- **Факт (2026-12-26, рабочее дерево; `BlockStack` удалён в Wave 1):**
  добавлены общие примитивы
  `core/ui/BlockContainers.kt` (`BlockSlot`, `ScrollableBlockBody`,
  `BlockViewerButton`) и токен
  `AragentDimens.blockMaxHeight = 280.dp` / `LocalBlockMaxHeight`;
  `FullScreenDialog` и viewer-путь в `ChatToolCards.kt` уже есть;
  `ToolRun.isError/errorCode` и `isBenignSkip()` (`ChatModels.kt:119`)
  различают benign-skip; facts-матрица §1.4 в основном реализована в
  `ToolPresentation.kt`; backend `bash.rs` отдаёт details по exit/timeout
  (§3.2); DTO `SessionStatusResult` снова строго отклоняет строковые
  boolean (strict-сериализатор, см. `ProtocolDtosTest.kt`).
- **Факт (`171dadd7`):** основная часть §1 реализована и покрыта
  ревью/тестами — интеграция `chat-ui`/`agent-app` с примитивами
  (`9fea897f`, `dbf52471`), bare-контейнер текста (`fdd975a2`),
  `detailsFacts` для read/edit/bash/eval/ask/todo (`3fe7275f`,
  `171dadd7`), `path:ranges` read (`0b944317`), multi-file edit/apply_patch
  layout (`58c0cef6`, `147750e2`), ask-ответы без «User answers» +
  «Свой вариант…» (`733cfea6`, `e9eeddbe`, `04c465c8`), todo
  `done/total` (in-progress только в total) + blocked, thinking preview/scroll, полосы
  thinking/digest/list-child/staged (`4d372d46`, `e9eeddbe`, `171dadd7`).
  **Факт (`e15c346c`):** цвета `diffAdded`/`diffRemoved` используются в
  3dp-рельсах diff-строк + тинте 0.10f, `errorRail` — прямой красный рельс
  failed; viewer скрыт для коротких блоков; multi-file diff секции
  развёрнуты по умолчанию; `apply_patch` Add-парсинг исправлен; thinking
  italic/preview/height и Ask hint/drafts/IME исправлены. **Остаётся/требует
  подтверждения:** P3-выравнивание полосы thinking внутри padding карточки
  vs digest у края ленты; reserved-метка «Custom answer…» и optionless-вопрос
  в engine `ask.rs`, дубликаты question id; `N notes` в шапке read удалены (QA 2026-12-27); полное визуальное соответствие прототипу на устройстве;
  `apply_patch` `{input}` vs `{patch}` — отложено (`edit-modes-design.md` §10).
- **Факт (2026-12-26, обновлено):** reference-прототип добавлен в репо —
  `docs/Chat Containers Interactive Prototype.html` (чинимый
  интерактивный HTML; старый вариант `(1).html` рядом как история);
  тул- и thinking-карточки в `android/core/chat-ui` уже переведены на
  общие `BlockSlot`/`ScrollableBlockBody`/`UnifiedBlockCard`
  (`9fea897f`; `BlockStack` из этой интеграции удалён в Wave 1, RTL- и
  zero-height фиксы `dbf52471` сохранены в актуальной реализации). В рабочем дереве добавлена settings-ready
  палитра полос `AragentStripeColors`/`LocalAragentStripeColors` с
  проводкой `AragentTheme(stripeColors = …)` и
  `AgentChatScreen(stripeColors = …)`; прототип синхронизирован
  (`--stripe-*`, строка `ApplyPatch:` убрана).
- **Факт (2026-12-26, после UI-батча и `171dadd7`):** реализованы полосы
  thinking/digest (`4d372d46`, фиксы `72ef6c1b`/`67152f5d`/`67afa32c`,
  `3f5261c7`/`38a75d78`: drawBehind rail 4dp/2dp, RTL-aware, активные/idle
  цвета из палитры, внешний fill/border списка убран), list-child карточки
  (`e9eeddbe`/`1ebd5d71`: `LocalInActionsList` только на multi-tool
  тело digest, collapsed child прозрачный/без рамки, expanded
  `surfaceContainerLow`, failed сохраняет красный контур),
  Ask «Свой вариант…» в шторке (`733cfea6`: radio/checkbox + input,
  валидация, `custom_input` без sentinel) и read-only строка
  `✓ Свой вариант:` после готовых опций (`e9eeddbe`, локализовано
  `e6e46d37`, тесты `ef5e8fc5`), бэкенд-формат Ask сохраняет
  selected_options вместе с custom_input в multi-question (`04c465c8`).
  Approval preview переведён на block stack и получил opt-out
  nested-scroll gate (`ee869016`, `171dadd7`), stub-card intrinsic crash
  исправлен (`matchParentSize` overlay). Регрессионные тесты list-context/
  failed contour/русской метки Ask добавлены. **Остаётся/открыто:**
  P3-выравнивание полосы thinking (внутри карточки с padding) и digest
  (у края ленты), reserved-метка «Custom answer…» и optionless-вопрос в
  engine `ask.rs`, дубликаты question id, `N notes` удалены (QA 2026-12-27),
  device visual QA. Diff-полосы больше не открытый вопрос: `diffAdded`/
  `diffRemoved` рисуют 3dp-рельсы + тинт 0.10f, `errorRail` — прямой
  красный рельс failed (`e15c346c`).

## 3. Факт: бэкенд-исследование (OMP TS vs текущий код)

Источник OMP: pinned `~/omp-work @ 8cff3d48`. Источник фактов по нашему
коду — цитаты ниже; это снимок разрыва, не обещание сроков.

### 3.1 read: OMP кодирует всё в одной строке `path`

- OMP: схема принимает только `path` (`read.ts:531-539`); multi-range
  грамматика — `path-utils.ts:217-283`; предпочтение literal-разбора —
  `path-utils.ts:374-400`; delimited-пути — `read.ts:724-770`,
  `path-utils.ts:794-975`; `displayReadTargets` (`read.ts:541-570`)
  разворачивает строку в список целей `path:ranges` для показа.
- **Факт (наш код, `0b944317`):** `read.rs` принимает inline
  multi-range (`N`, `N-M`, `N-`, `N+K`, `N..M`, optional `L`,
  comma-списки), `;`-разделённые пути и отдаёт
  `details.displayReadTargets` (`read.rs:57-90,294`); многодиапазонные
  файлы рендерятся `{line}|{text}`-блоками с сообщением past-EOF
  (`read.rs:316-336`); схема `path` описывает селектор
  (`read.rs:368-385`). UI читает `displayReadTargets` через
  `readTargetsOf` (`ToolPresentation.kt:480,2473`), не перепарсивая
  грамматику; счётчик шапки берётся из resolved targets (`171dadd7`).
- **Отложено/открыто (не выбрано):**
  - comma-tier (`a.txt,b.txt`) — OMP пробует делить по запятой только
    если часть/все части существуют как файлы (`some`/`all`), иначе
    оставляет literal-путь; плюс — удобство списков, минус — лишние
    stat-пробы и неоднозначность с запятыми в именах;
  - whitespace-tier (`a.txt b.txt`) — деление только если все части
    существуют; плюс — OMP-совместимость, минус — пробелы в именах и
    риск ложного разбиения;
  - unique-suffix recovery — если путь не найден, OMP ищет уникальный
    суффикс по workspace (`Main.kt` → `src/.../Main.kt`) с таймаутом и
    memo; плюс — меньше ошибок модели, минус — скрывает опечатки,
    требует `Workspace::exists`/glob и может быть дорогим.
  В текущий срез не входят; решение — отдельно.

### 3.2 bash: OMP отдаёт details, у нас — details и cancel partial

- OMP: details/exit/timedOut/cancel — `bash.ts:347-364,671-768,
  698-705,733-750,1421-1436`.
- **Факт (наш код, `3b777f37`/`7ab83cf1`/`5912efa3`):** `bash.rs`
  формирует details: `exitCode` (только ненулевой), `timedOut` (только
  true), `cancelled` (true), `timeoutSeconds`/`requestedTimeoutSeconds`
  при clamp, `timeoutDisabled` для `timeout=0`, `wallTimeMs`
  (`bash.rs:141-160`); missing-exit даёт
  `Command failed: missing exit status`; timeout остаётся
  `ok=false`/`ErrorCode::Timeout` (error, не warning), модель получает
  notice как в OMP. `ShellOutput.cancelled` добавлен в `ports.rs:945-957`,
  `shell.rs` выставляет его при отмене с частичным выводом; при
  `output.cancelled` content получает `[Command cancelled]` (или пустой
  частичный вывод → только notice). UI-потребление details реализовано
  в `detailsFactsOf` (`ToolPresentation.kt:2168-2228`) и `ToolRun`/
  `TimelineProjector`; хвосты: compact-иконки `pty`/`async`, device QA.
- **Подтверждённые решения:** timeout = error и передаётся модели как в
  OMP; partial output при cancel сохранён (`ShellOutput.cancelled`,
  `details.cancelled=true`, `[Command cancelled]`).
- **Открыто:** `env` (новый аргумент); `bash` не переопределяет
  `ToolConcurrency` (действует дефолт порта); `think`/`web_search` уже
  `Shared` (`tools/think.rs:38-40`, `tools/web_search.rs:46-48`).

### 3.3 edit: OMP — batch/apply_patch, у нас — single/batch + apply_patch + staged ast_edit

- OMP: multi-file edit как batch/apply_patch с `perFileResults` —
  `index.ts:261-373,168-259`, рендер — `renderer.ts:83-117,933-941`.
- **Факт (наш код):** `edit` поддерживает single `{path,old,new}` и
  same-file batch `edits:[{old,new}]` (до 100, sequential
  stop-on-first, `appliedCount`/`failedIndex` details — `edit.rs:19-71,
  252-278`); `apply_patch` — multi-file add/update/delete/move с
  `perFileResults` (`apply_patch.rs:531`, тесты `:723,773`); `ast_edit`
  staged (`ast_edit.rs:40-47,164-237,272-345`). UI multi-file layout
  потребляет `files`/`perFileResults`, staged-полоса перенесена на
  контейнер (`171dadd7`), «Proposed» удалён.
- **Следующий шаг (не выбран):** naming `apply_patch` `{input}` vs
  `{patch}` — отложенное решение, варианты/якоря —
  `docs/status/edit-modes-design.md` §10; JSON `patch`-режим и
  `hashline` — фазы C/B проекта `edit-modes-design.md`.

### 3.4 Открытые решения бэкенда (не выбраны здесь)

- **read**: comma/whitespace tiers и unique-suffix recovery — отложены
  до отдельного решения (§3.1); `;`-tier и multi-range реализованы.
- **bash**: `env`; `bash` не переопределяет `ToolConcurrency` (действует
  дефолт порта; `think`/`web_search` уже `Shared`);
  `timedOut-warning` отклонён (timeout = error, как в OMP).
- **edit**: naming `old/new` vs OMP `old_string/new_string`; какой режим
  default; `apply_patch` `{input}`/`{patch}` (отложено, §10
  `edit-modes-design.md`); JSON `patch`/`hashline` в будущих фазах.
- **ast_edit**: continue-vs-stop при ошибке в batch (сейчас staged-resolve
  продолжает по независимым файлам, OMP multi-file edit останавливается
  на первой ошибке; решение отдельно).

### 3.5 Вне workspace: абсолютные пути (future)

Сейчас пути строго relative-only: `AbsPath::Reject` для абсолютных.
Future-работа по out-of-workspace absolute-path — отдельный пункт,
в срезы §3.1–3.3 не входит и §1 не блокирует.

## 4. Порядок работ (план и статус)

1. **UI-срезы — DONE через `e15c346c`:** плоская модель §1.1,
   `LocalBlockMaxHeight`/проводка в `AgentChatScreen`, viewer 48dp с
   гейтом переполнения, удаление «Proposed» + warning-полоса на
   контейнере, thinking preview с ellipsis, read/edit/ask/todo-правила §1.2,
   спецблоки агента §1.3 (`9fea897f`, `dbf52471`, `fdd975a2`, `171dadd7`,
   `e15c346c`).
2. **Бэкенд-срезы — DONE:** (a) read multi-range + `;`-пути +
   `displayReadTargets` (`0b944317`); (b) bash details (`3b777f37`) и
   cancel partial `ShellOutput.cancelled` (`7ab83cf1`, `5912efa3`);
   (c) edit batch `edits[]` + `apply_patch` `perFileResults` (`58c0cef6`,
   `147750e2`). UI-потребление details — `3fe7275f`/`171dadd7`.
3. **Остаётся:** открытые пункты §2/§3.4 (P3 выравнивание полос,
   engine ask residuals, `N notes` удалены (QA 2026-12-27), device visual QA);
   read-эвристики §3.1 и решения §3.4 не блокируют закрытый UI-батч.
   Diff-полосы реализованы (`e15c346c`), `apply_patch` naming — отложено
   (`edit-modes-design.md` §10).

## 5. Реестр всех решений по этой задаче

Подтверждённые пользователем (2026-12-26) — нормативны:

- **D-UI-1:** шаблонный UI на общих примитивах §1.0; строгое следование
  эскизу не самоцель, структура должна быть единой и устойчивой.
- **D-UI-2:** input/output — связанные контейнеры (transparent /
  `surfaceContainerHigh`, общая граница 1dp); свёрнуто — одна строка с
  clip без ellipsis; развёрнуто — под шапкой на всю ширину, wrap +
  вертикальный скролл до `LocalBlockMaxHeight` (default 280dp, проводка
  в `AgentChatScreen`, позже из настроек); в тул-контейнерах
  горизонтального скролла нет. **Уточнение (`e15c346c`, Wave 1):**
  тул-карточки переведены на плоскую модель (`UnifiedBlockCard(bordered =
  false)`, прямой левый рельс 2dp, прозрачные output-слоты); свёрнутое
  превью — ellipsis (`OneLinePreviewText`); `BlockStack` удалён.
- **D-UI-3:** viewer — всегда в углу развёрнутого блока, 48dp,
  `FullScreenDialog`; stop-кнопка — только в композере, в карточке её и
  статусных подписей нет. **Уточнение (`e15c346c`):** viewer показывается
  только при переполнении/обрезке (`blockViewerShouldShow`), короткие
  однострочные блоки его не показывают.
- **D-UI-4:** статусы — pending dim, running/success обычные,
  failed/interrupted/benign-skip красный контур; «Proposed» убран,
  staged `ast_edit` diff-контейнеры — warning-полоса (3px, цвет
  `AragentStripeColors.staged`) на нейтральном фоне, без жёлтой заливки.
  **Уточнение (`e15c346c`):** в плоской модели failed — прямой красный
  левый рельс + красный title/icon вместо полного контура/карточки.
- **D-UI-5:** read — в шапке только счётчик файлов, output —
  `path:ranges`; edit — single/multi layout §1.2, ASCII `+A/-R`;
  ask — без N/multi facts, raw output + нумерованные ответы без
  «User answers»; todo — `9/10 1 blocked` (completed+skipped/abandoned+
  just-completed / total; in-progress и blocked только в total, blocked
  отдельно). **Уточнение (`e15c346c`):** todo-шапка `todoHeaderProgress`
  считает completed+skipped/abandoned+just-completed; Ask показывает
  `hint` в шторке; multi-file diff секции развёрнуты по умолчанию.
- **D-UI-6:** thinking — фиксированный заголовок `Thinking` как у
  инструментов, preview первой строки, раскрытие переносит контейнер
  под шапку, wrap + вертикальный скролл; тап и кнопка. **Уточнение
  (`e15c346c`):** заголовок/preview/тело курсивом, collapsed preview — в
  той же строке шапки (ellipsis), тело ограничено `LocalBlockMaxHeight`,
  viewer для thinking не показывается.
- **D-UI-7:** ответы агента — специальные блоки горизонтальный скролл,
  абзацы wrap; обычный текст без лишнего контейнера.
- **D-UI-8:** reference-прототип — `docs/Chat Containers Interactive
  Prototype.html`; UI следует ему как ориентиру. Служебный хром
  прототипа (переключатели темы/режимов, песочница 1→2+, `Сброс`,
  `Running/Idle`, демо-кнопки) в приложение не переносится.
  `apply_patch` отдельно не отрисовывается — это `Edit` multi-file и
  скрытый режим edit в настройках (см. `edit-modes-design.md` D-EDIT-5).
- **D-UI-9:** вертикальные полосы — по §1.5 (thinking серый active/idle,
  actions list синий idle/active, diff add/del в собственном
  diff-контейнере, staged warning-полоса, error rail). Цвета полос
  настраиваемые: `AragentStripeColors`/`LocalAragentStripeColors`,
  `AragentTheme(stripeColors = …)` и `AgentChatScreen(stripeColors = …)`
  — settings-ready (будущие settings прокидывают override; семантические
  цвета не меняются).
- **D-UI-10:** Ask поддерживает «Свой вариант…» у вопросов с готовыми
  вариантами: radio/checkbox + input в шторке, валидация блокирует
  отправку при пустом выбранном custom, в read-only карточке — строка
  `✓ Свой вариант: <текст>`; q3 — свободный текст.
- **D-BE-1:** read: multi-range + `;`-пути + `displayReadTargets` сейчас;
  comma/whitespace tiers и unique-suffix recovery — отложены (§3.1).
- **D-BE-2:** bash: details exit/timeout реализуются; timeout = error и
  передаётся модели как в OMP; partial output при cancel сохранять
  (`ShellOutput.cancelled`); env/concurrency — позже.
- **D-BE-3:** edit: вариант C — batch `edits[]` + `apply_patch` +
  нужные режимы edit; UI multi-file потребляет `perFileResults`.
- **D-BE-4:** пути строго relative-only (`AbsPath::Reject`); работа вне
  workspace с абсолютными путями — отдельно позже.

Открытые (не выбраны): comma/whitespace/suffix для read; edit naming и
default-режим; ast_edit continue-vs-stop; bash `env`/concurrency.

## 6. Приёмка

- Каждый пункт §1 подтверждён кодом + тестом (скриншот/CI — по
  процессу проекта); пункты §3 — закрыты срезами §4.2 с явным
  решением §3.4.
- Этот документ — единственный норматив контейнеров/фактов; старый
  `docs/architecture/design-patterns.md` — архив вне git. При конфликте
  приоритет у новых планов/прямых требований пользователя, затем у
  `docs/Chat Containers Interactive Prototype.html` (стиль/UX-логика).
