---
title: "RFC: four-wave architecture and optimization audit at HEAD 83dc70bc (2026-12-29)"
kind: archive
status: superseded
date: 2026-12-29
updated: 2026-12-29
superseded_by: "docs/status/unified-continuation-plan.md"
archived_reason: "dated RFC snapshot at 83dc70bc; open G/A tails carried into the unified plan current queue"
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

**Решения гейта (владелец, 2026-12-29):** G4 = вариант A (RawValue-конверт,
`parcel_cost` батча — plain UTF-16 без двойного escape-пересчёта,
JSON-инвариант тестами). G5 = вариант A, порог **512 KiB** (не 768 —
не бить общий 1 MiB Binder-буфер параллельно с `drainEvents`). A8:
наивный StringBuilder отклонён; вместо W2-A8 — **W2-UI-LOCK** (MarkdownCache
double-checked вне лока, DetailsRetention на пути снапшота, ключ `lastBlocks`
по идентичному входу). G3: latch **1.0–1.5 с**. A9: bounded top-K heap после
W2-TEST + фикс `limit == 0` при `is_file()`. В W2-TEST включён аудит
`read_only=true` в pi-vcs git CLI. A3 отложен до замеров на устройстве.
PR 4.4 стоп до Security Gate; A20 вне код-цикла. Старт Фазы 3: DOC-FIX →
W0-G1 → W0-G2 → W0-G3 последовательными коммитами.

**Дельта-разбор vs исходный план (решения владельца; принятое — не долг):**

| Пункт дельты | Решение | Обоснование |
|---|---|---|
| A1 единый 4 MiB без bridge-коалесценции | ACCEPTED | 4 MiB ordinary + 4 MiB control-reserve; коалесценция в Kotlin-декодере на poll-тик; 12 MiB бессмыслен при resync |
| A2 без сплита в артефакт | Частично G5 | Сплит live-событий — оверинжиниринг; нужен только TooLarge 512 KiB в `request()` |
| A5+A6 re-escape/double-parse | W1-G4 | Крупный реальный долг горячего пути; RawValue без смены AIDL |
| A8 StringBuilder в проекторе | SUPERSEDED → W2-UI-LOCK | Наивный StringBuilder не убирает O(N); чинить MarkdownCache/lastBlocks/DetailsRetention-снапшот |
| A9 walker collect-all | W2-A9 по-другому | Bounded top-K heap (O(K) RAM, порядок точный) + `limit==0` при `is_file()`; старый limit+margin ломал mtime-сортировку |
| A11 std-mutex | ACCEPTED | Строже tokio-Mutex; хвост — только `read_only` аудит в W2-TEST |
| A17 release-after-op | ACCEPTED | Для 4 ГБ лучше LRU: 0 удержанной pack-памяти в простое |
| rpc_dispatch.rs | ACCEPTED (не выделять) | engine.rs 11408→423 — цель распила достигнута |
| Транкатеры/нормализаторы/маркер/лимиты | W3 частично | Слияние diff 200/500 и pi-agent чистка — не долг; делать ATTACH-probe, маркер-константу, `floor_char_boundary` |
| MemoryStore PRAGMA | Только W3-RECALL | Дефолты mmap/cache приняты; FULL безопаснее NORMAL; обязательна только транзакция recall-bump |
| A14/A15/A19 хвосты | ACCEPTED | Транзитивные дубли не форкаем; tokio-util/full — P2 позже; :app отключён |

Фаза 3 идёт: DOC-FIX (`c76501f6`), W0-G1 (`b833fc33`), W0-G2 (`3e26e89b`),
W0-G3 (`3ad69897`) влиты последовательными коммитами; каждый шаг — с ревью.

---

## Приложение A. Фаза 1 полностью (HEAD/роадмеп/матрица/NOT FOUND)

Состояние репозитория дословно: `git status -sb` → `## main...origin/main`;
`git rev-parse --short HEAD` → `83dc70bc`; stash пуст. Ветки:
`main` + локальные `omp/task/{DecompE3Actor,DecompK5Facts,DecompK7Ask,FixBashCancelReview,ImplRustAndroid,ImplWave1LiveEventsDto,ImplWp1bMinting,ImplWp2bGit}`,
remote только `origin/main`. База `67bd6665` — docs-переезд (33 файла
status→archive); аудит-док добавлен сразу после (`e8f2cf50`, `3dbc9567`).
Инвентарь `docs` — 61 файл: нормативные (`unified-continuation-plan.md`
926 строк на момент ресерча, `contracts/*` ×3, `architecture-decisions.md`,
`chat-ui-design-system.md`, `minimal-agent-router{,-implementation}.md`),
аудит-база part1 (236) + part2 (86), мастер-планы в `archive/` (superseded),
26 архивных досье.

Состояние PR 4.0–4.6 по коду HEAD:

| PR | Факт |
|---|---|
| 4.0 | Есть: порт `ArtifactStore` (`crates/aragent-engine/src/ports.rs:1707`), `FsArtifactStore` (`crates/aragent-android/src/artifacts.rs:56,475`). `AgentRole`/`TaskTool` — NOT FOUND (единственный хит `enum MessageRole`, `domain.rs:123`) |
| 4.1 | Частично: `FileIcons` есть (`android/core/ui/.../FileIcons.kt` + `fileicon_*.xml`, PR-D); thinking-селектора, slash-меню, `@`-автодополнения по grep нет; standalone `WorkspaceFileIndex.kt` в `:agent-app` NOT FOUND (только legacy `android/core/data/...`) |
| 4.2 | В основном есть: тулы `tools/{web_fetch,find,web_search}.rs`, `InternalUrlRouter` (`internal_url.rs:41` зарезервированные схемы). Но `git://`/`http(s)://` — opaque parse без хэндлеров (`internal_url.rs:13` «later»); `read.summarize` поверх pi-ast — NOT FOUND (есть только `Tool::summarize` строковый, `read.rs:639`) |
| 4.3 | Частично: skills-тулинг и `skill://` хэндлер есть (`internal_url.rs:506`), трейта `SkillStore` NOT FOUND; UI-импорта `.mcp.json`/`SKILL.md`/`AGENTS.md`/`hooks.json` в Kotlin NOT FOUND; Rich Display `displays[]` NOT FOUND (CAS в `store/blob.rs` журнальный, не презентационный) |
| 4.4 | Стоп подтверждён: `hooks.json` NOT FOUND в engine/android/android/.github (grep 0; только legacy `crates/aragent/src/config.rs:1671,1676` и донор `crates/pi-agent/src/hooks.rs` не подключён); JS-раннера в android eval-kernel нет (`runners/` = только `runner.py`, `prelude_core.py`, `test_transform_cell.py`; `languages.rs:17-18` только PY_RUNNER/PY_PRELUDE_CORE); `libaragent_qjs.so` — standalone CLI в provisioning (`PythonProvisioning.kt:185`, `AragentJni.kt:185`), к HookPipeline не подключён |
| 4.5 | Частично: MemoryStore (SQLite FTS5) и тулы `retain/recall/reflect/memory_edit` есть; `session_search` NOT FOUND; экспорт в активном стеке NOT FOUND (только legacy `crates/aragent/src/session_export.rs`) |
| 4.6 | Не сделан: `settings.catalog` NOT FOUND в активном стеке (только legacy `crates/aragent-jni/src/bridge.rs:351` поверх `config_cmd` 3905 строк запрещённого в android крейта; engine-seam в `app_host.rs` отсутствует); `IAgentService.aidl` — только init/request/drain/setForeground/shutdown; Sessions/Projects — только frozen `android/feature/*`; WakeLock/RemoteInput/интерактивных нотификаций в agent-app NOT FOUND |

NOT FOUND целиком: (1) settings.catalog/set в активном стеке; (2) загрузчик
hooks.json; (3) runner_qjs.js/JS-ветка eval; (4) AgentRole/TaskTool/SkillStore;
(5) session_search/экспорт; (6) standalone WorkspaceFileIndex; (7) thinking-селектор/
slash/`@`; (8) Rich Display; (9) WakeLock/RemoteInput; (10) форвард RamProfile в Go и
`fastproot` (как и в аудите); (11) UI-импорт скиллов/конфигов.

## Приложение B. Волны 0–1: полная таблица верификации

