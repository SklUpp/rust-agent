---
title: "Мастер-план: синхронизация стандартов + PR-L (Logging & Diagnostics) + PR-D (Visual Design System & Polish)"
kind: archive
status: superseded
date: 2026-12-28
updated: 2026-12-29
superseded_by: "docs/status/unified-continuation-plan.md"
archived_reason: "мастер-план PR-L/PR-D исполнен (оба этапа CLOSED)"
domain: android
---

# Мастер-задание: синхронизация стандартов + PR-L (Logging & Diagnostics) + PR-D (Visual Design System & Polish)

Ты работаешь в `~/rust-agent`.
**Строгий порядок выполнения:**
1. **Этап 0 (Сверка `HEAD` + Sync спецификации):** проверь `git log --oneline -n 10` и текущие файлы на `HEAD`, чтобы не дублировать и не откатывать уже внесённые правки из предыдущего UI/Scroll PR. Синхронизируй `docs/specs/chat-ui-design-system.md` и ссылки в `docs/status/unified-continuation-plan.md` с правилами ниже.
2. **Этап 1 — PR-L (Logging & Diagnostics):** реализуй сквозное логирование, краш-дампы, UI-телеметрию, закрытие тихих `catch` и экспорт `.zip`. Доведи до двойного саморевью, зелёного CI и проверки APK `.sha256`.
3. **Этап 2 — PR-D (Visual Design System & Polish):** только после закрытия PR-L реализуй визуальную систему (`AragentTheme`, `Graphite`, шрифты, разделители без точек, MIT FileIcons, D83 в CI, `RichContent` и `detailsFactsOf`). Доведи до двойного саморевью, зелёного CI и проверки APK `.sha256`.

---

## I. Жёсткие границы и правила (НЕ НАРУШАТЬ)

1. **Переносимость `aragent-engine`:** ноль зависимостей на Android, JNI, HTTP, SQLite, ФС, `tracing-subscriber`. В `aragent-engine` допускается только лёгкий фасад `tracing = { version = "0.1.44", default-features = false, features = ["std"] }` (без `attributes`/`syn`).
2. **Замороженные модули (не редактировать и не подключать в `agent-app`):** `android/feature/*`, `android/app`, `:core:data`, `:core:native`, `crates/pi-agent`. `android/core/data/.../AragentLog.kt` использовать исключительно как read-only образец regex-редакции и ring-буфера.
3. **Платформа и бюджеты:** `minSdk = 26`, `targetSdk = 28`, `arm64-v8a`, `90 Гц` (`11.1 мс` на кадр), `4 ГБ ОЗУ`. Никакого дискового I/O на главном потоке UI; `1 процесс = 1 файл записи` (без межпроцессных локов).
4. **Никакого декоративного шума в UI:** не добавлять баннеры/лейблы вроде `Secret redaction active`, `Flight recorder: 256 DEBUG`, живой просмотрщик NDJSON в шторке настроек, шаблонные чипы промптов на пустом экране, третью тёмную тему, легенду нулей `⚡1 ⏱0 ✓7` внутри `Todo` и псевдо-промпты `$ ` / `>>> ` перед кодом `Bash`/`Eval`.
5. **Не ломать и не дублировать уже существующее:**
   - `CodeBlockCard` (`RichContent.kt:461, 530`) уже имеет Wrap и Copy — не переписывать их, добавить только компактную метку языка и лёгкую 4-цветную подсветку.
   - `TableBlock` (`RichContent.kt:170-340`) и `ModelPickerSheet` (`:439-456`, бейджи `◆`/Vision/`contextWindow`/звезда) уже работают — сохранять.
   - Go CPA уже пишет ротируемый `<filesDir>/router/logs/main.log` (`5 MB`, `0005-sdk-logging.patch`) и пробрасывает `stderr` от `plugin_shim` (`0001-android-pluginhost.patch:183`) — Go-пайплайн не переделывать, просто включать его файлы в экспорт `.zip`.
   - `StreamingDock` уже удалён на `HEAD` — не возвращать. Пути файлов не делать кликабельными.
