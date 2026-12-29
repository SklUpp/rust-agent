---
title: "Финальный аудит дерева rust-agent (HEAD cd3cf477): верификация блоков, отбор и roadmap"
kind: status
status: historical
date: 2026-12-30
updated: 2026-12-30
domain: cross-platform
---

# Финальный аудит дерева `~/rust-agent` (HEAD `cd3cf477`, 2026-12-30)

Read-only аудит текущего дерева по 8 блокам (5 скаутов, верификация по
`file:line` на HEAD). CI для `cd3cf477` — success (полный workflow).
Формат: таблица верификации → отбор ДЕЛАТЬ СЕЙЧАС / ПОТОМ / ВЫЧЕРКНУТЬ →
roadmap/DAG фасадами с атомарными коммитами → вопросы владельцу.

## 1. Таблица верификации фактов

| Пункт | Реальный статус в коде | Итог | Риск / сложность |
|---|---|---|---|
| 1a walker overflow-probe | `lib.rs:1208-1252` limit=None probe, `RequestVisitor.limit=None:1018` — guard не срабатывает; тест exact-fit есть | **Уже работает** | 0 — не трогать |
| 1b router base-path + TLS | `validate_base_url:78-108` путь разрешён, `..`/`%2e` отклоняются; remote builder по флагу (`:226`). ⚠ `no_proxy`+redirects-none только у loopback (`tls.rs:63`) | Подтверждено (с хвостом) | S: выровнять remote builder |
| 1c CLI loopback-ветка | `main.rs:92` fallback на Err → loopback-with-path получает remote builder + теряет web_search | **Баг подтверждён** | S (~10 LOC): ветвиться по host-is-loopback |
| 1d Android tails | SessionInfo-разделение есть (`AgentSheets.kt:1920+`), `<1%` есть (`values:193`), read.warnings badge есть (`DetailsFacts.kt:139`), buildTurns по turnId O(1) (`TimelineProjector:782`), footer-тиккер только live (`ChatTurnFooter:137`), headerExternalAction единый (`ChatToolCards:1252`). Остаток: литерал `[doc]` жив — `ToolPresentation.kt:958`; пустые лямбды Ask — не дефект (receiptMode/no-op) | Почти всё уже сделано | [doc]: тривиально |
| 2 brush 0.3+0.4 | Две версии в lock (`:443`/`:458`); `cargo metadata`: pi-shell→^0.3, vendored brush-core→^0.4.0, pi-builtins→^0.4.0. Ломаются: `pi-shell/policy.rs:39,619,885`, `minimizer/plan.rs:28,82` | Подтверждено | Unify ~15 LOC, fail-closed Prompt |
| 2 AST-покрытие | AST-сырьё ≠ android-лексика: pi-shell не умеет refspec/writey/protected — adapter обязан портировать ~110 LOC android-логики; капа длины входа **нет** (только MAX_DEPTH=8) | Подтверждено с коррекцией | Adapter −200/+110, +cap 64 KiB |
| 3 router redact | `redact_text:863` — только литеральный api_key; чужие секреты уходят в `ApiError.details` | **Баг подтверждён** | S (~5 LOC существующим `redact_secrets`) |
| 3 экспорт/журнал | Журнал verbatim (правильно, replay-паритет), экспорт без редакции (`store/search.rs:255`, engine `session_search.rs:214`) | Подтверждено | Redact только на экспорте |
| 4 ContextOverflow | Продюсеров в android = **0** (grep); 400→InvalidRequest (`router.rs:1195`), SSE→Protocol (`framing.rs:187`); halve-retry (`compaction.rs:402`) достижим только из тестов | **Опровергнуто (потерян)** | Classifier ~60–100 LOC, оба хопа |
| 4 ModelInfo | `context_window`/`max_output_tokens` есть, `input_limit` нет (`domain.rs:1404`); при обоих значениях вводной cap игнорируется → окно компакции завышено | Подтверждено | Split поля — M |
| 4 pre-pass компакции | Внутри `maybe_compact_history` KV-безопасно (граница релэтча Dynamic, `session_actor.rs:1183`); нужен backup/restore ради fold-паритета (`ports/history.rs:204`); chunk-only вариант ≈ ноль ценности (`bound_output` уже капит ingest) | Реализуемо (option b) | ~120–180 LOC + parity-тест |
| 5 patch context | Uniform-delta путь контекст сохраняет (`patch.rs:851`), но trim-ранг переиздаёт авторский отступ (`:747`), endings — позиционный splice (`text.rs:144`); EOF-retry на trailing-empty нет (`apply_hunks:920-944`) | Частично опровергнуто | Identity-split ~60–100 LOC |
| 5 ambiguous/notfound | Ambiguous = только номера строк (`replace.rs:89-97`); notfound-фрагмент уже хорош; already-applied проверки нет | Подтверждено | ~45 LOC суммарно |
| 5 omission-плейсхолдеры | Детектора нет; `patch.rs:554` молча скипает `...`-строки. Размещение: warn-only в `tools/edit.rs:255` + `write.rs:178`, code-extensions only | Gap подтверждён | ~50 LOC, FP-осторожно |
| 5 compile_pattern cache | `ops.rs:103` — мёртвый код, 0 вызовов; живой путь компилирует раз на язык (`file_search.rs:715`) | **Опровергнуто → strike** | 0 |
| 6 exact-cycle | Хуки есть (`repetition.rs:110-120`), не подключены; warn-only вариант ничего не даёт сверх `observe()`; нужен capped injection-retry по TTSR-образцу (~70 LOC + тесты) | Подтверждено (дизайн готов) | Medium, DO-LATER |
| 6 max_steps детей | Наследуется: Android 50 / CLI 100 (`app_host.rs:1652`), роль не различается; reminder ephemeral-append ~20–25 LOC (steer-очередь грязнит журнал) | Подтверждено (с коррекцией 50≠100) | S |
| 6 parallel task cards | Отдельные карточки уже есть (grouping по stepIndex, `TimelineProjector.kt:846`); `[s-sub-…]` — косметика (1 строка, `app_host.rs:1504`) | Подтверждено | Тривиально |
| 7 CLI готовность E.3 | Флаги/wiring полны (ATT C5), но **session id нигде не печатается** (`main.rs:170-217`); stdin-prompt ⇒ авто-Deny апрувов (`:353`); Ask-port недоступен (`:134`); ключ обязателен даже на loopback (`:408`) | Блокеры названы | Печать id: S; остальное M |
| 8 Denied≠Failed | Подтверждено на HEAD: `denied` не benign (`ChatModels.kt:200`) → failed-счётчики **и errorsFixed-леджер** (`TurnDigest.kt:262`); Cancelled — карточка Failed, но исключён из счётчиков | **Баг подтверждён** | S: добавить в benign + тест |
| 8 cancelTurn/очередь | Очередь чистится на TurnFinished (`AgentChatViewModel.kt:3484`), не в cancelTurn — корректно; disconnect pendingApprovals не чистит (чистит start) | Подтверждено | 0 / хвост LATER |

