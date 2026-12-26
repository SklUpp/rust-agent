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

**Reference-прототип (подтверждено 2026-12-26).** Визуальный и
интерактивный ориентир для UI проекта — `docs/Chat Containers Interactive
Prototype.html` (интерактивный HTML). Полный предыдущий вариант —
`docs/Chat Containers Interactive Prototype (1).html` — сохранён как
история; промежуточные `docs/status/container-visual-mockups.{html,svg}`
— предыдущие итерации. UI следует прототипу как ориентиру, но не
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

- Базовые примитивы `core/ui`: `BlockStack` (связанная стопка с общей
  рамкой/разделителями), `BlockSlot` (роль Input/Output/Error/Meta и
  заливка), `ScrollableBlockBody` (wrap + вертикальный скролл с капом
  `LocalBlockMaxHeight` и порогом вложенного скролла), `BlockViewerButton`
  (48dp viewer в углу).
- Общие части блока: шапка `Icon + Name`, однострочный обрезанный
  контейнер превью/команды/facts, развёрнутое тело с переносом, общий
  viewer. Различия — иконка/имя/контент-слоты/цвет контура/обработчик
  viewer.
- Адаптации под `read`/`edit`/`ask`/`todo`/thinking/команды допустимы,
  но не должны превращаться в отдельные несвязанные layout-реализации.
  Строгое следование эскизу не самоцель: структура должна оставаться
  единой и не разваливаться от особых случаев.
- **Факт (2026-12-26, рабочее дерево):** `core/ui/BlockContainers.kt` и
  `Tokens.kt` (`blockMaxHeight = 280.dp`, `LocalBlockMaxHeight`) уже
  добавлены; интеграция `chat-ui`/`agent-app` идёт отдельным пакетом и
  пока не считается подтверждённой.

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
  выделяются **warning-полосой** (3px, цвет из `AragentStripeColors.staged`)
  на нейтральном фоне `surfaceContainerLow`, без жёлтой заливки и без
  подписи «Proposed» (по reference-прототипу). Прежний warning-тинт 12%
  в коде заменяется на полосу при реализации UI-пакета.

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
- **todo**: прогресс `done+current/total` и отдельно `N blocked` (только
  если >0), например `9/10 1 blocked`. В числитель входят completed,
  skipped/abandoned, just-completed и in-progress; знаменатель — общий
  total, включая blocked. Blocked не входит в числитель и не смешивается
  с done/current; failed-статус пока не моделируется отдельно.
- **thinking**: заголовок — фиксированный `Thinking` в стиле заголовка
  инструмента (`Icon + Name`, как `Read`/`Edit`/`Bash`); однострочный
  контейнер содержит первую строку агентского thinking-текста с
  обрезкой без ellipsis. При раскрытии этот контейнер уходит под шапку
  на всю ширину, показывает весь thinking с переносом/выравниванием по
  ширине, ограничением высоты `LocalBlockMaxHeight` и вертикальным
  скроллом. Заголовок из текста thinking не генерируется; раскрытие и
  сворачивание — тапом и кнопкой-шевроном.

### 1.3 Ответы агента

- Специальные блоки ответа агента (code/pre-подобные) — **горизонтальный
  скролл**; обычные абзацы — **wrap**. Это правило ответов агента, не
  тул-контейнеров (§1.1: у тулов горизонтального скролла нет).
- **Единый контейнерный транскрипт (подтверждено 2026-12-26):** все блоки
  хода — thinking, tool-блоки, список actions, обычный текст агента и
  спец-блоки — являются контейнерами на общем примитиве (`BlockStack`/
  `BlockSlot`/`ScrollableBlockBody`), чтобы анимация между контейнерами
  инструментов/actions и текстом делалась одной механикой.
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
    `BlockSlot`/`BlockStack` уже умеют опциональные fill/border, но
    финальные правила для текста не фиксируются этим документом.

### 1.4 Факты: компактный инвентарь (Цель)

Facts — приглушённые meta-токены в шапке после аргументов (§3/§17
design-patterns); пустые/default значения не рендерятся. База «Факт» —
текущая реализация в `ToolPresentation.kt#factsPresentation` /
`headerPartsPresentation`, если не оговорено иное.