6. **Локальные проверки и CI (без тяжёлых локальных сборок в Termux):**
   - НЕ запускать `cargo build/test/nextest`, `gradlew`, `kotlinc`.
   - Перед каждым push: `rustfmt --check`, `python3 scripts/gen-protocol-dto.py --check`, `python3 scripts/enumerate-contracts.py --check`, `python3 .github/scripts/check-docs.py`, `git diff --check`, чистый `git status`.
   - Двойное саморевью до push (Pass 1: компиляция/импорты/API/контракты/D83; Pass 2: edge cases/потокобезопасность/90 Гц/секреты).
   - После зелёного `android-apk.yml` (включая `license-audit` и `rust-host-tests`) и `docs-lint.yml`: скачать APK `gh run download <run-id> -n agent-apk -R SklUpp/rust-agent --dir ~/apk/agent-<shortsha>`, проверить `.sha256` и обновить `docs/status/unified-continuation-plan.md`.

---

## II. PR-L — Сквозное логирование и диагностика (`UI` / `:server` / `:router`)

### 1. Новый чистый модуль `android/core/diagnostics`
- Зарегистрировать `:core:diagnostics` в `settings.gradle.kts` (чистый Android/Kotlin модуль без Compose, `:core:ui`, `:core:data`, `:core:native`), чтобы на него без циклов могли опираться `agent-app` и `:core:router-bridge`.
- **Единый формат NDJSON (`.jsonl`):**
  `{"ts":<epoch_ms>,"mono":<elapsed_ms>,"boot":"<4-hex>","lvl":"D|I|W|E|F","proc":"ui|server-kt|server-rs|router-svc","mod":"...","sid":"...","tid":"...","cid":"...","ev":"...","msg":"...","kv":{...}}`
- **Жёсткая изоляция 3 процессов в `AragentApplication.onCreate()`:**
  - Определять имя текущего процесса (`Application.getProcessName()` на API 28+, fallback `ActivityManager.runningAppProcesses` на API 26–27): main → `ui`, `:server` → `server-kt`, `:router` → `router-svc`.
  - Инициализировать `DiagLog.init(filesDir, proc)` ровно для своего потока (никакого общего файла между процессами!) и сразу ставить `Thread.UncaughtExceptionHandler` (синхронный дамп стека + последние 100 записей Flight Recorder в `filesDir/logs/crashes/crash-<ts>-<proc>.json` с цепочкой на предыдущий handler).
- **Асинхронная запись, Flight Recorder и редакция:**
  - Неблокирующий `Channel(512, BufferOverflow.DROP_OLDEST)` → фоновый writer (batch flush каждые `500 мс` или по `32` записи; немедленный flush на `ERROR`/`FATAL`). Потери считать счётчиком `log.dropped`.
  - In-Memory Flight Recorder: кольцевой буфер на `256` `DEBUG`-записей в RAM; в обычном режиме на диск пишутся `INFO/WARN/ERROR/FATAL`, а при любом `ERROR`/`FATAL`, краше, ANR или экспорте ring-буфер сбрасывается на диск.
  - Режим **Подробные логи (30 мин)**: включается пользователем (хранит `verboseUntilEpochMs` в префах, автоматически сбрасывается через 30 мин) → пишет `DEBUG` на диск + усечённые redacted-сниппеты `<= 512` символов.
  - Безусловный `LogRedactor` до диска и до Logcat: вырезает `Authorization`, `Bearer …`, `x-api-key`, `api_key`, `apiKey`, `managementSecret`, `secret`, `token`, `password`, `http.extraHeader`, `sk-…`, `ghp_…`, `gho_…`; заменяет абсолютные пути `filesDir` на `<app>`.
  - Зеркало в Logcat (`WARN`/`ERROR` всегда; `DEBUG` в debug-сборках) с тегами `Aragent.UI`, `Aragent.Scroll`, `Aragent.Jank`, `Aragent.Srv`, `Aragent.Engine`, `Aragent.Router` (`RuntimeException` в JVM unit-тестах перехватывать).