| # | Пункт | Вердикт | Доказательство |
|---|---|---|---|
| 1 | D83: генерация, доставка, ассерт | CLOSED | job `license-audit` `.github/workflows/android-apk.yml:615`; сборка `:748`, выход `Path("THIRD-PARTY-NOTICES.apk.txt")` `:757`; ассерты `test -s`+grep `:1027-1049`; артефакт `android-apk-notices` upload `:1050-1054`; `agent-apk` needs license-audit `:1246`, download `:1360-1364`, `cp` в `assets/` + `test -s` + `grep CLIProxyAPI` `:1393-1397`; Verify: `unzip -l` `:1411`, обязательный entry `:1422` |
| 2a | eval: кап кадра при чтении | CLOSED | `kernel.rs:40` 8 MiB; `read_frames` `:707` через `BufReader::fill_buf` `:721`; `append_capped` ≤MAX+1 `:699-705,:728,:734`; хвост дренится чанками `:733`; граница `:745`. Побочно `bytes.to_vec()` `:723` копирует fill-чанк ~8 KiB — не OOM |
| 2b | eval: восстановление при oversize | GAP G1 | `:745-747` молчаливый `continue`; `execute` ждёт следующий кадр (`:351,:387,:436`); при `timeout=0` (разрешён, `crates/aragent-engine/src/args.rs:251`) без cancel — зависание; реалистично теряется гигантский display-кадр при живом done; `line.clear()` `:737` держит capacity 8 MiB+1 всю жизнь таска; теста нет. Обратная сторона закрыта: payload>cap → `EvalError::InvalidArguments` `:324-328` |
| 2c | CellCollector displays | GAP G2 | `port.rs:70`; text режется `:87-97`, `push_display` `:99-104` без лимита; `text()` `:125` форматирует все JSON (кап 8000/элемент `output.rs:17`) и декодит каждый image base64 (`output.rs:~147`) |
| 3a | RouterService.onDestroy | CLOSED по порядку, GAP G3 low | `RouterService.kt:66-74`: `RouterJni.stop()` `:71` до `quitSafely()` `:72`; но onDestroy на main, `RouterJni.stop()` (`RouterJni.kt:34-40`) документирует «must not run on main thread» (`:7-8`), ожидание до `stopTimeout=15s` (`router.go:49`, `stopRouterPayload` `:521+`) — риск ANR |
| 3b | Go OAuth forwarders | CLOSED | `router.go:171-188` Close-based (`http.Server`+`net.Listener`); `ctx.Done` только readiness (`:539,:625,:642-644`); serve `:1181-1198` (v4 + best-effort v6); закрытие на всех путях: stop `:508-516` (под локом взял, `fwd=nil`, close вне лока), reapExited `:446`, прерванный старт `:402-408`. Харднинг-замечание: `resetStoppedLocked` (`:482`) сам `r.fwd` не очищает — безопасно только по конвенции вызывающих |
| 3c | routerStartScope cancel | CLOSED | `AndroidAgentRuntime.kt:398-407`: `cleanupLocked()` затем `routerStartScope.cancel()` `:404`; `cleanupLocked` `:544` инкрементит `routerLifecycle` + `routerStartJob?.cancel()` `:546`; scope пересоздаётся `:161-163` при cancelled (объявлен `:106`); старт — suspend Messenger с таймаутом 90_000 (`RouterClient.kt:122-125,:224`), `CancellationException` пробрасывается (`:171`) |
| 4a | Байт-бюджет + reserve | CLOSED | `bridge.rs:34` 1024; `:44` reserve 64; `:47` ordinary 960; `:56` 4 MiB ordinary; `:62` 4 MiB control-reserve (control-лимит 8 MiB, `try_push` `:126`); `pop_front` списывает байты `:186-194` (O(1), один Mutex); `ChannelSink::emit` неблокирующий `:276` |
| 4b | Durable-разметка | CLOSED (bridge), асимметрия документирована | Bridge control `bridge.rs:70-82`: ApprovalRequested, AskRequested, TurnFinished, ToolResult, AssistantMessage, UserMessage, ContextCompacted. Kotlin watermark только 5 видов (`ProtocolEventDecoder.kt:107-114,132-138,26-32`); дропы Approval/Ask считаются в `durable_dropped` (`bridge.rs:305`) — fail-closed лишний resync, гейты сдерживают |
| 4c | durable_dropped head-of-batch + resync | CLOSED | Маркер без seq/session `bridge.rs:341-343`; packed atomic (`SHIFT=32` `:235`, `overflow_take` `:256`, `durable ≤ dropped` saturating); `drain_batch` `:443` head-marker `:456-488`; Kotlin strip `AgentChatViewModel.kt:1906`, гейт `canResyncOverflowNow` `:1787-1797` (имя сессии, !busy, !running, inFlightTurnRpcs==0, нет approval/ask, connected), resync до бэклога `:1941-1951`, fence `:1965-1967`, pending quiet-window проба `:1982-2110` (таймаут 5 s `:3004`), gap-детект `:2208` |
| 4d | Single-event cap 384 KiB | CLOSED | `bridge.rs:360`; отказ до байт-учёта как `Admission::Full` `:150-152`; равен снапшот-бюджету `domain.rs:642`; тесты `bridge.rs:603,869` |
| 4e | parcel_cost единая | CLOSED | Bridge делегирует `bridge.rs:375-379` `json_string_utf16_units*2+4`; engine `domain.rs:849` escape-aware (кавычка/backslash/контролы 2 юнита, прочие контролы 6, иначе UTF-16 len); снапшот-путь без повторного эскейпа `:874,888,896`; инкрементные дельты элизии на сырых строках `:703`; тест `bridge.rs:673-690`; второй копии нет, BS/FF больше не оверчарджатся (`:363-374`) |
| 4f | request() TTL vs drainEvents | CLOSED по связности, остаток G5 | Kotlin `AndroidAgentRuntime.kt:321-346`: TooLarge → errorResponse, соединение живо (`:330,:338`, детект `:76`); `drainEvents` `:347-368` TooLarge/битый конверт → `transportLost=true` → resync; сервисный фейл — конверт `AgentService.kt:101-108`. Rust `bridge.rs:1139-1154` без капа ответа и без TTL в бридже; комментарий про models list `:326` |
| 4g | JNI hot path / double-parse | GAP G4 | Активный `jni.rs`: все 5 точек JString (`string_arg` `:45-49`, `respond` `:51-62`); `JObjectArray/JByteArray/ByteArray` = 0; `nativeDrainEvents` `:165-176` re-escape `:174`; Kotlin parse1 конверт (`AndroidAgentRuntime.kt:58`), parse2 событие (`AgentChatViewModel.kt:1880`), DTO-decode с дерева (`ProtocolEventDecoder.kt:226-227`); «single-parse» закрыл только лишний DTO-decode фенса (`ProtocolEventDecoder.kt:126-129`). Legacy `crates/aragent-jni` вне default-members (`Cargo.toml:22`) |

## Приложение C. Волна 2 полностью (NO_DEVICE)

Устройство: `command -v adb` есть, `adb devices` пуст — замеров PSS нет,
числовых выводов по RAM нет. HEAD `83dc70bce5de63926b0af1fb99c7fd73df798ef3`.

### C.1 TTSR

| Утверждение | Вердикт | Evidence |
|---|---|---|
| `check_buffer` по borrowed `&str`, без клона на токен | ✅ | `hooks.rs:485`; сравнение срезов `:492-496`; аллокации только при fire (клон name/injection в `check_with`) |
| Матчеры — точное равенство, не substring/regex | ✅ exact-only | `StreamRule` `hooks.rs:165-171` (`matcher_digest: Option<String>`, `matcher_entries: Vec<String>`); `stream_rule_matches` `:503-513` только `==`/`contains` равенство; regex/substring отсутствуют |
| Overlap: все совпавшие в порядке регистрации | ✅ | `check_with` собирает все матчи; eligibility per-session `hooks.rs:215`: `None` — раз за сессию, `Some(gap)` — after-gap по `turn_count`; кап сессий `MAX_STREAM_SESSIONS` |
| Вызовы на горячем пути под локом после `push_str`, без клона | ✅ | `crates/aragent-engine/src/turn_loop.rs:272,293,319` |
| Журналирование `ttsr_injection` | ✅ wire | `domain.rs:585,1726` (`#[serde(rename = "ttsr_injection")]`) |
| TTSR в `crates/pi-agent/src/hooks.rs` | ❌ NOT FOUND | grep пусто |

