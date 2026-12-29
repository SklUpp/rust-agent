---
title: "RFC: four-wave architecture and optimization audit at HEAD 83dc70bc (2026-12-29)"
kind: status
status: active
date: 2026-12-29
updated: 2026-12-29
domain: cross-platform
---

# RFC — сквозной аудит 4 волн на HEAD `83dc70bc`

Read-only ресерч (4 скаута, HEAD верифицирован по коду, не по статус-тексту).
Фаза 3 (реализация) — только после гейта владельца. Гипотеза «Волны 0–2
закрыты, Волна 3 в основном закрыта» частично фальсифицирована: A5/A6/A8
аудита фактически не закрывались (закрыты смежные митигации), A2/A9 закрыты
сменой семантики, хвосты PR 4.1/4.3/4.5/4.6 и `AgentRole`/`TaskTool`
отсутствуют.

## 1. Статус HEAD, дельта vs аудит `67bd6665`, матрица пересечений

HEAD `83dc70bc` на `main`, дерево чистое, `main` = `origin/main`, stash
пуст. Docs: 61 файл; аудит-база — `architecture-audit-2026-12-29-part{1,2}.md`
(якоря A1–A20), диапазон `67bd6665..HEAD` — 54 коммита.

Инварианты на HEAD: engine-портируемость PASS
(`crates/aragent-engine/Cargo.toml:11-20`); 3 процесса PASS
(`android/agent-app/src/main/AndroidManifest.xml:32`,
`android/core/router-bridge/src/main/AndroidManifest.xml:9`);
minSdk 26/targetSdk 28/arm64-v8a/useLegacyPackaging PASS
(`android/agent-app/build.gradle.kts:17,18,23,39`); Binder PASS строже
плана (`crates/aragent-android/src/bridge.rs:351` 512 KiB, `:360` 384 KiB,
`:34` 1024, `:44` reserve 64); 16 KB-алignment PASS по
`.github/scripts/check-16kb-elf.sh`; D83-in-APK PASS
(`.github/workflows/android-apk.yml:1360-1397` доставка, `:1422` assert).

Дельта A1–A20:

| Статус | ID | Доказательство на HEAD |
|---|---|---|
| CLOSED (11) | A1, A4, A7, A10, A11, A12, A13, A14*, A16, A17, A18 | `bridge.rs:56,62`; `android-apk.yml:1422`; `crates/aragent-engine/src/hooks.rs:485`; `bridge.rs:973-1008`; `crates/aragent-android/src/git.rs:58` + `crates/pi-vcs/src/git/cli.rs:106-107`; `crates/aragent-android/src/eval_kernel/kernel.rs:728,734`; `RichContent.kt:85,98`; `Cargo.toml:318`; `crates/aragent-android/src/store/blob.rs:32,224`; `crates/pi-vcs/src/git/mod.rs:54` + `git.rs:123-129`; `RouterService.kt:66-74` (*A14 с остатком `tokio-util/full`, `Cargo.toml:319`) |
| CHANGED (4) | A2, A9, A15, A19 | A2: `max_text_bytes` всё ещё 1 MiB (`crates/aragent-engine/src/engine.rs:106`); вместо cap — admission-drop+resync 384 KiB (`bridge.rs:151-154`); oversized `request()`-ответы по-прежнему теряются. A9: ranked top-K в адаптере (`crates/aragent-android/src/file_search.rs:278`), но `crates/pi-walker/src/lib.rs:793-822` внутри collect-all. A15: дубли-группы 85 → 85, workspace-edges едины. A19: `:app` отключён без `-PincludeLegacy` (`android/settings.gradle.kts:27`), не удалён |
| STILL OPEN (5) | A3, A5, A6, A8, A20 | A5: re-escape конверта `crates/aragent-android/src/jni.rs:174`. A6: повторный JSON-parse в VM `AgentChatViewModel.kt:1880` (конверт парсится в `AndroidAgentRuntime.kt:57-73`). A8: `ChatStateReducer.kt:81,122` full-copy assistant-дельты. A3: 192 MiB прямой / 64 MiB shim, RamProfile в `:router` не пробрасывается, устройство NO_DEVICE. A20: `android/agent-app/build.gradle.kts:49` debug-подпись |