- **Хранение и квоты (`filesDir/logs/`):**
  - `current/{ui,server-kt,server-rs,router-svc}.jsonl` (`2 MiB` для `ui` и `server-rs`; `1 MiB` для `server-kt` и `router-svc`).
  - При ротации — переименование и асинхронное сжатие в `archive/<stream>.<N>.jsonl.gz` (до `4` архивов на поток).
  - Глобальный потолок каталога `logs/`: **`20 MiB`** (чистка самых старых `.gz` при старте и ротации). Папка `crashes/` защищена отдельной квотой (последние `20` файлов). Временные архивы `exports/` с TTL 24 ч.
- **Миграция существующих Kotlin-логгеров:**
  - Перевести `NativeLog` (`android/core/router-bridge/.../NativeLog.kt`) на делегирование в `:core:diagnostics` (сохраняя бинарную/API-совместимость для вызовов в `:core:router-bridge` и `agent-app`).
  - Заменить прямые вызовы `android.util.Log` в `agent-app` (`AgentChatViewModel`, `AgentService`, `AgentPreferences`, `AskCoordinator`, `ProtocolEventDecoder`, `RouterCredentials`) и `ModelPickerSheet` на структурированный `DiagLog`.

### 2. Rust-слой (`aragent-engine` + `aragent-android`)
- Добавить в корневой `Cargo.toml` (`[workspace.dependencies]`): `tracing = { version = "0.1.44", default-features = false, features = ["std"] }` (соответствует `Cargo.lock:7673`, не добавлять `tracing-subscriber`).
- В `crates/aragent-engine`: подключить `tracing.workspace = true`, заменить сырые `eprintln!` в `engine.rs:925` и `:961` на `tracing::warn!` / `tracing::error!`; добавить структурированные события (без сырых промптов/контента файлов!) для жизненного цикла хода/шага (`turn_id`, `step`, `stop_reason`, ретраи с `backoff_ms`), провалов валидации `prepare_call`, батчей `Shared`, отказов D7 `StagingStore`, `HookPipeline` / L3 TTSR, `Policy::evaluate` / `Approval` / `Ask` и `compaction.rs`.
- В `crates/aragent-android/src/log.rs`: реализовать лёгкий `tracing::Subscriber` (~150 LOC) с `try_send` в bounded канал и фоновым writer-ом в `<filesDir>/logs/current/server-rs.jsonl` (ротация 2 MiB + gzip, единый `LogRedactor`), с дублированием `WARN`/`ERROR` в существующий `__android_log_write` (tag `aragent`).
- В `crates/aragent-android/src/jni.rs`:
  - В `install_panic_hook` (`:28-36`) добавить синхронную запись дампа паники в `<filesDir>/logs/crashes/crash-<ts>-server-rs.json` (с `ts`, `boot`, `location`, redacted payload и backtrace).
  - Логировать события `bridge.rs` (заполнение `EVENT_CHANNEL_CAP` > 75%, `bridge.overflow`, приближение к `512 KiB` / `384 KiB`), адаптеров (`workspace`, `file_search`, `shell`, `git`, `web_search`, `eval_kernel` — `cid`, длительность, исход, redacted `stderr` при ненулевом exit code) и `store/journal.rs` (`recover_len`, `corrupt`, рост `> 50 MiB`).

### 3. UI-телеметрия, память и закрытие тихих `catch`-блоков
- **`FrameMetrics` (API 24+, на выделенном `HandlerThread`):** перехватывать `TOTAL_DURATION` > `2 * frameBudgetMs` (`> 22 мс` при 90 Гц, `> 33 мс` при 60 Гц, вычислять из `display.refreshRate`) с тегом текущей фазы (`streaming`, `ime_visible`, `visible_rows`, `expanding`). Снятие listener строго один раз под флагом + `runCatching` (защита от `IllegalArgumentException` при повторном `removeOnFrameMetricsAvailableListener`).
- **Переходы `FollowState`:** логировать только смену состояния (`PINNED_FOLLOW ↔ USER_INSPECTING ↔ USER_INTERACTING`) с причиной, `firstVisible`, `offset`, `viewportHeight` (никогда каждый пиксель скролла).
- **Память, ANR и выходы процессов:**
  - `onTrimMemory(level)` + замер PSS 3 процессов (`ActivityManager.getProcessMemoryInfo`) при старте, при `onTrimMemory` и в `meta.json` при экспорте.
  - Лёгкий main-thread stall watchdog (пинг раз в 2 с → дамп стека главного потока при зависании `> 2.5 с` в `crashes/anr-<ts>-ui.txt`).
  - На API 30+ (`Build.VERSION.SDK_INT >= Build.VERSION_CODES.R`) при старте: `ActivityManager.getHistoricalProcessExitReasons(packageName, 0, 10)` с дедупликацией по `(timestamp, pid)` → сохранять причины (`REASON_LOW_MEMORY`, `REASON_CRASH_NATIVE`, `REASON_ANR`, `REASON_EXCESSIVE_RESOURCE_USAGE` и т.д.) в `crashes/`.
