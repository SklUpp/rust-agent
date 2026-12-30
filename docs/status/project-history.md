---
title: "Обзор и история проекта rust-agent: архитектура, вехи, как читать доки"
kind: status
status: active
date: 2026-12-30
updated: 2026-12-30
domain: cross-platform
---

# Обзор и история проекта `rust-agent`

Единая входная точка для понимания, что это за проект, как он устроен
и как дошёл до текущего состояния. Живое состояние исполнения (хеши,
остатки, вердикты) здесь **не дублируется**: оно ведётся в
`status/plan-execution-state.md` и меняется только там. Нормативные
инварианты — в корневых `AGENTS.md`/`PLAN.md` и в
`architecture/minimal-agent-router-implementation.md`; этот документ —
карта и хронология, не норматив.

## Что это

`rust-agent` — автономный Android-агент программирования: чат с
моделью (роутер CPA или прямой API), инструменты чтения/правки кода,
поиска, шелла и субагентов, работающие в рабочем каталоге проекта
пользователя. Целевая платформа: Android arm64, `minSdk 26`,
`targetSdk 28`, упор на устройства с 4 ГБ RAM и экран 90 Гц
(бюджет кадра 11.1 мс). Агент должен уметь сам дорабатывать свой
репозиторий через CLI (`aragent-cli`) по контрактам `AGENTS.md` +
`PLAN.md` — это контрольная точка самодостаточности (блок E.3).

## Архитектура (факт на текущий HEAD)

Три изолированных процесса, один писатель логов на процесс:

| Процесс | Роль | Ключевой код |
|---|---|---|
| UI (основной) | Compose-интерфейс, лента чата, скролл, настройки, диагностика UI | `android/agent-app`, `android/core/chat-ui`, `android/core/ui`, `android/core/diagnostics` |
| `:server` (FGS) | Движок агента: ход/шаг, инструменты, политика, журнал сессий, память | `crates/aragent-engine` (переносимый), `crates/aragent-android` (JNI-адаптеры) |
| `:router` | Go-роутер CPA: провайдеры моделей, SSE, нормализация usage | `router-android`, `crates/aragent-android/src/router*` |

Горячий путь стриминга: провайдер → `:router` (SSE/usage) →
`:server` Rust (`bridge.rs`) → JNI → Binder (`IAgentService.aidl`,
события ≤ 512 KiB, снапшоты ≤ 384 KiB) → Kotlin-декодер →
`TimelineProjector` → Compose. Очередь событий байт-лимитирована
(4 MiB + control-reserve), durable-события не вытесняются эфемерными.

Жёсткие инварианты (полный список — `AGENTS.md`):

- `aragent-engine` 100% переносим: ноль Android/JNI/HTTP/SQLite/gix,
  ноль `std::fs` в production-коде; ФС — только через порты
  `Workspace`/`SessionLog`.
- Токены: `total_prompt = input_tokens + cache_read_tokens`;
  записи кэша сворачиваются в `input_tokens`, живого `cache_write`
  нет (легаси-журналы читаются со схлопыванием).
- Криптография строго `rustls-no-provider` + `ring`; Android `.so`:
  `panic = "unwind"`, `opt-level = 3`, `strip`, 16 KB ELF alignment.
- Лицензионная чистота релиза (D83): `THIRD-PARTY-NOTICES.apk.txt`
  внутри APK; донорный код — только с MIT/Apache-атрибуцией в том же
  коммите. Замороженные зоны (`android/app`, `feature/*`,
  `:core:data`, `:core:native`, `crates/pi-agent`, `crates/aragent`)
  — только чтение.

## Хронология вех

Даты — по git-истории; детали и хеши — в
`status/plan-execution-state.md`, решения — в
`decisions/architecture-decisions.md` (D01–D83, D97).

- **2026-11 — основание.** Первые коммиты репозитория; наследие
  предшественников (`arag`/OMP-дискуссии, журнал целевых решений
  2026-11-29) зафиксировано как входные решения, а не как код.
- **Минимальный стек.** Удаление legacy-графа; живой контур сужен до
  engine + Android-хост + router-bridge + chat-ui. Доноры OMP
  переиспользуются точечно по Reuse-First Gate (полные порты чистых
  алгоритмов с тестами и атрибуцией, без зависимостей `omp-*`).