NOT FOUND в активном стеке (подтверждено поиском): `settings.catalog/set`
(только legacy `crates/aragent-jni/src/bridge.rs:351`); загрузчик
`hooks.json` и JS-ветка eval-kernel (PR 4.4 на нуле — стоп честный);
`AgentRole`, `TaskTool`, трейт `SkillStore`; `session_search`, экспорт
сессий; standalone `WorkspaceFileIndex` в `:agent-app`; thinking-селектор,
slash-меню, `@`-автодополнение; Rich Display `displays[]`;
`PARTIAL_WAKE_LOCK`/`RemoteInput`/интерактивные нотификации в agent-app;
форвард RamProfile в Go; `fastproot`.

Матрица пересечений (HOT = риск конфликтов при рефакторинге):

| Файл | Потоки | Риск |
|---|---|---|
| `crates/aragent-engine/src/engine.rs` (423 + `engine/tests.rs` 7826) | Block 4, волны 1–3, PR-L | HOT — правки только в фасаде |
| `crates/aragent-android/src/bridge.rs` (1204) | Block 4, A1/A2/A10 | HOT — фиксы A5/A6/A2 сюда |
| `crates/aragent-android/src/git.rs` | Block 4, A11+A17 | HOT — инвариант op_lock+release |
| `crates/aragent-android/src/jni.rs` | PR-L (panic), W3 (wire) | HOT — фикс A5 |
| `AgentChatViewModel.kt` (3055) | Block 4, A6/A8/A13, PR-L, PR-D | HOT — 4 потока |
| `ports.rs`, `RichContent.kt`, `ChatToolCards.kt` (3828), `Cargo.toml`/`Cargo.lock` | по 2–3 потока | Средний |

## 2. RFC по волнам: остаточные зазоры и дизайны

### Волна 0 — Safety, D83, утечки

D83 (A4) и A18 закрыты. Остатки:

- **G1 — eval_kernel: молчаливый дроп oversized-кадра (medium).** Кап при
  чтении есть (`kernel.rs:721,728,734` `append_capped` с `MAX+1`, кап
  `MAX_FRAME_BYTES=8MiB` `:40`), но при oversize строка дропается без
  события (`:745-747`): тул не получает ошибки и ноты, ридер держит
  8 MiB capacity всю жизнь. Дизайн: `KernelEvent::OversizedFrame { approx_bytes }`
  (enum `:50-57`), эмиссия один раз на oversized-строку; в `execute` —
  `on_chunk("[eval frame exceeds 8 MiB cap; dropped]\n")` + `truncated=true`
  без смены статуса при последующем `done`; `line.shrink_to_fit()` после
  oversize; профилактика в `runners/runner.py:78` (мерять сериализованную
  строку, giant image-бандлы → `blob:elided`). Тесты:
  `oversized_frame_is_dropped_and_following_frames_parse`,
  `oversized_frame_surfaces_drop_note`. Отклонено: убийство ядра (теряются
  переменные сессии), fail execute (done всё равно придёт).
- **G2 — CellCollector без капа displays (medium).** `port.rs:99-104`
  `push_display` без лимита; быстрый цикл `display()` с мегабайтными
  картинками растит RSS до таймаута ячейки (текст капается `:87-97`, displays — нет).
  Дизайн: `displays_bytes: usize`, `MAX_DISPLAY_OUTPUTS=32`,
  `MAX_DISPLAY_BYTES=16*1024*1024`; стоимость Image=`data.len()`, Json —
  сериализация с ранним выходом, Markdown=`text.len()`, Status=0; превышение
  → не пушить + `truncated=true`. Тесты: `cell_collector_caps_display_count_and_bytes`,
  `cell_collector_marks_truncated_on_display_overflow`.