## 2. Итоговый отбор

### ДЕЛАТЬ СЕЙЧАС
- **Brush 0.4 unify → AST-адаптер с капом 64 KiB** — двойной парсер в .so +
  расхождение семантик policy; unify ~15 LOC, адаптер −200/+110.
- **Overflow-классификатор в оба хопа** (`framing.rs:187-218`, `router.rs`
  status/detail) — оживляет существующий halve-retry; ~60–100 LOC.
- **Router shape-redaction** существующим `redact_secrets` в
  `sanitize_error_detail` — ~5 LOC закрывают утечку чужих секретов.
- **Denied-benign в UI** (`ChatModels.kt` + тест) — чинит ложный errorsFixed.
- **`[doc]`-литерал убрать** (`ToolPresentation.kt:958`) — тривиально.
- **CLI: loopback-ветка по хосту + печать session id** — S×2, разблокируют E.3.
- **Subagent role max_steps + ephemeral reminder + prefix trim** (~25 LOC).
- **Patch identity-split + EOF-retry; ambiguous-сниппеты + already-applied**
  (~150 LOC суммарно, режут retry-ходы).

### ДЕЛАТЬ ПОТОМ
- Pre-pass collapse option (b) — после классификатора и замеров размеров;
  KV-безопасен только строго внутри `maybe_compact_history` при пробитом пороге.