Дизайн-остатки TTSR: (1) дубли имён правил делят `last_fired` по ключу-имени —
инвариант уникальности только в доке (`hooks.rs:154-156`): дедуп/отказ в
`add_stream_rule` + тест «два правила с одним именем не делят eligibility».
(2) Substring/regex нет; если нужны подстроки: `StreamMatcher::Exact(String) |
Contains(String)`, скан только хвоста буфера длины `max_len-1` (memchr), без
regex на горячем пути; тест «частичный фикс `badwo` не срабатывает, `badword`
срабатывает» пинит exact-семантику. (3) Overlap «все сразу» оставить, запинить
тестом порядка.

### C.2 Kotlin UI/Compose

| Утверждение | Вердикт | Evidence |
|---|---|---|
| `capTailAppend` не материализует `current + addition` при переполнении | ✅ | `StreamBufferCaps.kt:37`; `capTailAppend3` `:57-58`; under-cap ограничен cap'ом `:51` |
| Сайты вызова | ✅ | `AgentChatViewModel.kt:2546` partialOutput, `:2615` argsPreview 3-way, `:2637` seeded; капы `:3006` 32768, `:3007` 8192 |
| Full-copy пути остались | ⚠️ ЧАСТИЧНО | Основной: `ChatStateReducer.kt:81` `text + delta`, `:122` `thinking + delta` (смягчено коалесценцией `ProtocolEventDecoder.kt:438,444`; VM применяет один раз `AgentChatViewModel.kt:2236`). Legacy: `android/feature/chat/.../ChatViewModel.kt:2093,2095` без коалесценции; модуль в legacy `:app` (`android/app/build.gradle.kts:69`) |
| detailsJson бюджет 8 Mi chars | ✅ | `DetailsRetention.kt:16`; подсчёт `:19-22`; один проход oldest-first `:30-62` (не эвиктит keepId/running); только через `upsertTool` (`ChatStateReducer.kt:30`; вызовы `AgentChatViewModel.kt:2520,2758`); тест `detailsRetentionBudgetEvictsOldestFinishedFirst` (`ChatStateReducerTest.kt:91-116`) |
| Markdown off-Main | ✅ | `RichContent.kt:85`; sync-порог `:87`; `:98` `withContext(Dispatchers.Default)`; plain-fallback `:115`; порог `MarkdownCache.kt:22` 8192; кэш под `synchronized` (`MarkdownCache.kt:170,173`) |
| Async крупных tool cards | ✅ | `ChatToolCards.kt:173` порог 64 Ki chars; сумма `:175-177`; `:1691`; `produceState` → Default; цепочка `readyPresentation ?: lastPresentation ?: fallback` `:1740-1755` |

Существующие Kotlin-тесты: `capTailAppendMatchesCapTailConcatenation`
(`ChatStateReducerTest.kt:66-74`), `detailsRetentionBudgetEvictsOldestFinishedFirst`,
`appendedReasoningCreatesThenAppends` (`:20`), `appendedDeltaUpdatesOnlyTheExistingStreamingRow`
(`:40`), `appendedReasoningWithMissingRowKeepsTimelineAndId` (`:56`),
`upsertToolAppendsThenReplacesById` (`:79`),
`finishStreamingClearsFlagAndDropRemovesUnfinalized` (`:118`),
`totalMemMbConversionTreatsUnknownAsZero` (`RamProfileTest.kt:9`).

Остатки и дизайны: (1) Kotlin streaming: `text+delta`/`thinking+delta` per-batch
full copy, суммарно O(n²) на длинном сообщении. Дизайн без ломки Compose-
иммутабельности: VM-аккумулятор `StringBuilder` с троттлингом flush (100 мс /
turn-boundary) и cap-хелпером по образцу `capTailAppend` (без материализации
over-cap конкатенации, с отрезанием lone surrogate); legacy `feature/chat` —
тот же хелпер либо миграция на reducer agent-app. Тесты: content/cap-границы
на 256 Ki chars сообщении. (2) DetailsRetention: бюджет в chars (UTF-16 units),
не bytes — 8 Mi chars может быть 16 MiB байт; зафиксировать в доке константы.
Эвикция только при `upsertTool`: snapshot-timeline с огромными details платит
парсинг до первого апсёрта — дизайн: прогнать бюджет на пути применения
snapshot + тест овербюджетной загрузки. (3) Markdown: парсинг внутри
`synchronized(markdownCacheLock)` (`MarkdownCache.kt:173`) — долгий background-
parse блокирует sync-parse на Main. Дизайн: double-checked кэш (lookup без лока,
compute вне, insert под локом) + конкурентный тест. `lastBlocks` показывает
блоки *старого* текста при смене длинного→длинного до завершения парсинга
(`RichContent.kt:96-105`): ключ по идентичному входу (хеш+длина), при смене —
plain fallback. (4) ToolPresentation: порог считает `output + partialOutput` с
двойным учётом (`ChatToolCards.kt:175-177`) — заменить на
`max(output.length, partialOutput.length)`; юнит-теста порога нет — вынести в
чистую функцию (boundary 64 Ki, provided bypass).

### C.3 Walker / file_search / Tokio

| Утверждение | Вердикт | Evidence |
|---|---|---|
| Bounded ranked `select_nth_unstable_by` | ✅ | `crates/pi-walker/src/lib.rs:1137`; компаратор `:1133-1136`; окно сортируется только удержанное `:1163-1168`; тотальный порядок `compare_mtime_desc_path_asc` `:1170-1178` |
| `limit=0` → пусто | ✅ в walker | `:1128-1131` clear; `limited_entries = len - 0` `:1127` |
| Ranked API | ✅ | `collect_ranked` `:798-803`, `collect_ranked_with_heartbeat` `:812-822`, ядро `collect_with_rank_and_limit` `:1088` |
| file_search на ranked-пути | ✅ | `file_search.rs:278`; инвариант-комментарий `:260-264`; вход `list_files_sync` `:334` |
| Tool-слой клэмпит limit ≥1 | ✅ | `tools/glob.rs:79` clamp, `find.rs:172-175` clamp — `limit=0` из tools недостижим |
| Тесты ranked/`limit=0` | ❌ NOT FOUND | только док-ссылки (`lib.rs:515,803`) |
| Tokio LOW 2/16 HIGH 4/32 | ✅ | `bridge.rs:967` порог 8 GiB; константы `:977-980`; `HostRamProfile` `:987`; builder `:1116-1121`; ассерты `:522-525` |