- **G3 — RouterService.onDestroy: stop на main thread (low).** Порядок верный
  (`RouterService.kt:71-72` stop до `quitSafely()`), но `RouterJni.stop()`
  документирован «must not run on the main thread» (`RouterJni.kt:7-8`) и
  ждёт до 15 s (`router.go:49`) — риск ANR. Дизайн: stop на handler-потоке с
  latch-join 4 s, затем `quitSafely()`; по истечении — лог + teardown (Go
  умрёт с процессом `:router`). Тестируемость: шов `RouterStopper`,
  тест порядка stop→quitSafely.

### Волна 1 — IPC/Binder v2

Бюджеты (`bridge.rs:34,44,47,56,62`), durable-разметка (`bridge.rs:70-82`),
packed overflow + head-of-batch маркер + resync-гейты (`bridge.rs:443-488`,
`AgentChatViewModel.kt:1787-1797,1941-1951`), admission-cap 384 KiB
(`bridge.rs:360`), унифицированный `parcel_cost` (`bridge.rs:375-379` →
`domain.rs:849`) — закрыты с тестами. Остатки:

- **G4 — re-escape + double text-parse (A5/A6, perf).** `jni.rs:174`
  `json!({"events": batch.events}).to_string()` переэкранирует готовые
  JSON-строки; Kotlin: конверт целиком (`AndroidAgentRuntime.kt:58`), затем
  каждое событие снова (`AgentChatViewModel.kt:1880`). Дизайн (транспорт
  String/AIDL не трогаем): `Bridge::events` отдаёт `serde_json::value::RawValue`
  (фича `raw_value`), конверт без повторного экранирования; учёт стоимости —
  plain UTF-16 сериализованного текста (как снапшоты, `domain.rs:874`), при
  том же 512 KiB батч несёт больше quote-heavy JSON; Kotlin `parseEventBatch`
  возвращает `List<JsonObject>` напрямую — минус один text-parse. Битый
  элемент валит весь parse → существующий `transportLost`+resync.
  Тесты: `drain_envelope_events_are_raw_objects`, `parseEventBatch_returnsJsonObjects`.
  Отклонён немедленный переход на ByteArray: UTF-16-цены уже зафиксированы
  константами и учтены; RawValue даёт главный выигрыш при нулевых изменениях AIDL.
- **G5 — `request()` без капа размера ответа (minor, хвост A2).** Соединение
  не рвётся (`AndroidAgentRuntime.kt:321-346`), но oversized-ответ теряется
  с generic error; Rust-сторона капа не имеет (`bridge.rs:1139-1154`).
  Дизайн: после `encode_response` проверка parcel-стоимости против порога
  ~768 KiB → структурированная ошибка TooLarge с именем метода (не truncate —
  ломает JSON); пагинация списочных методов — отдельно в движке. Тест:
  `request_returns_structured_too_large_for_oversized_reply`.

### Волна 2 — CPU/RAM/VCS/Go

TTSR borrowed без клонов (`hooks.rs:485` `check_buffer`, матчеры exact-only
`:165-171`, не substring/regex), Tokio LOW 2/16 HIGH 4/32 (`bridge.rs:977-980`),
`op_lock`+release внутри лока (`git.rs:123-129`), BlobStore 256 MiB evict
(`blob.rs:32,101,224`) — закрыты. Остатки:

- **A8-хвост — assistant-дельта full-copy.** `ChatStateReducer.kt:81,122`
  (`text + delta` на каждое событие); tool-буферы закрыты `capTailAppend`
  (`StreamBufferCaps.kt:37`, вызовы `AgentChatViewModel.kt:2546,2615,2637`,
  капы 32768/8192). Дизайн: StringBuilder-аккумулятор на пузыре в редьюсере с
  cap-tail семантикой (`StreamBufferCaps`); коалесценция декодера
  (`ProtocolEventDecoder.kt:438,444`) смягчает, но не устраняет. Legacy-копия
  `android/feature/chat/.../ChatViewModel.kt:2093` — frozen-зона, вне скоупа.