| Инструмент | Compact facts (Цель) | Факт сейчас |
|---|---|---|
| `bash`/`shell` | Контейнер команды (свёрнуто — первая строка команды, без переноса и ellipsis); `timeout` не-default — `⏱ <N>s`; `pty`/`async` — иконки; при наличии details — компактные exit/timeout-суффиксы | Бэкенд `bash.rs` теперь отдаёт `exitCode`/`timedOut`/timeout-поля/`wallTimeMs` (рабочее дерево); UI-потребление и cancel-чанк ещё pending (§3.2) |
| `eval` | Контейнер кода (свёрнуто — первая строка); `timeout` не-default — `⏱ <N>s`; `reset` — иконка | Команда/код в шапке; compact-иконки ещё не перенесены полностью |
| `grep` | `case`/`gitignore`/`multiline` — иконки; числа `skip`, `ctx`, `limit` без слов `pattern limit` | Факт: старые текстовые facts (`case:insensitive`, `gitignore:false`, `skip:N`, `context:N`, `limit:N`); счётчики matches/skipped клиентские |
| `glob` | `limit <N>` + иконка `gitignore`; count/relpath в шапке | Факт: `limit:N`, `gitignore:false`; compact-вид pending |
| `web_search` | Короткое значение `recency` + `limit <N>` | Факт: `recency:<value>`, `limit:N`/`num_search_results`; compact-вид pending |
| `ast_grep` | `<pat>` + `skip <N>` | Факт: `skip:N`; compact-вид pending |
| `ask` | Без `N`/`multi` facts; свёрнуто — первый вопрос с обрезкой; у вопросов с готовыми вариантами есть «Свой вариант…» (radio/checkbox + input, валидация, `✓ Свой вариант: <текст>` в read-only карточке) | Факт: `N` и `multi` ещё в facts (`ToolPresentation.kt`); custom-вариант пока только в прототипе, в Compose pending |
| `todo` | `done+current/total` и отдельно `N blocked` (например `9/10 1 blocked`); операция `op` не входит в компактную шапку | Факт: `done/total` + `op`; blocked пока смешан с active; формула §1.2 pending |
| `read` | В шапке только `Read N files` (или `Read (N files)` по локали); output — `path:ranges` | Факт: счётчик есть, ranges в теле, multi-target/details pending (§3.1) |
| `edit`/`ast_edit`/`write` (`apply_patch` — режим edit, в UI как `Edit` multi-file) | Путь/файлы; ASCII `+A/-R`; staged `ast_edit` — warning-полоса без жёлтой заливки и без «Proposed»; отдельной карточки `ApplyPatch` нет | Факт: путь + diff-статистика есть; текста «Proposed» уже нет, но пока рендерится warning-тинт 12% вместо полосы; multi-file batch/perFileResults pending (§3.3); `apply_patch` отдельной строкой не рендерится |
| прочие (generic) | `Имя: <target>` (path/query/url/pattern/command), иначе голое имя; bare scalar facts по whitelist, без `hidden`, без header-declared ключей, без raw JSON при непарсибельных args | Совпадает |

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

- **Факт (2026-12-26, рабочее дерево):** добавлены общие примитивы
  `core/ui/BlockContainers.kt` (`BlockStack`, `BlockSlot`,
  `ScrollableBlockBody`, `BlockViewerButton`) и токен
  `AragentDimens.blockMaxHeight = 280.dp` / `LocalBlockMaxHeight`;
  `FullScreenDialog` и viewer-путь в `ChatToolCards.kt` уже есть;
  `ToolRun.isError/errorCode` и `isBenignSkip()` (`ChatModels.kt:119`)
  различают benign-skip; facts-матрица §1.4 в основном реализована в
  `ToolPresentation.kt`; backend `bash.rs` отдаёт details по exit/timeout
  (§3.2); DTO `SessionStatusResult` снова строго отклоняет строковые
  boolean (strict-сериализатор, см. `ProtocolDtosTest.kt`).
- **Цель (§1) ещё не подтверждена кодом/тестами целиком:** интеграция
  `chat-ui`/`agent-app` с примитивами (связанные input/output, clip без
  ellipsis, viewer 48dp всегда в развёрнутом углу, красный контур
  failed/interrupted/benign-skip, удаление «Proposed» + warning-полоса,
  `path:ranges` у read, `+A/-R` multi-layout у edit, ask-ответы без
  «User answers», todo `done+current/total` + blocked, thinking
  first-line preview, горизонтальный скролл спецблоков агента) — в
  в работе отдельным пакетом. Это не закрывает §1, а меняет только объём
  оставшейся работы.