- **Закрыть подтверждённые тихие `catch`-блоки (`scout-logging.md` §5):**
  - `AndroidAgentRuntime.kt`: `request` (`:274-279`), `drainEvents` (`:286-297`), `routerStatus`/`startRouter`/`stopRouter` (`:342-389`), teardown (`:249-266`), `handleConnectionLost` (`:196, :206, :441`).
  - `AgentChatViewModel.kt`: `send` (`:1245-1254`), `queue.drop` (`:1397-1405`), `invalidRuntimeResponse` (`:2774-2775`).
  - `ProtocolEventDecoder.kt`: `decodeAgentEvent` (`:182`), `resultOrNull` (`:264-266`).
  - `RouterClient.kt`: `awaitBind` timeout (`:194-195`).
  - `AgentService.kt`: `deviceTotalMemMb` (`:66`), `isInitSuccess` (`:204-206`).

### 4. `FileProvider`, экспорт `.zip` и минималистичный UI диагностики
- В `android/agent-app/src/main/AndroidManifest.xml` добавить `<provider android:name="androidx.core.content.FileProvider" android:authorities="${applicationId}.fileprovider" android:exported="false" android:grantUriPermissions="true">` с `res/xml/file_paths.xml`, открывающим **только** `<files-path name="diag_exports" path="logs/exports/" />`.
- Экспортёр `DiagnosticsExporter` собирает `logs/exports/aragent-diag-<YYYYMMDD-HHMMSS>.zip` (на `Dispatchers.IO`, предварительный flush всех потоков + сброс Flight Recorder):
  - `meta.json` (модель устройства, SDK, `refreshRate`, git SHA/версия сборки, RAM, живой PSS 3 процессов, активная модель, redacted-настройки);
  - `crashes/*`;
  - `merged-timeline.jsonl` (хронологическая склейка свежих событий из всех `.jsonl` по `ts`/`mono`);
  - `current/*.jsonl`, свежие `archive/*.jsonl.gz` и существующие `<filesDir>/router/logs/main.log*` (повторно прогнать через `LogRedactor` при упаковке).
- Шаринг через `ACTION_SEND` (`application/zip`) с `EXTRA_STREAM`, **`clipData = ClipData.newRawUri("", uri)`** и `FLAG_GRANT_READ_URI_PERMISSION`.
- **UI в «Настройки → Диагностика» (ровно 4 элемента, без лишнего хрома):**
  1. Переключатель **Подробные логи (30 мин)** (с показом оставшихся минут, пока включён);
  2. Строка объёма (`X.X / 20 МБ` + число крашей, если `> 0`);
  3. Кнопка **Экспорт диагностики (.zip)**;
  4. Кнопка **Очистить логи**.
- **Тесты PR-L:** unit-тесты `LogRedactor`, ротации/квоты 20 MiB, Flight Recorder flush on `ERROR`, `merged-timeline.jsonl` сортировки, Rust-тесты NDJSON subscriber + redactor + `engine.rs` без `eprintln!`.

---

## III. PR-D — Визуальная дизайн-система, шрифты, разделители и полировка