- **A9-хвост — walker материализует всё дерево.** `crates/pi-walker/src/lib.rs:793-822`
  collect → rank → truncate; порядок уже задан тотально (mtime+path,
  `:1170-1178`), `limit=0` корректно пуст (`:1128-1131`). Дизайн: bounded
  top-K heap, пик RAM O(K); адаптер уже на ranked (`file_search.rs:278`).
  Тестов на ranked/limit=0 нет — characterization первыми (W2-TEST).
- **VCS-мелочи:** `--no-optional-locks` только при `read_only`
  (`crates/pi-vcs/src/git/cli.rs:106-107`), литералов `read_only:true` у вызовов
  не найдено — покрытие подтвердить и поставить флаг read-путям; теста
  `evict_to_budget` нет.
- **A3 — RamProfile в `:router` не пробрасывается; NO_DEVICE.** Источники:
  прямой путь 192 MiB (`router-android/patches/cpa/0002-android-runtime.patch:27`),
  shim 64 MiB (`0001-android-pluginhost.patch:616`, override `:617`).
  `RouterConfigs.kt:34-71` env не эмитит. Дизайн (без правки патчей): поле
  `goMemLimitBytes` в start-envelope → `Setenv` обоих переменных до
  `enforceConfig` (точка `router.go:819`). Значения — только после замеров
  (`dumpsys meminfo` PSS трёх процессов + `GODEBUG=gctrace=1`, методика в
  `docs/status/go-router-ram-measurement-a3.md`); `adb` есть, `adb devices` пуст.
- Прочее закрыто и не перепроектируется: detailsJson retention 8 Mi chars
  одним проходом (`DetailsRetention.kt:16,30-62`), markdown off-Main >8 Ki
  (`MarkdownCache.kt:22`, `RichContent.kt:85,98`), large-card presentation
  off-Main >64 Ki chars (`ChatToolCards.kt:173,1691`).

### Волна 3 — Контракты, тесты, распилы

Ядро подтверждено: срезы E1–E4/K1–K7a на месте (`engine.rs` 423,
`session_actor.rs` 1552, `app_host.rs` 952, `engine/tests.rs` 7826,
`ToolPresentation.kt` 4301 → 1813, срезы 162–640 строк). SessionActor:
37 из 42 полей `pub(crate)` (`session_actor.rs:45-160`) — цена фасада E3.
Остатки:

- **Attachment-лимиты зеркалятся:** `crates/aragent-engine/src/domain.rs:151-153`
  (`MAX_ATTACHMENTS=4`, `MAX_ATTACHMENT_BYTES=2MiB`) ↔
  `AgentChatViewModel.kt:331-332` (`MAX_PENDING_ATTACHMENTS`, `MAX_ATTACHMENT_BYTES`),
  parity-теста нет. Дизайн: `limits{maxAttachments,maxAttachmentBytes}` в
  protocol hello-ответе (значения из domain), DTO-генерация уже существует;
  Kotlin читает с фолбэком на константы; до протокола — parity-pin
  `attachmentLimitsMatchEngineContract`.
- **~20 локальных транкатеров Rust** разной семантики (`args.rs:270,288`,
  `compaction.rs:90`, `context_build.rs:49`, `skills.rs:167`, `domain.rs:920+`,
  `memory_store.rs:505-513` инлайн-цикл и др.) без общего примитива. Дизайн:
  `pub(crate) fn floor_char_boundary(s: &str, max: usize) -> usize` в `args.rs:270`
  рядом с `truncate_text`; мигрировать byte-truncate места; семантики применения
  остаются локальными. Расхождение `diff.rs` 200/500 — **не баг**: два разных
  wire-формата, запинены тестами (`diff.rs:537,541,565,579`) — слияние отклонено.
- **Маркер `[grep output truncated]` литералом в двух языках**
  (`crates/aragent-android/src/file_search.rs:619` ↔
  `GrepWebPresentation.kt:199`), именованной константы нет. Дизайн:
  `pub const GREP_OUTPUT_TRUNCATED_MARKER` в Rust, `internal const val` в Kotlin;
  контракт держат обе стороны + существующий тест `ToolPresentationTest.kt:1210`.
