---
title: "Архитектурный аудит rust-agent (часть 1: снимок, карта модулей, послойные факты)"
kind: archive
status: superseded
date: 2026-12-29
updated: 2026-12-29
superseded_by: "docs/status/unified-continuation-plan.md"
archived_reason: "audit snapshot at 67bd6665; findings carried into the RFC record and unified plan"
domain: runtime
---

# Архитектурный аудит rust-agent @ 67bd6665 (2026-12-29) — часть 1

Семь параллельных read-only скаутов (Блоки 1–7) + координаторная сверка
якорей на HEAD. Правок кода по итогам аудита не вносилось. Часть 2
(`architecture-audit-2026-12-29-part2.md`): перекрёстные конфликты,
реестр P0–P2, карта тестов и порядок рефакторинга.

## 1. Снимок репозитория и Executive Summary

- Ветка `main`, HEAD `67bd6665`, дерево чистое (`git status -sb`).
- LOC (без target/build/.gradle): **rs 966 файлов / 776673**, **kt 205 /
  70794**, **go 13 / 3800**, **aidl 1 / 9**, **sh 5 / 1298**. Rust на ~90% —
  legacy-стек (`aragent`, `pi-*`, `vendor/rmcp`), исключённый из
  default-members (`Cargo.toml:19-21`).
- Изоляция `aragent-engine`: **PASS** — прямые зависимости только
  async-trait/base64/pi-ast(core-grammars)/serde(_json)/similar/tokio/
  tracing/uuid/xxhash-rust (`crates/aragent-engine/Cargo.toml:11-20`);
  поиск `(jni|android|reqwest|hyper|rusqlite|sqlite|fastproot|proot)`
  даёт 5 попаданий — все комментарии (`context_build.rs:120`,
  `domain.rs:178`, `engine.rs:4227,4430`, `hooks.rs:25`).

**Топ-5 критических проблем:**

1. **P0 IPC-RAM:** очередь событий `:server` капится только по числу
   (960/1024, `bridge.rs:30-43`), байтового капа нет: при паузе дренажа
   до ~960×256KiB ≈ 240MiB закодированных `String` в RAM процесса.
2. **P0 TTL-loss:** событие >512KiB возвращается одним куском без
   сплита (`bridge.rs:305-310`, риск признан `bridge.rs:862-873`);
   `max_text_bytes=1MiB` (`engine.rs:105`) такие события допускает;
   не-снапшотные `request()`-ответы (models ≤4MiB `router.rs:627`)
   без капа, TTL там = потеря соединения (`AndroidAgentRuntime.kt:327`)
   vs drain сохраняет соединение (`:341`).
3. **P0 RAM-профиль не доходит до Go:** Kotlin знает totalMem
   (`RamProfile.kt:15-18` → `AgentService.kt:66-77`), но `GOMEMLIMIT`
   роутера всегда 192MiB (`patches/cpa/0002-android-runtime.patch:27`),
   shim 64MiB (`0001:616`); на 4ГБ Go живёт по 8ГБ-лимиту.
4. **P1 горячий путь стрима — 18 стадий** на одно `assistant.delta`:
   2 Rust-сериализации, 3 Kotlin-десериализации, ≥5 полных копий
   (§3.1).
5. **P1 D83 notices не в APK:** `license-audit` собирает/гейтит
   `THIRD-PARTY-NOTICES.apk.txt` (`android-apk.yml:748,1027-1054`),
   но job `agent-apk` (`:1244-1420`) его не скачивает и в `assets/`
   не кладёт (только `python314.zip`/`cacert.pem`).

## 2. Карта модулей, зависимости и God-files

Манифесты: `Cargo.toml` (14 workspace-членов, default —
`aragent-engine`+`aragent-android`), `android/settings.gradle.kts`
(7 активных модулей; legacy `:app/:core:native/:core:data/:feature:*`
только с `-PincludeLegacy=true`), `router-android/go.mod`
(CPA v8.1.38 + replace `./.cpa-src`).

Топ репозитория: `aragent/session_store.rs` 15090, `runtime.rs` 13874,
`vendor/rmcp/transport/auth.rs` 10742, `pi-builtins/sed.rs` 9635 —
legacy/vendor. Дефолтный путь:

| Файл | LOC | Слой | Перегруженность |
|---|---|---|---|
| `aragent-engine/src/engine.rs` | 11408 | ядро | SessionActor (16 `pub(crate)` полей `:404-508`) + AppHost + RPC |
| `android/.../ToolPresentation.kt` | 4301 | chat-ui | вся проекция тулов |
| `android/.../ChatToolCards.kt` | 3763 | chat-ui | все карточки |
| `android/.../AgentChatViewModel.kt` | 2994 | agent-app | poll/projector/applyEvent |