- **Факт (2026-12-26, обновлено):** reference-прототип добавлен в репо —
  `docs/Chat Containers Interactive Prototype.html` (чинимый
  интерактивный HTML; старый вариант `(1).html` рядом как история);
  тул- и thinking-карточки в `android/core/chat-ui` уже переведены на
  общие `BlockStack`/`BlockSlot`/`ScrollableBlockBody`/`UnifiedBlockCard`
  (`9fea897f`), в `BlockStack` учтены видимые дети, RTL-выравнивание и
  zero-height (`dbf52471`). В рабочем дереве добавлена settings-ready
  палитра полос `AragentStripeColors`/`LocalAragentStripeColors` с
  проводкой `AragentTheme(stripeColors = …)` и
  `AgentChatScreen(stripeColors = …)`; прототип синхронизирован
  (`--stripe-*`, строка `ApplyPatch:` убрана).
- **Факт (2026-12-26, после UI-батча):** реализованы полосы
  thinking/digest (`4d372d46`, фиксы `72ef6c1b`/`67152f5d`/`67afa32c`:
  drawBehind rail 4dp/2dp, RTL-aware, active/idle цвета из палитры,
  внешний fill/border списка убран), list-child карточки
  (`e9eeddbe`/`1ebd5d71`: `LocalInActionsList` только на multi-tool
  тело digest, collapsed child прозрачный/без рамки, expanded
  `surfaceContainerLow`, failed сохраняет красный контур),
  Ask «Свой вариант…» в шторке (`733cfea6`: radio/checkbox + input,
  валидация, `custom_input` без sentinel) и read-only строка
  `✓ Свой вариант:` после готовых опций (`e9eeddbe`, локализовано),
  бэкенд-формат Ask сохраняет selected_options вместе с custom_input в
  multi-question (`04c465c8`). **Ещё не реализовано/остаётся:**
  поглощение новых details read/edit в UI, полное соответствие
  карточек прототипу, P3-выравнивание полосы thinking (внутри карточки
  с padding) и digest (у края ленты), регрессионные тесты list-context/
  failed contour/русской метки Ask, reserved-метка «Custom answer…» и
  optionless-вопрос в engine ask.rs, дубликаты question id.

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
- **Выбранный срез (в работе)**: inline multi-range (`N`, `N-M`, `N-`,
  `N+K`, `N..M`, optional `L`, comma-списки диапазонов), `;`-разделённые
  пути (безусловный tier), изолированные ошибки по частям и
  `details.displayReadTargets` = список отображаемых целей
  `path:ranges` (без диапазона — только путь). UI потребляет
  `displayReadTargets`, не перепарсивая грамматику.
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

### 3.2 bash: OMP отдаёт details, у нас — только error-флаги

- OMP: details/exit/timedOut/cancel — `bash.ts:347-364,671-768,
  698-705,733-750,1421-1436`.
- **Факт (наш код, рабочее дерево):** `bash.rs` теперь формирует
  details: `exitCode` (только ненулевой), `timedOut` (только true),
  `timeoutSeconds`/`requestedTimeoutSeconds` при clamp,
  `timeoutDisabled` для `timeout=0`, `wallTimeMs`; missing-exit даёт
  `Command failed: missing exit status`; timeout остаётся
  `ok=false`/`ErrorCode::Timeout` (error, не warning), модель получает
  notice как в OMP. Kotlin replay (`TimelineProjector.kt:319,332,347-352`)
  и `ToolPresentation` пока потребляют только `isError/errorCode` и
  `isBenignSkip` — UI-потребление details идёт отдельным срезом.
- **Выбранные решения:** timeout = error и передаётся модели как в OMP;
  partial output при cancel сохранять (требует `ShellOutput.cancelled` в
  `ports.rs` + `shell.rs`) — запланировано следующим срезом.
- **Открыто:** `env` (новый аргумент), `ShellOutput.cancelled` менять
  ли в ближайшем пакете, concurrency `Shared` вместо `Exclusive`.

### 3.3 edit: OMP — batch, у нас — single + staged ast_edit

- OMP: multi-file edit как batch/apply_patch с `perFileResults` —
  `index.ts:261-373,168-259`, рендер — `renderer.ts:83-117,933-941`.
- Факт (наш код): edit — single (`edit.rs:13-81`, `diff.rs:182-185`);
  `ast_edit` staged (`ast_edit.rs:40-47,164-237,272-345`) — отсюда
  текущий UI-костыль с «Proposed» (§1.4). Следствие: multi-layout
  `+A/-R` по файлам и per-file статусы показать нечем.