- **MemoryStore:** WAL проверяется (`memory_store.rs:338-344`), `busy_timeout`
  5 s (`:337`), триггер `memories_fts_au` (`:125`) с тестами (`:1575,1610`) —
  на месте. Recall-bump неатомарен: цикл UPDATE в autocommit
  (`memory_store.rs:440-490`), при ошибке на k-й строке bump частичен.
  Дизайн: одна `Immediate`-транзакция (образец `:393`) на SELECT+UPDATE,
  один `now`; тест `recall_bump_is_atomic_when_update_fails` (RAISE-триггер
  в фикстуре). `synchronous=FULL` (`:345`) и отсутствие `cache_size`/`mmap_size`
  — только по замерам; `mmap_size=0` является SQLite-дефолтом.
- **Тестовые дыры** (локальных тестов нет): `app_host.rs` (косвенно 28 ссылок
  в `engine/tests.rs`), `session_actor.rs` (косвенно ~100 тестов, инварианты
  `history_clean`/`pending_tool_calls`/cooldown напрямую не зафиксированы),
  `queue.rs` частично, `tool_scheduler.rs` частично, `budget.rs` (46 строк,
  капы 200_000/24 MiB без единого теста), `mismatch.rs` (89), `:core:router-bridge`
  (`src/test` отсутствует при объявленном junit в `build.gradle.kts`).
  План точных имён: `app_host_unknown_method_is_invalid_method`,
  `session_actor_clean_batch_restores_history_clean`,
  `session_actor_compaction_cooldown_suppresses_retrigger_until_deadline`,
  `queue_drop_queued_removes_match_only_and_preserves_fifo`,
  `budget_charge_edits_rejects_over_max_batch`,
  `mismatch_context_marks_anchors_and_bridges_gaps`,
  `respond_text_returns_panic_response_on_panic` (выделить чистую функцию из
  `jni.rs:51` без `Env`), Kotlin `errorPayloadsMatchWireContract` (константы
  `RouterIpc.kt:4-15`). Robolectric отклонён до выделения pure-core.
- **Неразрезанные god-files:** `ChatToolCards.kt` 3828 (Composable-карточки
  целиком в hub'е), `AgentChatViewModel.kt` 3055 (срезы есть, VM остался самым
  большим), `engine/tests.rs` 7826 одним файлом (~100+ тестов). Резать при
  следующем содержательном изменении файла (ChatToolCards — по видам инструментов
  с dispatch через `ToolRendererRegistry`), не ради метрики.
- **A14-хвост:** `tokio-util/full` (`Cargo.toml:319`) тянет `signal`/`socket2`/`mio`
  в Android-замыкание; сужение — только после `cargo tree -e features` аудита
  по потребителям (`signal` нужна rmcp/brush-core транзитивно).
- **A19:** `android/app` и legacy-модули существуют, отключены решением
  владельца (`android/settings.gradle.kts:24-36`) — задокументировано, не удалено.
- **A15:** прямые пины переведены (base64 0.23, sha2 0.11 только android,
  parking_lot 0.13); остаточные пары — транзитивные вне writeset
  (`jaq-std` → base64 0.22.1; `pi-builtins` sha2 0.10+asm и `uucore` 0.8 →
  sha2 0.10.9; `cached`/`prodash` → parking_lot 0.12.5). Всего 85 групп дублей.

## 3. PR Blueprint