Остатки: тесты в `pi-walker` mod tests (limit=0 → пусто и `limited_entries == n`;
limit=2 при равных mtime → path asc; limit > len → все). Edge в file_search:
`list_files_sync` при `base.is_file()` (`file_search.rs:344-359`) возвращает путь
независимо от limit — при `limit=0` прямой вызов даст 1 элемент вопреки walker-
семантике; дизайн: ранний `if limit == 0` return до is_file fast-path + тест.
Сбор по-прежнему whole-tree O(n) памяти (select_nth экономит сортировку) —
bounded heap при обходе даёт O(K) памяти при том же O(N) времени скана:
сверка скаутов — см. примечание в §2 Волна 2 (дизайн A9 в Blueprint =
heap-вариант; «отклонён» в C.5 относится к экономии времени, не памяти).
Tokio env-override для тюнинга нет; опционально `ARAGENT_WORKER_THREADS`/
`ARAGENT_MAX_BLOCKING_THREADS` с клампом (worker 1..=8, blocking 1..=128) + тест.

### C.4 VCS / disk

| Утверждение | Вердикт | Evidence |
|---|---|---|
| per-repo `op_lock` | ✅ | `git.rs:58`; `with_op_lock` `:84-90`; все 9 операций через `run_blocking` (`:338-388`) |
| Release gix внутри лока | ✅ | `git.rs:123-129` |
| pi-vcs кэш `Mutex<Option<>>` | ✅ | `crates/pi-vcs/src/git/mod.rs:54`; `release_gix` `open.rs:55-60`; ленивое переоткрытие `gix()` `open.rs:21-47`; `Repo::release_gix_handle` `lib.rs:152-154` |
| `--no-optional-locks` | ✅ условно | `crates/pi-vcs/src/git/cli.rs:106-107` только при `read_only`; литералов `read_only: true` в `crates/pi-vcs/src` NOT FOUND — покрытие не подтверждено |
| BlobStore 256 MiB + evict | ✅ | `blob.rs:32`; `evict_to_budget` `:224`; вызов при put только на store-пути `:101`; GC `store.rs:274-276`; CAS-порог `blob.rs:19`; grace 60 c |

Остатки: (1) подтвердить, какие CLI-операции ставят `read_only=true` (аудит
коллеров `RunOptions` в `crates/pi-vcs/src/git/{read,mutate,patch}.rs`); тест на
`hardened_args` (read содержит флаг, write — нет). (2) `op_lock` сериализует и
чтения: RwLock-дизайн (shared status/log/diff, exclusive checkpoint/restore)
упирается в `release_gix` после каждой операции; выигрыш только при конкурентных
чтениях без профиля — оставить текущий вариант (см. C.6). (3) Release после
*каждой* операции форсит переоткрытие pack-индексов — осознанный трейдофф A17.
(4) BlobStore: теста `evict_to_budget` нет — добавить (aged unreferenced эвиктятся
oldest-first; referenced и младше grace сохраняются). Эвикция только при put
нового блоба и успешном скане журналов (`blob.rs:99-103`, `store.rs:386`) —
dedupe-хиты скипают; дизайн: дешёвая проверка суммарного размера каталога,
скан журналов только если total > budget. Per-blob санити у `put` нет: одиночный
блоб > 256 MiB пройдёт целиком, если апстрим-кап отсутствует (апстрим не верифицирован).

### C.5 Go router RAM (A3)

| Утверждение | Вердикт | Evidence |
|---|---|---|
| Прямой путь 192 MiB | ✅ | `router-android/patches/cpa/0002-android-runtime.patch:27` `192 << 20`; env-override `:100-105` |
| Shim-путь 64 MiB | ✅ | `0001-android-pluginhost.patch:616` `"64MiB"`, override `:617`, env в ребёнка `:636`, `cmd.Env = androidShimEnv(...)` `:367`, существующий `GOMEMLIMIT` вырезается `:627-629` |
| Tuning применяется | ✅ | `router-android/router.go:819` `ApplyAndroidRuntimeTuning()` в `enforceConfig` до старта |
| Патчи при сборке | ✅ | `router-android/scripts/prepare-cpa.sh` применяет `patches/cpa/*.patch` |
| RamProfile в `:router` | ❌ НЕТ | `deviceTotalMemMb` (`RamProfile.kt:14-19`) только в Rust-bridge (`AgentService.kt:66-77`); `RouterConfigs.build` (`RouterConfigs.kt:34`, поля `:61-68`) эмитит лишь stateDir/port/fallbackDNS/config/openCodeKey; `startEnvelope` (`router.go:76-82`) env-поля не имеет; `RouterService.kt` проксирует только configJson |
| Процесс `:router` выделен | ✅ | `router-bridge/AndroidManifest.xml:9`; `:server` `agent-app/AndroidManifest.xml:32` |

