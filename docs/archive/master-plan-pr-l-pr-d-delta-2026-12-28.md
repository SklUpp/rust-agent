---
title: "Дельта мастер-плана PR-L/PR-D с последним unified-continuation-plan"
kind: archive
status: superseded
date: 2026-12-28
updated: 2026-12-29
superseded_by: "docs/status/unified-continuation-plan.md"
archived_reason: "дельта мастер-плана исчерпана его исполнением"
domain: android
---

# Дельта: мастер-план PR-L/PR-D vs unified-continuation-plan

База сравнения: `docs/status/unified-continuation-plan.md` на `fc18a852`
(HEAD после зелёного CI `52253693488` и гигиены доков). Дословный текст
нового мастер-плана: `docs/status/master-plan-pr-l-pr-d-2026-12-28.md`.

## Не дублировать: уже закрыто на HEAD

- PR 1.5, PR 2.1–2.5, Post-Wave-2 Audit PR — закрыты и верифицированы
  (см. журнал в unified-continuation-plan).
- Chat UI design-system batch (блоки 1–4): `reverseLayout=false`,
  FollowState-машина, `isActive`-инвариант, 5 архетипов и 3-слотовая
  шапка, Todo-коалесценция, снос StreamingDock и `⋮`-кнопки, long-press
  меню, `FullTextDialog` на LazyColumn, walker-skip `.aragent-tmp`,
  футер с cacheRead-иконкой. Todo 21/21, CI `52253693488` зелёный,
  APK `~/apk/agent-7784ba4b/` проверен. В PR-D пункт «Сверка с HEAD по
  UX-пунктам» — только контрольная сверка, не повторная реализация.
- CI-оптимизация уже на месте (fail-fast kotlin-compile, matrix
  unit-tests, NDK/CPA caches); PR-D меняет только license-audit шаг.

## Новое: PR-L (Logging & Diagnostics)

В unified-плане этого не было (были только device-pending «CPA live
smoke» и «PSS 4 GB»):

- Модуль `:core:diagnostics`: NDJSON-треки на процесс, Flight Recorder
  (256 DEBUG в RAM), `LogRedactor`, ротация 1–2 MiB + gzip-архивы,
  глобальная квота `logs/` 20 MiB, crashes/ отдельно (20 файлов).
- `DiagLog.init` + UncaughtExceptionHandler в `AragentApplication` —
  сейчас onCreate отсутствует, а KDoc запрещает I/O в onCreate:
  init обязан быть ленивым (writer-thread стартует при первой записи),
  иначе нарушим собственный инвариант приложения.
- Rust: `tracing` facade в engine (без subscriber), лёгкий
  `tracing::Subscriber` в `aragent-android/log.rs`, panic-dump в
  `jni.rs`, события bridge/адаптеров/journal. Сейчас: `eprintln!` в
  `engine.rs:925,961`, `tracing` в workspace нет.
- FrameMetrics (>2*frameBudget), переходы FollowState, PSS/onTrimMemory,
  main-stall watchdog 2.5 с, historical exit reasons (API 30+).
- Закрытие тихих catch в 5 файлах (якоря §II.3 мастер-плана — точечно
  перепроверить перед правкой, строки могли сдвинуться).
- FileProvider только на `logs/exports/`, `DiagnosticsExporter` (.zip с
  meta/crashes/merged-timeline/current+archive/router main.log),
  UI «Настройки → Диагностика» ровно из 4 элементов.

## Новое и перекрытия: PR-D (Visual)

- Новое: `primary` `#8AB4F8` вместо сиреневого `#D0BCFF`
  (`AragentTheme.kt:370`, в мастер-плане якорь `:347-355` устарел);
  режим Graphite `#0D0F14`; тональная лестница 4 уровней + User
  Landmark `#151E2E` (сейчас `:145` `#1C1C1C`); роли акцентов
  (нейтральный / `#8AB4F8` / `#89D281`·`#FC3A4B` / `#E4C00F`).
- Новое: встроенные шрифты Inter (regular/italic/semibold) +
  JetBrains Mono (regular/medium) в `res/font/` — каталога нет,
  TTF и SHA-256 пинятся в PR-D, лицензии OFL-1.1 в D83.
- Новое: `MetaDivider()` и запрет `·`/`•` в шапках/футерах/слотах
  (кроме Markdown-списков); ханки диффа — 1dp линия вместо `···`.
- Новое: MIT `FileIcons.kt` (Material Icon Theme 5.41.0, ~80–100
  VectorDrawable) — файла нет; подсветка 4-цветная в CodeBlockCard
  (сейчас `RichContent.kt:483`, в плане `:461`); метка языка.
- Новое: Markdown-ссылки `[label](url)` только http/https через
  `LocalUriHandler` (сейчас парсер ссылок отсутствует).
- Новое: `detailsFactsOf` читает готовые поля grep
  (`matches`/`matchingFiles`/`limitReached`/`outputTruncated`/
  `skippedUnreadable`, `grep.rs:256-268` подтверждены) и ast_grep
  (`totalMatches`/`matchesReturned`/`limitReached`,
  `ast_grep.rs:156-164` подтверждены) вместо regex `grepSkippedCount`;
  функция сейчас на `ToolPresentation.kt:3314` (якорь плана `:3137`
  устарел). `web_search.rs:115-119` отдаёт только query/backend —
  добавить `sources[]`+`count` при структурированных результатах.
- D83: шаг `Assemble THIRD-PARTY-NOTICES.apk.txt` дополняется
  OFL-1.1 (Inter, JetBrains Mono) и MIT (Material Icon Theme)
  записями с `grep -q` проверками.

## Устаревшие якоря мастер-плана (сверено с HEAD)

| Якорь в плане | Факт на HEAD |
| --- | --- |
| `AragentTheme.kt:347-355` BrandDarkColors | `:366` (`primary` на `:370`) |
| `userMessageBg` серый на `:143` | `:145` (`0xFF1C1C1C`) |
| `CodeBlockCard` `RichContent.kt:461, 530` | `:483` |
| `TableBlock` `:170-340` | `:192` |
| `detailsFactsOf` `ToolPresentation.kt:3137` | `:3314` |
| `engine.rs:925` и `:961` eprintln | точно (`:925`, `:961`) |
| `scout-logging.md` §5 | файла нет; инвентарь тихих catch — `docs/status/pack-2-adapters.md` + прямые якоря §II.3 |
| NativeLog `router-bridge/.../NativeLog.kt` | пакет `dev.aragent.core.nativebridge`, API `init(File)/d/i/w/e` |

## Порядок после синхронизации

Этап 0 (этот файл + sync доков) → PR-L целиком (двойное саморевью,
CI, APK) → PR-D целиком (CI, APK). PR 4.0 из unified-плана сдвигается
после PR-D.