Дубли (`cargo tree --duplicates -e no-dev`): **base64** 0.22.1 (engine)
vs 0.23.1 (hyper-util→reqwest); **bitflags** 1.3.2 (faccess→pi-builtins)
vs 2.13.1 (gix); **nix** 0.24.3 (argmax) vs 0.31.3 (brush-core);
**notify-types** 2.1.0 via notify 8.2.0. Тяжёлые фичи (workspace deps):
`tokio features=["full"]` (`Cargo.toml:318`) — включает `signal`/`net`/
`process`, не все нужны engine; `tokio-util ["full"]` (`:319`);
`reqwest` корректно `rustls-no-provider` (`:302`, ring);
`serde_json preserve_order` включён в графе aragent-android;
`gix 0.91 default-features=false` (`:270`) — корректно. Engine тянет
`tokio/full` транзитивно через workspace — кандидат на сужение фич
workspace-записи (P2).

## 3. Послойные факты

### 3.1 IPC / JNI / 3 процесса (Блок 2)

Процессы: UI ↔ `:server` (`AgentService`, AIDL `IAgentService.aidl:3-9`,
`String` in/out, без `oneway`); UI ↔ `:router` (Messenger/Bundle,
`RouterIpc.kt:4-13`), напрямую никогда. `:server` Rust-ЛLM-клиент ходит
в `http://127.0.0.1:8299` (`AndroidAgentRuntime.kt:44`).

Горячий путь одного `assistant.delta` — **18 стадий**: HTTP chunk →
framing buf copy (`framing.rs:904`) → `push_event_data` copy (`:663-667`)
→ `from_str::<Value>` deser#1 (`:443`) → `extract_content` clone
(`:54,91`) → accumulator (`accumulator.rs:483`) → **whole-buffer clone
для TTSR** (`turn_loop.rs:268-285`) → `encode_event` ser#1
(`protocol.rs:82-94`) → очередь move (`bridge.rs:107-115`) → drain +
`parcel_cost` rescan (`:244-248`) → **JNI re-serialize конверта
(double-escape)** (`jni.rs:183-192`) → `NewStringUTF`
 UTF-8→UTF-16 (`jni.rs:69-81`) → Binder parcel копия №2
(`AgentService.kt:101-106`) → Kotlin parse envelope deser#2
(`AndroidAgentRuntime.kt:59-70`) → **re-parse каждого события**
deser#3 (`AgentChatViewModel.kt:1853-1875`) → strip markers
(`ProtocolEventDecoder.kt:118-125`) → DTO decode deser#4 (`:196-210`)
→ projector concat copy (`ChatStateReducer`).

Binder: batch-cap 512KiB enforced в `drain_batch`
(`bridge.rs:229,302-330`), oversized-одиночка без сплита (`:305-310`);
снапшот-cap 384KiB `elide_to_parcel_budget` (`domain.rs:642,703+`,
вызов один `engine.rs:3299`); формулы учёта **разные** (escaped-raw
`bridge.rs:244` vs serialized `domain.rs:872`). TTL в Kotlin ловится
только в `drainEvents` (`AndroidAgentRuntime.kt:76-89,341-349`),
в `request()` нет (`:321-330`). Backpressure: producer не блокируется,
drop+`bridge.overflow` маркер (`bridge.rs:183-220`), VM resync только
в idle (`AgentChatViewModel.kt:1950-2055`); poll 120/400/1000ms.
Отказоустойчивость: UI-смерть не вешает `:server` (FGS `NOT_STICKY`,
очередь живёт, reconnect через snapshot, auto-reconnect **NOT FOUND**);
`:router`-смерть: pending фейлятся `ERROR_DISCONNECTED`
(`RouterClient.kt:78-97`), но `RouterService.onDestroy:66-70` постит
stop и сразу `quitSafely()` — stop может не выполниться (утечка Go).
Cancel теряется при разорванной связи (очередного cancel нет).
JNI leak-поверхностей нет (GlobalRef NOT FOUND, `jni.rs:18` static
Bridge, shutdown упорядочен `:221-232`).

### 3.2 Rust-ядро / Tokio / FFI (Блок 3)

State machine здорова: `Shared`-прогоны до 4 (`engine.rs:161`,
JoinSet-окно `:2091-2114`), результаты в исходном порядке; `Ask`
откладывается между Allow-сегментами (`turn_loop.rs:926-951`). Хуки
L0–L3 подключены (якоря в Блоке 3 скаута); TTSR per-session once/
after-gap, cap 64 сессии (`hooks.rs:163-230`); D7 stop-on-stale на
входе resolve до первой записи (`ast_edit.rs:472-530`); StagingStore
cap 4 (`ast_edit.rs:19,130-132`); compaction 85%/20k/cooldown 60s,
single-flight RAII (`compaction.rs:15-51,179-185`). История **не**
клонируется целиком (`Arc`-зеркало `engine.rs:420-428`).