Дизайн проброса (без правки патчей, значения — только после замеров):
`RouterConfigs.build(..., totalMemMb: Long = 0)` в обоих колсайтах
(`AndroidAgentRuntime.kt:437`, `AgentConnection.kt:320`): чистая
`goMemLimitFor(totalMemMb): String` (тир по `deviceTotalMemMb`, порог ≥ 8 GiB
как у Rust-профиля) эмитит поле конверта. В `router.go`: в `startEnvelope`
добавить `GoMemLimitBytes *int64`; в `parseStartInput` после валидации —
`os.Setenv("GOMEMLIMIT", ...)` и `os.Setenv("CLIPROXY_PLUGIN_GOMEMLIMIT", ...)`
**до** `enforceConfig`→`ApplyAndroidRuntimeTuning` (`router.go:819`): прямой
путь возьмёт env (patch 0002:100), shim-ребёнок унаследует свой override
(patch 0001:617) — один источник на оба пути. Тесты: Kotlin unit tier→env;
Go `router_test.go` конверт ставит оба env. Методика (NO_DEVICE сейчас):
`dumpsys meminfo` PSS `:router` в простое и каждые ~30 c под нагрузкой 5–10 мин;
`GODEBUG=gctrace=1` требует env до старта Go (временная debug-сборка, не шипить);
пороги решения: peak < 50% лимита → снижать до `peak×1.5` шагом 16 MiB, но не
ниже live-heap×1.5; > 80% → не лимит, а утечка (см. runbook A3).

### C.6 Отклонённые альтернативы (Волна 2)

- Substring/regex TTSR: exact-digest — унаследованная семантика; regex на каждый
  токен = CPU/ReDoS на горячем пути. Только `Contains` по хвосту, если понадобится.
- StringBuilder в `ChatMessage.text`: ломает иммутабельность/равенство Compose-
  состояния; вместо — батчинг+cap на уровне VM.
- RwLock для git-чтений: гонка с `release_gix` + усложнение без профиля; текущий
  per-repo мьютекс достаточен до профилирования.
- Top-K heap «экономящий скан»: mtime-ранг требует полного скана в любом случае
  (`select_nth_unstable_by` дешевле по времени); heap-вариант экономит память
  O(K) вместо O(N) — см. примечание C.3.
- Слепой срез GOMEMLIMIT до 128/48 MiB: нарушает measurement-first; сводить
  192/64 только по PSS/gctrace данным.

## Приложение D. Волна 3 полностью

### D.1 Размеры (verbatim `wc -l`, HEAD `83dc70bc`)

| Файл | Строк |
|---|---|
| `crates/aragent-engine/src/engine.rs` | 423 |
| `crates/aragent-engine/src/engine/tests.rs` | 7826 |
| `crates/aragent-engine/src/session_actor.rs` | 1552 |
| `crates/aragent-engine/src/app_host.rs` | 952 |
| `android/core/chat-ui/.../ToolPresentation.kt` (hub) | 1813 |
| `android/core/chat-ui/.../ChatToolCards.kt` | 3828 |
| `android/feature/chat/.../ChatToolCards.kt` (legacy, вне сборки) | 383 |
| `android/agent-app/.../AgentChatViewModel.kt` | 3055 |

Срезы hub'а: `ToolTruncation.kt` 162 (`middleTruncate:47`, `endTruncate:69`,
`segmentStartTruncate:84`, `segmentStartTruncateKeepingExtension:106`),
`TodoPresentation.kt` 640, `JsonAccess.kt` 267, `GrepWebPresentation.kt` 241,
`DetailsFacts.kt` 327, `ReadWritePresentation.kt` 626, `AskPresentation.kt` 311,
`ToolRendererRegistry.kt` 263, `ToolSyntax.kt` 10. Соседние срезы VM:
`RouterSessionController.kt` 511, `TimelineProjector.kt` 1004, `AskCoordinator.kt` 367,
`ChatScrollPolicy.kt` 220, `ChatStateReducer.kt` 197, `DetailsRetention.kt` 64,
`RewindController.kt` 62, `StreamBufferCaps.kt` 58 — сам VM остался 3055.
Инкапсуляция SessionActor: из 42 полей (`session_actor.rs:45-160`) — 37 `pub(crate)`,
приватных только 5 (`pending_tool_calls`, `pending_batch_clean`, `seen_call_ids`,
`pending_followups`, `pending_rename`); `pub`-полей нет.

### D.2 Дубли

| Утверждение | Вердикт | Доказательство |
|---|---|---|
| `MAX_ATTACHMENT_BYTES` зеркален | GAP | Rust `domain.rs:153` = 2 MiB (использования `:221,224,228,230`, тест `:2170`); Kotlin `AgentChatViewModel.kt:332` тот же литерал (использования `:587-588`, `AgentChatScreen.kt:1557`); пара `MAX_ATTACHMENTS=4` (`domain.rs:151`) ↔ `MAX_PENDING_ATTACHMENTS=4` (`AgentChatViewModel.kt:331`); parity-теста нет |
| Транкаторы Rust | GAP мелкий | ~20 хелперов: `args.rs:270 truncate_text`, `args.rs:288 truncate_head`, `compaction.rs:90 truncate_from_head`, `context_build.rs:49 truncate_context_bytes`, `skills.rs:167 truncate_bytes`, `domain.rs:920/935/952/982/1019/1090` (6 payload-вариантов), `router.rs:798 truncate_error_message`, `web_search.rs:637 truncate_chars`, `store/journal.rs:544 truncate_value_to_fit`, `:795 truncate_string`, инлайн `memory_store.rs:505-513`. Общего char-boundary примитива нет |
| Транкаторы Kotlin | CLOSED осознанно | `ToolTruncation.kt` + `ToolPresentation.kt:17 startTruncatePath` (char-based, тест `ChatUiMachinesTest.kt:415`); у каждого свои вызовы/тесты (`ToolPresentationTest.kt:16-42`). Два start-truncate (char vs segment) — не баг, осознанная пара |
| `diff.rs` 200 vs 500 | CLOSED легитимно | `diff_lines_from_ops` (`diff.rs:131-134`, 120 changed/200 симв для ast_edit) и `numbered_diff_from_ops` (`:251-252`, 400 строк/500 симв) — разные wire-форматы, оба запинены тестами (`:537,541,565,579-580`) |
| Path-нормализаторы | GAP legacy | `normalize_path` дословно дублируется: `edit_core/hashline/parser.rs:653` ≡ `pi-agent/tools/hashline/parser.rs:632` (файлы целиком различаются: 1791 vs 1535 строк, engine-порт новее). Прочие нормализаторы — разные семантики, не копии. `pi-agent` не входит в Android-замыкание (`cargo tree -p aragent-android`) |
| `[grep output truncated]` | GAP мелкий | Эмиттер `file_search.rs:619`, парсер `GrepWebPresentation.kt:199` (`text == "[grep output truncated]"` в `isGrepTechnicalNotice`), фикстура `ToolPresentationTest.kt:1210`; именованной константы нет. Родственные маркеры `[Search limit reached: ...]` (`file_search.rs:608`), `Search limit reached (...)` (`tools/grep.rs:35,80`) парсятся там же (`:194-195`, тесты `:1208,1229`) |