- **PR 2.x.** Роутер CPA (патчи `router-android/patches/cpa`), SSE и
  нормализация usage, UI-пакеты; hashline — полный порт OMP TS
  `@oh-my-pi/hashline` 18.1.5 (решение Option B).
- **PR-L / PR-D.** Сквозное логирование (`:core:diagnostics`, NDJSON,
  Flight Recorder, редакция секретов, экспорт `.zip`) и визуальная
  дизайн-система (монохром MD3, темы AMOLED/Light/Dynamic, шрифты
  Inter/JetBrains Mono, MIT FileIcons, 5 архетипов карточек).
- **Блоки A–E (`PLAN.md`).** A — точные токены, `step_index`,
  авторитетный `TurnSummary`, тест-харнесс ядра. B — полосы контекста
  (`BandAssembler`, KV-кэш), латч ростера, модульный системный
  промпт. C — цикл правок (hashline/AST, дельта-сенсор синтаксиса),
  VFS и `:outline`, анти-цикл по дереву, субагенты PR 4.7a
  (Explorer/Reviewer). D — UI: лента Turn→Step, футер
  `in/out/cache_read`, фиксы скриншотов. E — `aragent-cli` и рельсы
  безопасности политики (E.1/E.2); контрольный прогон E.3 — остаток.
- **Дополнения 1–3 (стабилизация и аудиты).** Починка тестов `ReadTool`,
  Security Gate и SSRF, VFS `memory://`/`artifact://`, декомпозиция
  тестов движка, ATT-19 точечные фиксы, ATT-20 фазы 0–1
  (классификатор `ContextOverflow`, единая версия brush-parser 0.4.0
  и AST-политика, роль-лимиты субагентов, точность edit-патчей).
  Финальный аудит восьми блоков и консолидация доков — 2026-12-30.
- **ATT-21 (волны 0–5).** Конфигурируемые бюджеты субагентов,
  `ModelInfo.input_limit` и ручная компактизация, единый сканнер
  секретов `secrets.rs` с редакцией на экспорте, warn-only детектор
  omission-плейсхолдеров, CLI `--format json`/`--continue`/список
  сессий; далее — Approval scope/origin (волна 3), персистентные
  дочерние сессии и drill-in UI (волна 4), полировка UI/UX и
  контрольный прогон E.3 (волна 5). Исполнение — по одному
  атомарному коммиту на подпункт с независимым ревью и гейтом CI.
- **ATT-22 (комплексная доводка, Supplement 5).** Волны 1–5.3 в коде
  с тестами: hardening безопасности/движка/CLI, scroll-машина и
  RAM-гейты, приоритет code-spans в Markdown и inline-code pills
  (вариант B), OpenCode-лента и карточки тулов, композер и
  `ModelPickerSheet`, manual compaction UX, 3-way rewind с
  64 KiB-превью, `ContextBreakdown`. Далее — глубокий аудит после
  ATT-22 (`status/deep-audit-att22-2026-12-30.md`) с verbatim-скаутами;
  5.4 — только мокап, 5.6 (E.3/Device Smoke) — гейт квоты и устройства.

## Как читать документацию

Порядок и статусы — в `docs/README.md`. Коротко:

1. `AGENTS.md` (корень) — рабочий контракт агента и инварианты.
2. `PLAN.md` (корень) — блоки A–E и дополнения; что делаем сейчас.
3. `status/plan-execution-state.md` — что из плана реально сделано.
4. `architecture/minimal-agent-router-implementation.md` — стек и
   живой журнал отступлений (§14).
5. `decisions/architecture-decisions.md` — принятые решения D01–D83;
   журнал пользователя при расхождении старше документа.
6. `specs/chat-ui-design-system.md` + `status/pr-d-interface-rules.md`
   + мокап `status/pr-d-hybrid-monochrome-mockup.html` — нормативы UI
   (приоритет сравнения: мокап → правила интерфейса → текст плана).

## Обслуживание

Этот документ обновляется редко и только на гейтах волн: вехи,
переход живых потоков в закрытые, смена архитектуры. Текущее
состояние — всегда в `plan-execution-state.md`; расхождение этого
текста с кодом/тестами разрешается в пользу кода, а расхождение с
живым реестром — в пользу реестра с последующей правкой здесь.