### 1. Палитра, темы и типографика (`android/core/ui/.../AragentTheme.kt`)
- **Убрать дефолтный Material-сиреневый:** в `BrandDarkColors` (`AragentTheme.kt:347-355`) заменить `primary = #D0BCFF`, `secondary = #CCC2DC`, `tertiary = #EFB8C8` на спокойный технический **`primary = Color(0xFF8AB4F8)`** (`onPrimary = Color(0xFF061325)`) и нейтральные slate `secondary` / `tertiary` — это автоматически чинит `AskSheet`, `ApprovalCard` (`AgentSheets.kt:567, 899, 952, 965`) и переключатели.
- **Добавить режим `Graphite`:** 2 тёмных режима (**AMOLED** `#000000` и **Graphite** `#0D0F14`) + существующие **Light** и **Dynamic** (выбор в настройках, сохранение в `AgentPreferences`).
- **4-уровневая тональная лестница (без теней, только поверхности + `1dp` hairline):**
  - Холст (`#000000` AMOLED / `#0D0F14` Graphite);
  - Контентные блоки (`#111318` + `1dp #1E222B` — тела карточек и `CodeBlockCard`);
  - **User Landmark** (`userMessageBg = #151E2E` + `1dp #24344D` вместо серого `#1C1C1C` на `:143`, верхний отступ бабла `20dp` — визуальные «главы» ленты);
  - Интерактивные листы и композер (`#181B22` + `1dp #2A303D`).
- **4 смысловые роли акцентов:** нейтральный серый (чтение/завершённое), `#8AB4F8` (активная работа/фокус), `#89D281` / `#FC3A4B` (diff и ошибки), `#E4C00F` (`Ask`, `Approval`, staged `AST edit`, кап `50+`, `ctx >= 65%`, при `>= 85%` — error-красный в `ChatStatusBar`).
- **Встроенные шрифты (OFL-1.1, без OEM-дефектов MIUI):**
  - Добавить официальные неизменённые static TTF в `android/core/ui/src/main/res/font/` (строго `snake_case` для AAPT2!):
    - из `rsms/inter` (НЕ из Google Fonts, чтобы был настоящий курсив): `inter_regular.ttf`, `inter_italic.ttf`, `inter_semibold.ttf`;
    - из `JetBrains/JetBrainsMono` (`v2.304`): `jetbrains_mono_regular.ttf`, `jetbrains_mono_medium.ttf`.
  - Прописать `FontFamily` в `AragentTypography` и `AragentMono` (`AragentTheme.kt:210-224, 417-462`), гарантировать `fontFeatureSettings = "tnum"` (`:255`) на всех живых счётчиках (время, токены, скорость, `ctx %`, таймер `Ask`, номера строк).

### 2. Система разделителей (БЕЗ точек `·` / `•`)
- Создать переиспользуемый компонент `MetaDivider()` в `core/ui` — рисованная черта `Box(Modifier.width(1.dp).height(10.dp).background(onSurfaceVariant.copy(alpha = 0.28f)))` с горизонтальными отступами `6.dp`.
- Применить единое правило по группам (и закрепить в `docs/specs/chat-ui-design-system.md`):
  - **Текстовые пары без иконок → `MetaDivider()` (`1dp × 10dp`):**
    - `ChatStatusBar`: `deepseek-v4.1-flash` ▏ `default` ▏ `ctx 1%`
    - Шапка группы: `28 действий` ▏ `5 файлов` ▏ `8s`
    - Время в `ChatTurnFooter`: `08:31` ▏ `8.1s`
  - **Метрики с иконками или цветом → только воздух `8–10dp` (без разделителей и без точек):**
    - Метрики `ChatTurnFooter`: `↑1.9k   ↓577   [cache]15.6k   ⚡79/s`
    - Слот 3 карточек тулов: `[doc] 2   +5/-2` / `×1   131ms` / `×1` в шапке группы
  - **Разрывы ханков в `DiffCard` → тонкая горизонтальная линия `1dp`** (вместо `···`).
  - **Диапазоны и иерархия → `:` и `/`** (`sample.py:10-40`, `+4/-2`, `7/8`).
- Проверить по `core/chat-ui` и `agent-app`, что в шапках, футерах и слотах фактов не осталось разделителей `·` / `•` (кроме маркеров списков Markdown).