### D.3 Тестовое покрытие по модулям

Всего: `aragent-engine` — 486 `#\[test\]`, `aragent-android` — 370;
Kotlin chat-ui 15 файлов/257 `@Test`, agent-app 29 файлов/247 `@Test`.

| Модуль | Вердикт | Доказательство |
|---|---|---|
| `details.rs` | CLOSED | `#[cfg(test)]` `:415`, 4 теста (`default_details_serialize_to_empty_object`, `renames_match_wire_camel_case`, `some_none_serializes_present_null`, …) |
| `context_build.rs` | CLOSED | `:281`, 4 теста (`prepended_first_user_skips_compaction_summary`, `…_handles_unavailable_marker_and_absence`, `truncate_context_bytes_respects_char_boundary`, `context_paragraphs_respect_fences`) |
| JNI pure helpers | CLOSED | `bridge.rs:506+` (`ok_json_shape:540`, `error_json_shape_and_escaping:545`, `protocol_error_json_shape:551`, `empty_batch_fallback_matches_drain_wire_format:559`, drain/overflow `:603+`); сам `jni.rs` (216 строк) — glue без локальных тестов (`string_arg:45`, `respond:51` с catch_unwind, `bridge():86`), чистые хелперы вынесены в bridge.rs именно ради host-тестов (комментарий `bridge.rs:313-315`) |
| `:core:router-bridge` тесты | GAP | каталога `src/test` нет (0 файлов) при объявленном `testImplementation(libs.junit)` в `build.gradle.kts`. Источники: `RouterClient.kt` 229, `RouterService.kt` 140, `NativeLog.kt` 55, `RouterJni.kt` 53, `RouterIpc.kt` 16. Контракт косвенно покрыт `RouterSessionControllerTest`/`RouterCredentialsTest` (agent-app) и `RouterStatusParserTest` (router-ui) |
| `app_host.rs` (952) | GAP покрытия | локальных тестов нет; косвенно 28 ссылок на AppHost в `engine/tests.rs`, именной тест `app_host_fallback_git_port_checkpoints_turn_with_user_seq:1797`, фикстуры `AppHost::new` с `:2274,:2384,:2456` |
| `session_actor.rs` (1552) | GAP покрытия | локальных тестов нет; покрыт только через ~100 тестов engine/tests.rs (инварианты history_clean/pending/compaction-cooldown напрямую не зафиксированы) |
| `queue.rs` (215) | Частично | `try_enqueue_followup` покрыт (`engine/tests.rs:9,86`), `drop_queued:54`/`snapshot_queue:36` прямых тестов нет |
| `tool_scheduler.rs` (620) | Частично | косвенно через engine-тесты (steer `:2559`, prompt-during-turn `:2875`); `make_tool_context:335`, `execute_todo:453`, `execute_read_only_run_concurrent:252` прямых unit-тестов нет |
| `edit_core/hashline/{apply,block,recovery,syntax}` | CLOSED косвенно | 59 тестов в `hashline/mod.rs` (`:921,:1038,:1342,:1437,:1608,:1984`) |
| `hashline/budget.rs` (46), `mismatch.rs` (89) | GAP | чистые функции без тестов: `Budget::charge_edits/charge_bytes`; `format_anchored_context` (`mismatch.rs:15`, `MISMATCH_CONTEXT=2:9`) |
| `ports/history.rs` (301), `ports/sanitize.rs` (134) | Частично | `sanitize_history` покрыт (`ports.rs:2727,2742,2780,2827`); у history.rs локальных тестов нет, `ports/folds.rs` имеет 8 |
| `tools/{think,todo,memory_*}` | CLOSED косвенно | todo (`engine/tests.rs:1909,1973,5683`), think (`:5472`), memory roundtrip (`memory_store.rs:1682`) |
| Остальные engine | CLOSED | args 8, compaction 4, diff 15, domain 24, hashline 59, patch 19, replace 18, text 10, virtual 10, hooks 14, internal_url 5, policy 4, ports 23, protocol 10, skills 3, todo 3, turn_loop 2, read 22, edit 15, apply_patch 14, ask 11, eval 11… (`engine.rs:422 #[cfg(test)] mod tests`) |