Tokio: прод-рантайм `worker_threads(2)` без `blocking_threads`
(`bridge.rs:815-820`) ⇒ blocking-пул по умолчанию 512; 2 воркера vs
JoinSet-окно 4 — контеншн инструментов. `unbounded_channel` **NOT
FOUND** (0); `std::fs` на async-воркерах engine — 0 (всё через
`spawn_blocking` в android-адаптерах); удержаний локов через `.await`
**NOT FOUND**. Горячие клоны: per-delta whole-buffer clone для TTSR
(`turn_loop.rs:275,295,320`) — главный кандидат, не история.
`unwrap/expect/panic!` в проде engine/turn_loop/compaction — **0**;
ports.rs: 1 (`:386`, защищён); anyhow в engine/android — **0**.
FFI: 6/6 JNI-точек (`jni.rs:112,165,183,197,210,224`) обёрнуты в
`catch_unwind` (`:76,85`), panic-hook первым (`:34-40,123`);
`panic="unwind"` в release и android-apk профилях (`Cargo.toml:38-70`).

### 3.3 Подпроцессы / VCS / ФС-инструменты (Блок 4)

| Инструмент | Спавн/kill | Лимит памяти | Риск |
|---|---|---|---|
| `bash` | pi-shell `NewProcessGroup` (`shell.rs:1489`), TERM→KILL×3 (`shell.rs:1814`) | tail `BoundedText`, cap 256KiB (`shell.rs:292`) | minimizer capture 4MiB (`pi-shell/minimizer`) |
| `eval` kernel | `setsid` + kill_on_drop (`kernel.rs:191`), group-KILL эскалация 5s (`:490,694`) | frame-gate 8MiB (`:40`), очередь 256 фреймов ~16MiB (`:48`) | `read_frames:698-712` проверяет размер **после** полной буферизации строки |
| `git` CLI (pi-vcs) | process_group(0) (`cli.rs:174`), TERM 5s→KILL→wait (`:394-406`) | 8MiB/поток, `read_capped` drain-and-discard (`:365ff`) | 2× transient retention (Vec→String) |
| `glob/grep/ast_*` | без подпроцессов, blocking-пул (`file_search.rs:999`) | glob ≤200, grep ≤100/2000 файлов/4MiB (`tools/glob.rs:17-18`, `file_search.rs:57-64`) | collect всего дерева до truncate (§3.3 ниже) |
| `read/edit/apply_patch` | без подпроцессов | whole-file 4MiB (`ports.rs:473`) | edit: 2 whole reads/файл (`edit_core/virtual.rs:130,282,295`) |

`read_to_end` на детях **NOT FOUND** — везде инкрементный drain с капом.
mmap в скоупе — **0** (SIGBUS-риск только в legacy pi-builtins
jq/sed/tac). Walker: `.skip_aragent_tmp(true)`, FollowLinks::Never
(`file_search.rs:215-230`), но `collect_with_heartbeat` материализует
**всё** дерево, truncate после (`:336`) — память O(дерево).
Regex компилируется раз-на-вызов, не в цикле (`file_search.rs:365`).
VCS: gix in-process по умолчанию, CLI только сеть + reftable
(`pi-vcs/git/cli.rs:1-13`); `--no-optional-locks` только у read-only
режима (`cli.rs:106-107`); явной обработки `index.lock` **NOT FOUND**;
`AndroidGitPort` без мьютекса (`git.rs:~30-47`) — stage/commit/
checkpoint могут гонять друг с другом и с пользовательским `git` в
bash. Кэш gix без байтового бюджета (`git.rs:47` OnceLock на жизнь
процесса). **fastproot: NOT FOUND в коде** (только doc-комментарий
`hooks.rs:25`); **qjs в android-kernel: NOT FOUND** (Python-only,
`languages.rs:1`).

### 3.4 RAM-сторы / SQLite / Go (Блок 5)

| Стор | Заявлено | Реально enforced? | Риск роста |
|---|---|---|---|
| SnapshotStore | 8MiB LOW / 24MiB HIGH, файл ≤4MiB, путей ≤256, версий ≤4 (`snapshot.rs:22-29`) | **Да**: `total_bytes` сумма `text+raw` (`:183`), reject >cap (`:282-295`), LRU-evict (`:192-215`); wiring `engine.rs:557` | Per-engine bound; ок |
| Workspace-cache | 2 (LOW) / 4 (HIGH) (`bridge.rs:711-712`) | **Да**: LRU-evict неактивного (`workspace_manager.rs:243`), dispose kernel (`:257-263`) | По счёту; per-workspace RAM не байт-учитывается |
| StagingStore | cap 4 (`ast_edit.rs:19`) | **Да**, oldest-evict (`:130-132`) | Пейлоад батча — вне стора |
| BlobStore (disk CAS) | extract ≥1024B (`blob.rs:231`) | GC только unreferenced, grace 60s (`:128-150`) | **Диск без total-cap** |
| MemoryStore (SQLite) | в android **NOT FOUND**; донор `crates/aragent/memory_store.rs` | PRAGMA: WAL проверяется (`:613`), busy_timeout 5s (`:612`), synchronous=FULL (`:622`), FK ON (`:623`); cache_size/mmap_size/page_size **NOT FOUND** (дефолты ~2MB); транзакции Immediate (`:672+`), кроме recall-bump вне транзакции (`:1126-1134`); FTS5 + **все 3 триггера incl. `memories_fts_au`** (`:142-162`) | vector recall: полный скан scoped-строк в bounded heap (`:989-1015`) |
| ArtifactStore / SkillStore | — | **NOT FOUND** на HEAD (grep 0) | (Блок 4 в работе изолированно) |