### 3. MIT `FileIcons`, 5 визуальных силуэтов, `RichContent` и проводка `detailsFactsOf`
- **`core/ui/FileIcons.kt` (~80–100 MIT VectorDrawable XML из `Material Icon Theme 5.41.0`):**
  - Строго MIT (НЕ брать `vscode-icons` CC BY-SA 4.0); `tint = Color.Unspecified`; резолв имени файла до суффикса `:ranges`.
  - Показать 14dp иконку файла в `FilePreview` (`Read`, `Write`, `Glob`) и `DiffCard` (`Edit`, `Apply patch`, `AST edit`).
- **Различие 5 архетипов (`CodeOutput`, `FilePreview`, `DiffCard`, `MatchList`, `StructuredCard`):**
  - `CodeOutput` (`Bash`, `Eval`, `Git`): команда + тонкий `1dp` hairline-разделитель + `stdout` (без псевдо-промптов `$ `/`>>> `); при ошибке — тонкий бордовый бордер.
  - `FilePreview` (`Read`, `Write`, `Glob`) + `CodeBlockCard` (`RichContent.kt:461`): лёгкая **4-цветная подсветка синтаксиса** (ключевые слова, строки, комментарии, числа — ~12 основных языков, вычисляется вне `@Composable` с кэшированием и капом 4 KiB / 15 строк для inline-превью); в `CodeBlockCard` вернуть компактную метку языка (если задана) рядом с существующими Wrap/Copy.
  - `RichContent.kt` + `MarkdownParser.kt`: добавить парсинг Markdown-ссылок `[label](url)` с кликабельностью через `LocalUriHandler` **строго для `http://` и `https://`** (любые другие схемы рендерить как обычный текст).
- **Проводка `detailsFactsOf` (`ToolPresentation.kt:3137`) + `web_search.rs`:**
  - Читать в `detailsFactsOf` уже существующие поля `details` из `grep.rs:256-268` (`matches`, `matchingFiles`, `limitReached`, `outputTruncated`, `skippedUnreadable`) и `ast_grep.rs:156-164` (`totalMatches`, `matchesReturned`, `limitReached`), убрав хрупкий regex-разбор `grepSkippedCount` (`:1321-1323`).
  - В `crates/aragent-engine/src/tools/web_search.rs:115-119`: добавить в `details` опциональный массив `sources: [{ title, url, snippet }]` (если бэкенд вернул структурированные результаты) + `count`; в `MatchList` рендерить компактные строки источников (заголовок + домен + 1 строка сниппета) при наличии `details.sources` с graceful fallback на текст.
- **Сверка с `HEAD` по оставшимся UX-пунктам (добрать, если ещё не закрыты в предыдущем PR):**
  - `reverseLayout = false` + `FollowState` + локальный `softFollow` в `Thinking` + изоляция `isActive` + снос `⋮` / long-press меню + `Todo` коалесценция по всей группе + сворачивание `AskSheet`/`ApprovalCard` свайпом вниз + `FullTextDialog` на `LazyColumn` + `.aragent-tmp` в `pi-walker`.

### 4. D83 License Audit в `.github/workflows/android-apk.yml`
- Обновить шаг `Assemble THIRD-PARTY-NOTICES.apk.txt` (`android-apk.yml:670+`):
  - Добавить полные тексты лицензий и копирайты **SIL OFL 1.1** для `Inter` (`rsms/inter`, пин версии + SHA-256) и `JetBrains Mono` (`v2.304`, пин SHA-256) и **MIT** для `Material Icon Theme` (`5.41.0`, пин SHA-256).
  - Добавить `grep -q`-проверки этих трёх записей в post-write assert (`:939+`), чтобы `license-audit` гарантированно проверял их наличие.

---

## IV. Как начать прямо сейчас
1. Прочитай `git log --oneline -n 10` и текущие изменённые файлы чата на `HEAD`, выведи короткую дельту (что уже закрыто, что идёт в **PR-L**, что идёт в **PR-D**).
2. Синхронизируй `docs/specs/chat-ui-design-system.md` и `docs/status/unified-continuation-plan.md` (отдельный docs-коммит с `check-docs.py`, `enumerate-contracts.py --check`, `git diff --check`).
3. Сразу переходи к реализации **PR-L (Logging & Diagnostics)** с тестами, двойным саморевью, CI и проверкой APK `.sha256`. После зелёного PR-L переходи к **PR-D (Visual Design System & Polish)**.