| PR ID | Волна | Зависимости | Файлы (core) | Инварианты | Тесты | DoD |
|---|---|---|---|---|---|---|
| DOC-FIX | 3 | — | `docs/status/unified-continuation-plan.md` | — | check-docs | Статусы A2/A5/A6/A8/A9 и хвосты PR 4.x приведены к коду |
| W0-G1 | 0 | — | `eval_kernel/kernel.rs`, `runners/runner.py` | frame-cap 8 MiB | 2 теста G1 | Oversize виден тулу, поток не рассинхронизирован |
| W0-G2 | 0 | — | `eval_kernel/port.rs` | display-cap | 2 теста G2 | Displays ограничены константами |
| W0-G3 | 0 | — | `RouterService.kt` (+ шов) | порядок stop→quit | ordering-тест | Нет блокировки Main сверх порога |
| W1-G4 | 1 | — | `bridge.rs`, `jni.rs`, `AndroidAgentRuntime.kt`, VM | бюджет 512 KiB, reserve | raw round-trip, Kotlin parse | 0 re-escape, 1 text-parse |
| W1-G5 | 1 | — | `bridge.rs` (`request`) | TTL-семантика связности | TooLarge-тест | Oversized RPC = структурированная ошибка |
| W2-TEST | 2 | — | тесты `pi-walker`, `blob.rs` | — | ranked/limit=0, evict | Characterization зелёна до рефакторинга |
| W2-A8 | 2 | W2-TEST | `ChatStateReducer.kt` | caps 32Ki/8Ki | reducer-тесты | Нет full-copy на дельту |
| W2-A9 | 2 | W2-TEST | `crates/pi-walker/src/lib.rs` | порядок mtime+path | ranked-тесты | Пик RAM обхода O(K) |
| W2-RAM | 2 | замеры устройства | envelope, `router.go`, `RouterConfigs.kt` | без слепых срезов | env-тест | Профиль доходит до Go; значения по замерам |
| W3-ATTACH | 3 | — | `domain.rs`, DTO-gen, VM | лимиты из движка | parity-тест | Один источник attachment-лимитов |
| W3-TRUNC+MARKER | 3 | — | `args.rs`, `file_search.rs`, `GrepWebPresentation.kt` | — | char-boundary тесты | Примитив + именованные маркеры |
| W3-RECALL | 3 | — | `memory_store.rs` | триггер `memories_fts_au` цел | atomicity-тест | Recall-bump атомарен |
| W3-TESTS | 3 | — | `app_host`, `session_actor`, `queue`, `tool_scheduler`, `budget`, `mismatch`, router-bridge | — | ~15 тестов по списку §2 | Модули покрыты локально |
| W3-SPLIT | 3 | W1-G4 | `ChatToolCards.kt` (VM — при касании) | dispatch через registry | существующие UI-тесты | Hub разрезан при следующем изменении |
| A20 | — | владелец | keystore + CI secrets вне репо | релиз не на debug-ключе | подпись релиза | Внешнее действие, кодом не закрывается |

Порядок: DOC-FIX + W0-G1/G2/G3 параллельно (дизоинктные файлы) → W1-G4/G5
последовательно (HOT `bridge.rs`/`jni.rs`) → W2-TEST → W2-A8/A9 → W3 дешёвые
пункты → W3-SPLIT последним.

## 4. Развилки на решение пользователя

| Вопрос | Вариант A | Вариант B | Рекомендация |
|---|---|---|---|
| JNI-транспорт (G4) | RawValue-конверт, AIDL без изменений | Length-prefixed `ByteArray`, смена AIDL | **A** — выигрыш тот же, риск нулевой |
| Oversized `request()` (G5) | Структурированная ошибка TooLarge (~768 KiB) | Пагинация в движке сразу | **A сейчас**, пагинация по методам позже |
| Assistant-дельта (A8) | StringBuilder-аккумулятор в редьюсере | Увеличить коалесценцию в декодере | **A** — устраняет копию, не маскирует |
| Walker (A9) | Bounded top-K heap | Оставить collect (RAM O(N)) | **A** — порядок уже задан тотально |
| RamProfile→Go (A3) | Envelope-поле `goMemLimitBytes` | Только env из Kotlin | **A после замеров**; до замеров 192/64 не трогать |
| PR 4.4 (qjs+hooks) | Security Gate, затем loader | Реализация за флагом до гейта | **Гейт** — инвариант §I.6 нерушим |
| Release-подпись (A20) | Владелец: keystore+secrets, затем код | Остаться на debug-подписи | **A**; до этого релиз помечать debug-signed |

Гейт: реализация (Фаза 3) начинается только после явного выбора пользователя
по развилкам и стартовому PR. Рекомендуемый старт: DOC-FIX + W0-G1.