- Split `input_limit` в ModelInfo.
- Exact-cycle с capped injection-retry (дизайн: abort attempt → injection,
  кап 2, TTSR outranks, user-cancel не перехватывать).
- Omission warn-detector (write — первым местом, warn-only).
- Перенос сканера секретов в engine (`secrets.rs`) + export-редакция;
  log.rs только с Kotlin LogRedactor-паритетом (решение владельца-нюанс).
- CLI `--json` через `encode_event`, stdin AskPort, approval-diff-превью,
  пустой ключ на loopback — по опыту E.3.
- Remote builder: no_proxy + redirect policy как у loopback.

### ВЫЧЕРКНУТЬ
- Walker-правки (probe работает; Fresh/filtered=0 — документированный контракт).
- Compile_pattern cache (мёртвый код; живой путь раз-на-язык).
- Warn-only exact-cycle wiring (ничего не добавляет).
- Child-id группировка UI (stepIndex уже корректна).
- Per-turn prune и новый journal-event для компакции (KV/паритет).
- Chunk-only collapse (ценность ~0 при живом `bound_output`).
- Журнал-редакция на записи (replay/KV-паритет).
- TUI-picker/RePL в CLI.

## 3. Roadmap / DAG

**Фаза 0 — быстрые хвосты (параллельно, файлы не пересекаются):**
- `fix(ui)` Denied→benign (`ChatModels.kt` + тест)
- `fix(ui)` убрать `[doc]` (`ToolPresentation.kt:958`)
- `fix(cli)` loopback-ветка по хосту + печать session id (`main.rs`) —
  **строго перед E.3**

**Фаза 1 — фундамент/безопасность:**
- `fix(router)` overflow-классификатор (`framing.rs`, `router.rs`)
- `feat(policy)` brush 0.4 unify (`Cargo.toml`, pi-shell ×2) — **строго перед** →
  `refactor(policy)` AST-адаптер + cap 64 KiB (pi-shell API, android `policy.rs`)
- `fix(router)` shape-redaction (`router.rs`) — после классификатора (тот же файл)
- `fix(subagents)` role max_steps + reminder + prefix trim (`app_host.rs`, `turn_loop.rs`)
- `fix(edit)` patch identity-split + EOF-retry (`patch.rs`) ∥
  `fix(edit)` ambiguous-сниппеты + already-applied (`replace.rs`) — параллельно

**Фаза 2 — E.3:** контрольный прогон на отдельной ветке (yolo + prompt argv +
явные `--model/--api-key` работоспособны уже сейчас; после Фазы 0 — со
session id). Гейт: маленькая реальная задача → зелёный CI ветки. Коммитов кода
не требует.

**Фаза 3 — точечно после E.3:** перенос сканера в engine + export-редакция ·
pre-pass collapse (b) · `input_limit` split · exact-cycle capped · omission
warn · CLI `--json`/AskPort по опыту прогона.

**Гейты:** после каждой фазы — Termux (`rustfmt --check` тронутых `.rs`,
`ktlint` тронутых `.kt`, `gen-protocol-dto.py --check`,
`enumerate-contracts.py --check`, `check-docs.py`, `git diff --check`);
CI — `cargo test --locked` затронутых крейтов, clippy `--all-targets`,
gradle-тесты на Kotlin-коммитах Фазы 0, detekt (имена baseline-функций не менять).

## 4. Вопросы владельцу

1. **Значения role max_steps:** Explorer 25 / Reviewer 35 (предложение аудита)
   или иные? Дефолт родителя остаётся 50 (Android) / 100 (CLI).
2. **E.3 до или после Фазы 1?** Сейчас прогон возможен (yolo+argv), но вслепую
   по session id до Фазы 0. Рекомендация: Фаза 0 → E.3 → Фаза 1.
3. **Pre-pass компакции (Фаза 3):** делать сейчас ради экономии summarizer-входа
   (parity-сложность backup/restore), или сначала замерить размеры tool-выводов
   после `bound_output` и решить по цифрам?