## V. Дополнение 2026-12-28 (приоритет источников + решения по конфликтам)

Приоритет при расхождениях: **мокап > правила > этот мастер-план > сводки**.
Мокап: `docs/status/pr-d-hybrid-monochrome-mockup.html` (Hybrid Monochrome MD3;
поведение/иерархия/паттерны, значения — из темы приложения, demo-данные не хардкодить).
Правила: `docs/status/pr-d-interface-rules.md`.
Файл `docs/Chat Containers Interactive Prototype.html` удалён пользователем
(заменён мокапом; демо-хром в приложение не переносить, как и раньше).

Решения владельца (2026-12-28, после сверки; приоритет мокап > правила > текст,
явные вердикты владельца выше):
- **Q-DYN — RESOLVED (keep):** темы AMOLED/Light/Dynamic + переключатель в
  настройках (активный сайдбар); Graphite добавлен рядом. Dynamic не удаляется.
- **Q-CACHE — RESOLVED (keep):** cacheRead-сегмент с иконкой остаётся (вердикт
  владельца); мокап-футер без кэша — демо-расхождение, не норматив.
- **Q-PAL — RESOLVED (mockup ladder):** палитра из мокапа L0–L4 принята в
  тему (AMOLED `#000/#0E0E11/#17171C/#212128/#2C2C36`, Graphite `#0D0F12/#15171C/
  #1E2128/#282C35/#343945`, Light — инверсия `#FFF/#F2F2F2/#E8E8E8/#DEDEDE/#D3D3D3`;
  hairline-альфы мокапа заменены непрозрачными эквивалентами outline/outlineVariant).
  Лестница выровнена по стандартным тоновым ролям MD3 surfaceContainer*.
- **Q-USER — RESOLVED (mockup variant A, владелец):** бабл по мокапу — фон
  L2 (`surfaceContainerLow`), без бордера, форма `12/12/3/12`, ширина 88%,
  без подписи роли; 48dp min-height оставлен невидимой touch-зоной
  (правила). Поля `userMessageBg`/`userMessageBorder`/`userMessageText`
  удалены из extended-палитры как мёртвые.
- **Q-FULL — RESOLVED (done in PR-D follow-up):** FullTextDialog вкладки —
  мультифайл по файлам, пара ввод/вывод двумя вкладками, позиция `1/3` в
  подзаголовке, Copy копирует активную вкладку, LazyColumn-виртуализация сохранена.
- **Рельсы:** 3dp по мокапу (уже в коде), текст «4dp полоса» §1 — неточность сводки.
- **Q-GREP-ICON — RESOLVED (done):** счётчик совпадений grep — иконка
  «кольцо с точкой» (`AragentIcons.Outlined.MatchRing`) перед числом в
  слоте фактов, по мокапу/правилам; ноль — тем же счётчиком. Полный
  аудит мокапа: `docs/status/pr-d-mockup-audit-2026-12-28.md`.
- **Хвосты ревью (разрешено чинить):** user-bubble border подключён;
  webSourceDomain lowercase + scheme-less guard; webSourcesOf http(s)-only;
  токенизатор: Python `'''` и `$#`/`${#` не-комментарий. Nested template
  literals JS — косметика подсветки, оставлено как есть.

## Закрытие PR-D (2026-12-28)

Коммиты `619a9695..a81922de`; двойные ревью срезов D-A/D-B/D-C +
`RevPrDFollowup` (REQUEST-CHANGES → исправлены → PASS); зелёный CI
`52300425423` (все джобы); APK `~/apk/agent-a81922de/agent-app-release.apk`
(63,898,676 bytes, sha256
`7fa198f60dc0482e2d4329be377d9fda0edd3f46934988ee873756e96e417ff5`,
`sha256sum -c` OK). Дальше — PR 4.0 (Phase 2). Q-GREP-ICON закрыт
follow-up коммитом с иконкой `MatchRing`.
