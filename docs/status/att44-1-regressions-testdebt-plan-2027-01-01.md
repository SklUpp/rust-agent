---
title: "ATT-44.1: добивка регрессий и тест-долга после полного патча ATT-44"
kind: status
status: active
date: 2027-01-01
updated: 2027-01-01
domain: cross-platform
---

# ATT-44.1 — добивка регрессий и тест-долга ATT-44

- Предшествующий план: [att44-stabilization-plan-2027-01-01.md](att44-stabilization-plan-2027-01-01.md)
- Продолжение: [att45-phases-6-8-2027-01-01.md](att45-phases-6-8-2027-01-01.md) (Фазы 6–8)
- База: HEAD `5fa2399a` (полный патч ATT-44 `b95c0e0b..5fa2399a`, 47
  коммитов, CI `53094954614` 21/21 success).
- Источник: промпт владельца ATT-44.1 (2027-01-01).
- Исполнено: HEAD `7f8f2be2`, полный CI `53106137843` (workflow_dispatch,
  completed success, 21/21 job зелёные); до P2-фикса `policy.rs` —
  `3b781879`/`53103166345` success.

## Границы

- Без лишнего рефакторинга.
- НЕ трогать `preserve-and-continue`, `!emitted` overflow guard и
  бэклог `PLAN.md` (не тронуты).
- Гейты на Termux: `rustfmt`, `ktlint`, `detekt`, `gofmt`,
  `gen-protocol-dto --check`, `enumerate-contracts --check`,
  `check-docs.py`, `git diff --check` — зелёные; тяжёлое — CI
  `workflow_dispatch` 21/21 success (`53103166345`).
- Каждый P1/P2 — с регрессионным тестом (P2.4/P2.5 точечные — с
  тестами там, где менялось поведение).

## Трекер

| Блок | Скоуп | Статус |
|---|---|---|
| 1 | P1: баги/регрессии (5 пунктов) | done (5/5 Fixed) |
| 2 | P2: гонки, парсер, IPC, мелочи, сверка трекера | done (5/5 Fixed) |
| 3 | Критичный тест-долг (3 пункта) | done (3/3) |

## Блок 1 — P1

- [x] 1.1 `HookWarningsBanner` на открытии/создании сессии:
  fire-and-forget `sessionStatusProbe` после `openSessionInternal` и
  создание сессии синхронизирует `hookWarnings`/`hookPendingNextSession`
  (`stateAfterSessionStatusProbe` с session-guard); `confirmHookTrust`
  (`applyHookTrust`) и `setHooksEnabled` при `applied == false`
  выставляют `state.error` через `hookActionErrorState`.
  Коммиты `f0050435`, `67ce90b0`; тесты `Att441VmTest`.
- [x] 1.2 `PR_SET_PDEATHSIG`: `parent_pid = std::process::id()` до
  `pre_exec` в `eval_kernel/kernel.rs` и
  `brush-core/sys/unix/commands.rs`; проверены call-site'ы (дети не
  стартуют с эфемерного spawn_blocking-потока); Linux-тесты в
  `pi-sys/src/process.rs` и тест живучести `eval_kernel` >10 c под
  Tokio. Коммит `420fbbf1`; P3 ревью (Race на pre_exec) —
  задокументировано, не блокирует.
- [x] 1.3 Обход `"dd of="` через `sh -c`/`bash -c`/`eval`:
  `policy.rs` распознаёт интерпретаторы+Pуthon `eval`, разворачивает
  флаги (`-euo pipefail -c`, `-W ignore -c`), negative-кейсы сохранены.
  Коммиты `e569ad02`, `b86496d8`; тесты в `policy.rs`.
- [x] 1.4 Потеря эмбеддинга после `memory_edit(Update)`:
  best-effort re-embed одной записи вне транзакции (короткий таймаут +
  cancel); ревью-гонка закрыта: `edit_visible_with_change` возвращает
  `body_changed` из транзакции (без pre-read), запись вектора идёт
  через `put_embedding_if_body_unchanged` (проверка body в Immediate-
  транзакции). Коммиты `b39aaf23`, `bef27135`; тесты
  `memory_edit_update_reembeds_edited_record_for_semantic_recall`,
  `memory_edit_update_keeps_edit_when_reembed_fails`,
  `guarded_put_embedding_skips_stale_body_snapshot`. Ревью SHIP.
- [x] 1.5 `read_ranges_sync` > 4 MiB: явный признак усечённого подсчёта
  (`total_lines_capped`), вывод `tools/read.rs` не рапортует «всего 10
  строк». Коммит `6b4f79bc`; тест в workspace/read.

## Блок 2 — P2