RAM-профиль: `RamProfile.kt:15-18` (totalMem, ≤0→LOW) →
`AgentService.kt:66-77` → JNI → `HostRamProfile` порог 8GiB
(`bridge.rs:732-745`, тесты `:350-358`). До Go **не доходит**:
`GOMEMLIMIT=192MiB` фикс (`0002:27`), shim 64MiB (`0001:616`),
`RouterConfigs.kt:34-71` env не эмитит. Go: кастомный Transport —
только readiness-probe (`router.go:1235`); upstream-транспорт CPA
вне дерева; SSE в Go **NOT FOUND** (парсит Rust: 64MiB total cap
`router.rs:633`, buffered-line риск внутри капа); body-close —
2 сайта ручных, оба с LimitReader (`router.go:1104,1249`); осиротевшие
OAuth-forwarder горутины без ctx (`:1178,1192`).

### 3.5 Android / Compose UI (Блок 6)

Poll 120/400/1000ms (`AgentChatViewModel.kt:1845,2939-2941`), parse на
IO. Горячий путь: decoder коалесцирует дельты (`ProtocolEventDecoder.kt:362-375`),
но VM копирует весь бабл на каждый flush (`text + delta`,
`ChatStateReducer.appendedAssistantDelta` из `AgentChatViewModel.kt:2175-2203`) —
O(len)×~8/s на длинном стриме; `tool.partialOutput + text` + takeLast
32KiB (`:2490-2493,2945`). Markdown парсится **на Main** в композиции
(`RichContent.kt:81`), митигировано stable-prefix кэшем
(`MarkdownCache.kt:165,174-196`, капы 64×256KiB и т.д.). Tool-карточки:
`remember(tool,...)` re-key на каждый chunk → полный re-parse
(`ChatToolCards.kt:1677`); `parseToolJsonObject` — parse+tree-copy
(`ToolPresentation.kt:154-166`), `detailsJson` удерживается без капа
в `ToolRun` (`ChatModels.kt:72`) — таймлайн-капа **NOT FOUND**.
Скролл: `reverseLayout=false` (`AgentChatScreen.kt:1013-1018`),
FollowState машина (`ChatScrollPolicy.kt:18,38`), IME-инсеты в
pin-эффекте (`:624-627,839ff`). Утечек корутин нет: GlobalScope **0**,
`onCleared` отменяет poll+runtimeScope (`AgentChatViewModel.kt:555-575`);
кандидат: `routerStartScope` без cancel-сайта
(`AndroidAgentRuntime.kt:106`).

### 3.6 Сборка / бинарники / D83 (Блок 7)

Профили root `Cargo.toml:37-120`: release `opt3/lto=fat/cu=1/strip/
panic=unwind`; ci `lto=thin/cu=16`; **android-apk `opt="z"`** (`:73-82`)
— размер против скорости на мобильном CPU (осознанный выбор профиля,
но lto=fat+cu=1 — время CI). Per-crate профилей **NOT FOUND**.
Go: `-trimpath -ldflags="-s -w"`, `max-page-size=16384`
(`android-apk.yml:244,260-263`); Rust android: тот же page-size +
`llvm-strip` (`:1370-1390`). Gradle: compileSdk 37/min 26/**target 28**/
`arm64-v8a`/legacyPackaging/minify+shrink (`agent-app/build.gradle.kts:12-55`),
release подписан **debug-ключом**; дубль-модуль `:app` существует.
`.so` в дереве: **NOT BUILT** (jniLibs пуст); `check-16kb-elf.sh:1-29`
проверяет все PT_LOAD `align≥16384` (`android-apk.yml:268,379,439,530,585`);
CI дополнительно ассертит состав APK (`unzip -l`: 7×`.so`+zip+pem+dex).
D83: notices собираются и гейтятся (`android-apk.yml:748,1027-1054`),
но **в APK не попадают** (см. Топ-5.5) — комплаенс-риск релиза.