- **Выбранный срез (решение C, в плане):** реализовать оба пути —
  batch `edit.edits[]` (stop-on-first-error, агрегированный diff) и
  multi-file `apply_patch` (add/update/delete/move, `perFileResults`,
  stop-on-first-error как в OMP); если для этого нужны режимы `edit`
  (replace/patch/apply_patch и т.п.) — реализовать нужные режимы, не
  копируя OMP-фаззинг/LSP целиком. UI multi-file layout уже готовится и
  потребляет `perFileResults`/`files` из details.

### 3.4 Открытые решения бэкенда (не выбраны здесь)

- **read**: comma/whitespace tiers и unique-suffix recovery — отложены
  до отдельного решения (§3.1); `;`-tier и multi-range в текущем срезе.
- **bash**: `env`; concurrency; `ShellOutput.cancelled` — частичный
  output при cancel выбран, но реализуется следующим срезом;
  `timedOut-warning` отклонён (timeout = error, как в OMP).
- **edit**: naming `old/new` vs OMP `old_string/new_string`; какой режим
  default; судьба `apply_patch` как имени/пути.
- **ast_edit**: continue-vs-stop при ошибке в batch (сейчас staged-resolve
  продолжает по независимым файлам, OMP multi-file edit останавливается
  на первой ошибке; решение отдельно).

### 3.5 Вне workspace: абсолютные пути (future)

Сейчас пути строго relative-only: `AbsPath::Reject` для абсолютных.
Future-работа по out-of-workspace absolute-path — отдельный пункт,
в срезы §3.1–3.3 не входит и §1 не блокирует.

## 4. Порядок работ (план)

1. UI-срезы на общих примитивах §1.0: связанные контейнеры §1.1,
   clip без ellipsis, `LocalBlockMaxHeight`/проводка в `AgentChatScreen`,
   viewer 48dp, удаление «Proposed» + warning-полоса, thinking preview,
   read/edit/ask/todo-правила §1.2, спецблоки агента §1.3.
2. Бэкенд-срезы: (a) read multi-range + `;`-пути + `displayReadTargets`
   — в работе; (b) bash details — базовый срез в рабочем дереве; cancel
   partial output (`ShellOutput.cancelled`) — следующий; (c) edit batch
   `edits[]` + `apply_patch` + нужные режимы — по решению C; затем UI-
   потребление новых details.
3. UI-правки, зависящие от п.2, — только после того, как код/тесты
   подтвердят новые details; до этого соответствующие строки §1.4
   остаются «Цель», а не «Факт». Отложенные read-эвристики (§3.1) и
   открытые пункты §3.4 не блокируют п.1–2.

## 5. Реестр всех решений по этой задаче

Подтверждённые пользователем (2026-12-26) — нормативны:

- **D-UI-1:** шаблонный UI на общих примитивах §1.0; строгое следование
  эскизу не самоцель, структура должна быть единой и устойчивой.
- **D-UI-2:** input/output — связанные контейнеры (transparent /
  `surfaceContainerHigh`, общая граница 1dp); свёрнуто — одна строка с
  clip без ellipsis; развёрнуто — под шапкой на всю ширину, wrap +
  вертикальный скролл до `LocalBlockMaxHeight` (default 280dp, проводка
  в `AgentChatScreen`, позже из настроек); в тул-контейнерах
  горизонтального скролла нет.
- **D-UI-3:** viewer — всегда в углу развёрнутого блока, 48dp,
  `FullScreenDialog`; stop-кнопка — только в композере, в карточке её и
  статусных подписей нет.
- **D-UI-4:** статусы — pending dim, running/success обычные,
  failed/interrupted/benign-skip красный контур; «Proposed» убран,
  staged `ast_edit` diff-контейнеры — warning-полоса (3px, цвет
  `AragentStripeColors.staged`) на нейтральном фоне, без жёлтой заливки.
- **D-UI-5:** read — в шапке только счётчик файлов, output —
  `path:ranges`; edit — single/multi layout §1.2, ASCII `+A/-R`;
  ask — без N/multi facts, raw output + нумерованные ответы без
  «User answers»; todo — `9/10 1 blocked` (completed+skipped/abandoned+
  just-completed+in-progress / total, blocked отдельно).
- **D-UI-6:** thinking — фиксированный заголовок `Thinking` как у
  инструментов, preview первой строки, раскрытие переносит контейнер
  под шапку, wrap + вертикальный скролл; тап и кнопка.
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
- `docs/architecture/design-patterns.md` §18 и §1.4 здесь не
  расходятся; при конфликте приоритет — этот документ по фактам
  инвентаря и этот же §1 по нормам, design-patterns — по токенам/цвету.