- [x] 2.1 staged-файлы при смене сессии: error-ветка `sendMessage`
  удаляет только `attachments` неудачи при смене сессии (никогда
  `pendingBefore`); `reconcileQueuedPromptsAfterCancel` удаляет staged
  только при совпадении `beforeState.sessionId == sessionId ==
  updated.sessionId`. Коммиты `f0050435`, `3b781879`; тест
  `cancelReconcileAfterSessionSwitchDeletesNothing` + sendMessage кейс.
- [x] 2.2 `MarkdownParser.kt`: закрывающий fence требует blank
  remainder (```` ````markdown ```` внутри ``` и `~~~kotlin` внутри
  `~~~` не закрывают); зеркалирование в `MarkdownCache.stableBoundary`
  и `markdownToPlainText` (ревью-находки: backtick в info только у
  backtick-заборов, P2 `3b781879`). Тесты в `MarkdownParserTest.kt`,
  `MessageActionBarTest.kt`; ревью SHIP.
- [x] 2.3 `setVerboseUntil` — `oneway void` в `IAgentService.aidl`,
  вызов не блокирует UI; сноска в Diagnostics про UI + `:server` и
  перезапуск для роутера. Коммит `4aad105b`.
- [x] 2.4 Мелочи: `find.rs` `note: {warning}`; `proguard-rules.pro`
  `kotlinx.serialization.KSerializer`; `router.go` ровно одна схема
  `http://`/`https://` + тест `http://https://127.0.0.1:8090`
  (`router_test.go`). Коммиты в составе среза Att441Misc.
- [x] 2.5 Сверка трекера: `first_user_text` в `aragent-cli/src/main.rs`
  ограничен по длине (`c0f688be`, тест). `chat_status_context`:
  строки `ctx %1$s` живут в `agent-app` (`values/strings.xml:237`,
  `values-ru/strings.xml:228`, вызовы `AgentChatScreen.kt:1645`,
  `AgentSheets.kt:2008`); в `core/chat-ui` остаётся только
  `chat_status_context_unknown` (`core/chat-ui/.../strings.xml:30`);
  `%1$d`-дубля на базе `5fa2399a` уже не было — расхождение
  закрыто сверкой/удалением мёртвой строки ранее.

## Блок 3 — тест-долг

- [x] 3.1 Тест foreground-гейта overflow-проб: `overflowResyncEligible`
  (`canResyncOverflowNow` делегирует) + фоновые пробы не уходят;
  `Att441VmTest.kt`. Коммит `f0050435`.
- [x] 3.2 `badgeAnchorTurnId`: чистая `internal fun
  resolveBadgeAnchorTurnId(...)` в `AgentChatScreen.kt` + unit-тест
  (валидный anchor, устаревший → fallback, пустой список).
  Коммит `4aad105b`.
- [x] 3.3 Баннер `confirmHookTrust`: `running == true` не гасится;
  idle + ошибка open — остаётся; idle + успех — снимается
  (`hookTrustReopenEligible`/`hookTrustReopenClearedBanner`).
  Коммиты `f0050435`, `67ce90b0`; тесты `Att441VmTest.kt`.

## Верификация

- Локально: `rustfmt --edition 2024 --check` (изменённые файлы; для
  `crates/pi-sys/src/process.rs` stable rustfmt шумит на pre-existing
  nightly-стиле `struct_field_align_threshold=20` — CI Rust format
  green), `ktlint --editorconfig .editorconfig` (exit 0),
  `detekt-cli-1.23.8` с baseline (exit 0), `gofmt` (clean),
  `gen-protocol-dto --check` OK, `enumerate-contracts --check` OK,
  `check-docs.py` OK (97 docs), `git diff --check` OK (повторно после
  P2/P3 фикса `7f8f2be2` — rustfmt/ktlint/detekt/docs/diff OK).
- CI: `workflow_dispatch` `53106137843` на `7f8f2be2` — completed
  success, 21/21 job зелёные (`watch_rc=0`); исходный прогон
  `53103166345` на `3b781879` тоже success.
- Независимое ревью: `ReviewAtt441Deepseek` (исходный + recheck после
  P2), `ReviewAtt441Vm`, `ReviewAtt441Memory` — SHIP после P2/P3
  фиксов `3b781879` и `7f8f2be2` (P2 `policy.rs`: пропуск аргумента
  флагов `-o`/`--rcfile`/`--init-file`/`-w`/`-x` до `-c`; P3:
  формулировка 2.5, тест `beforeState` guard).
- Собственный аудит кода по плану (read-only): все 13 пунктов и
  границы подтверждены по file:line; границы не нарушены.
- Остаточные (б) вне скоупа: stale-put возможен в `backfill`/`retain`
  (существовало до `bef27135`), Pi P3 race `pre_exec` — не блокеры;
  P3 ревью: тесты 1.2 (`spawn_process` прямо в async) и 1.5
  (синтетический shape `render_ranges`) не ловят заявленную
  регрессию целиком; `1.5`-флаг корректен как контракт API.