План characterization (точные имена + фикстуры; фикстуры — существующий harness
`engine/tests.rs`: `AppHost::new :2274`, фейковый ModelGateway, RecordingSink):
`app_host_unknown_method_is_invalid_method`,
`app_host_unset_ports_fall_back_to_unavailable` (без сеттеров — Unavailable-поведение,
не паника), `app_host_setters_do_not_retroactively_swap_opened_session` (снапшот при
open, `app_host.rs:761`), `app_host_queue_drop_unknown_prompt_returns_false`,
`app_host_close_active_without_session_is_noop`;
`session_actor_clean_batch_restores_history_clean`,
`session_actor_duplicate_call_id_keeps_history_dirty`,
`session_actor_pending_tool_calls_counts_until_results_journaled`,
`session_actor_compaction_cooldown_suppresses_retrigger_until_deadline`
(поле `:103`, сброс на rewind);
`queue_drop_queued_removes_match_only_and_preserves_fifo`,
`queue_snapshot_queue_does_not_drain`,
`queue_try_enqueue_at_cap_keeps_rejected_prompt_retryable`;
`tool_scheduler_execute_todo_is_port_free`,
`tool_scheduler_make_context_carries_limits_cancel_and_depth`,
`tool_scheduler_shared_batch_never_exceeds_four_concurrent`;
`budget_charge_edits_rejects_over_max_batch`, `budget_charge_bytes_rejects_over_max_batch`
(константы 200_000/24 MiB, `budget.rs:14,16`);
`mismatch_context_marks_anchors_and_bridges_gaps`,
`mismatch_context_clips_out_of_range_anchors`;
Rust `jni.rs`: выделить `fn respond_text(run, panic_response)` из `respond:51-58` без
`Env`, тест `respond_text_returns_panic_response_on_panic`;
Kotlin `:core:router-bridge`: новый `RouterIpcTest.kt` —
`errorPayloadsMatchWireContract` (строки `RouterIpc.kt:4-15`, Android API не требуется).

### D.4 MemoryStore (донор `crates/aragent/src/memory_store.rs` 126 КБ — документированный порт, `:3-15`)

| Прагма/механизм | Состояние | Доказательство |
|---|---|---|
| `journal_mode=WAL` | CLOSED | `:338-344` выставлен и проверен (`eq_ignore_ascii_case("wal")`, иначе Schema-error) |
| `synchronous` | FULL (не NORMAL) | `:345`; FULL строже по durability; NORMAL не зафиксирован требованием |
| `busy_timeout` | CLOSED | `:337,:355` (5 секунд) |
| `foreign_keys=ON` | CLOSED | `:346,:356` |
| `cache_size`, `mmap_size`, `temp_store`, `wal_autocheckpoint` | NOT FOUND | SQLite-дефолты (mmap_size=0, cache −2000 KiB); `open_in_memory:353-356` ставит только busy_timeout+foreign_keys |
| `facts_au` триггер | CLOSED | Фактическое имя `memories_fts_au` (`:125`, AFTER UPDATE OF body, context); пара с ai `:117`/ad `:121` в DDL `:109+`; тесты `:1575,:1610` |
| Recall-bump транзакция | GAP | `recall()` `:440-490`: SELECT под Mutex, цикл UPDATE в autocommit по одной строке (`:478-487`); гонок нет (один Mutex), но при ошибке на k-й строке bump частичен. Прочее транзакционно: Immediate `:393,:553,:593,:651`, инициализация/миграция `:710,:758` |

### D.5 Хаускипинг

| Пункт | Вердикт | Доказательство |
|---|---|---|
| Tokio сужен (A14) | CLOSED с оговоркой | Workspace `Cargo.toml:318`: default-features=false, features=[rt-multi-thread, macros, time, sync, fs, io-util, net, process]. Оговорка: `Cargo.toml:319 tokio-util full` тянет `signal/socket2/mio/bytes/default` в Android-замыкание (`cargo tree -e features -i tokio`). `pi-agent/full` в Android-замыкание не входит; `crates/aragent/Cargo.toml:54` дублирует подмножество, `:80` full только dev |
| Дубли после A15 | CLOSED по прямым рёбрам | 85 групп (без новых). Остаточные пары транзитивные: base64 0.22.1 ← jaq-std (`pi-builtins→pi-shell→aragent-android`); sha2 0.10.9 ← pi-builtins 0.10+asm (`:163`) и uucore 0.8; parking_lot 0.12.5 ← cached 0.59/prodash 31 (через gix). Прочие группы: hashbrown ×5, phf_shared ×4, nom/foldhash ×3, winnow/unicode-width/syn/spin/similar/serde_core/rand*/phf*/peg-runtime/digest/nix/lock_api/libc/jiff*/gix-error/getrandom/fastrand/digest/data-encoding/darling*/crypto-common/cpufeatures/cached*/brush-parser/block-buffer/bitflags ×2 |
| `:app` дубль-модуль | CLOSED by design | `settings.gradle.kts:24-36`: legacy только с `-PincludeLegacy=true`; `:agent-app`+`:core:*` всегда. `android/app`: 10 main kt + 3 теста, namespace `dev.aragent.app` |
| Release signing (A20) | GAP внешний | `agent-app/build.gradle.kts:49`, `android/app/build.gradle.kts:52-54` debug в release |
| Профиль APK | CLOSED | minSdk 26, targetSdk 28, arm64-v8a, useLegacyPackaging |

### D.6 Отклонённые альтернативы (Волна 3)

- Свести 200/500 в `diff.rs` к одному капу — два разных wire-формата, сломает журнал/UI; допустим только косметический ренейм констант.
- Глухой `synchronous=NORMAL` — до замеров с устройства; FULL строже, выигрыш не измерен.
- Удалить копию hashline-парсера в `pi-agent` сейчас — desktop завязан на `pi-agent/tools/hashline/`; отдельная миграция desktop на engine edit_core.
- Robolectric ради router-bridge сейчас — `RouterClient` Android-bound; константный тест дешевле и достаточен.
- Сузить `tokio-util` без `full` вслепую — `signal` нужна транзитивно (rmcp, brush-core); сначала feature-аудит по потребителям.
