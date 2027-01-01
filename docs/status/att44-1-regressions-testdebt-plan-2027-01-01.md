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
- База: HEAD `5fa2399a` (полный патч ATT-44 `b95c0e0b..5fa2399a`, 47
  коммитов, CI `53094954614` 21/21 success).
- Источник: промпт владельца ATT-44.1 (2027-01-01).

## Границы

- Без лишнего рефакторинга.
- НЕ трогать `preserve-and-continue`, `!emitted` overflow guard и
  бэклог `PLAN.md`.
- Гейты на Termux: `rustfmt`, `ktlint`, `detekt`, `gofmt`,
  `gen-protocol-dto --check`, `enumerate-contracts --check`,
  `check-docs.py`, `git diff --check`; тяжёлое — CI
  `workflow_dispatch` (все 21 джоба зелёные).
- Каждый P1/P2 — с регрессионным тестом.

## Трекер

| Блок | Скоуп | Статус |
|---|---|---|
| 1 | P1: баги/регрессии (5 пунктов) | pending |
| 2 | P2: гонки, парсер, IPC, мелочи, сверка трекера | pending |
| 3 | Критичный тест-долг (3 пункта) | pending |

## Блок 1 — P1

- [ ] 1.1 `HookWarningsBanner` на открытии/создании сессии
  (`AgentChatViewModel.kt`): `openSessionInternal`/создание сессии
  синхронизируют `hookWarnings` + `hookPendingNextSession` (из ответа
  `session.open` или неблокирующий `fetchSessionStatus(sessionId)`
  после открытия); `confirmHookTrust()`/`setHooksEnabled()` при
  `applied == false` выставляют `state.error` вместо тихого return.
  Тест: открытие с `hooks_untrusted` заполняет `state.hookWarnings`;
  `confirmHookTrust` с ошибкой RPC выставляет `state.error` и не гасит
  баннер.
- [ ] 1.2 `PR_SET_PDEATHSIG` гоночный `getppid()` и аудит
  `spawn_blocking` (`eval_kernel/kernel.rs`,
  `crates/vendor/brush-core/src/sys/unix/commands.rs`,
  `crates/pi-sys/src/process.rs`): `parent_pid = std::process::id()`
  до `pre_exec`; все call-site'ы проверены на запуск долгоживущих
  детей с эфемерного `spawn_blocking`-потока (Linux/Android
  `PR_SET_PDEATHSIG` = смерть родительского OS-потока/TID); для
  `pi-sys` Linux unit-тест; тест, что `eval_kernel` переживает >10 с
  работы под Tokio.
- [ ] 1.3 Обход `"dd of="` через `sh -c` / `bash -c` / `eval`
  (`crates/aragent-engine/src/policy.rs`): `sh`/`bash`/`subprocess.run`
  и Python `eval`-сниппет с `dd if=img of=disk.img` блокируются; все
  negative-кейсы (`echo "size of /dev/null"`, `echo of=disk.img`,
  `dd if=img; echo of=disk.img`) сохранены. Тесты на `sh -c`,
  `bash -lc`, Python eval-сниппет.
- [ ] 1.4 Потеря эмбеддинга после `memory_edit(Update)`
  (`crates/aragent-android/src/memory_store.rs`): после успешного
  `edit_visible` с изменённым `content` — best-effort пересчёт
  эмбеддинга одной записи (короткий таймаут + cancel, вне
  SQLite-транзакции). Тест: 2 записи с эмбеддингами →
  `memory_edit(Update)` 1-й → `recall` по семантически близкому
  (лексически отсутствующему) запросу находит обновлённую запись.
- [ ] 1.5 Ложный `total_lines` в `read_ranges_sync` для файлов > 4 MiB
  (`crates/aragent-android/src/workspace.rs`,
  `crates/aragent-engine/src/tools/read.rs`): явный признак
  незавершённого подсчёта (`total_lines_capped` / `Option<usize>`) и
  корректный вывод `read`. Тест: `:1-10` из файла > 4 MiB не
  рапортует «всего 10 строк».

## Блок 2 — P2

- [ ] 2.1 `AgentChatViewModel.kt` (утечка staged-файлов при смене
  сессии): в error-ветке `sendMessage` при
  `updated.sessionId != sessionId` удалять только `attachments`
  неудавшейся отправки, никогда `pendingBefore`; в
  `reconcileQueuedPromptsAfterCancel` удаляемые staged вычислять
  только при `updated.sessionId == sessionId`. Тест: ошибка
  `sendMessage` после смены сессии не удаляет `pendingBefore` старой.
- [ ] 2.2 `MarkdownParser.kt`: закрывающий fence требует
  `trimmed.substring(fence.second).isBlank()` (```` ````markdown ````
  внутри ``` и `~~~kotlin` внутри `~~~` не закрывают блок). Тесты в
  `MarkdownParserTest.kt`.
- [ ] 2.3 `IAgentService.aidl` / `AgentDiagnosticsScreen.kt` /
  `AndroidAgentRuntime.kt`: `setVerboseUntil` неблокирующий для UI
  (`oneway void` или `Dispatchers.IO`); сноска в Diagnostics, что
  режим применяется к UI и `:server` (роутер требует перезапуска).
- [ ] 2.4 Мелочи: `tools/find.rs:549` лишняя точка (`note: {warning}`);
  `android/agent-app/proguard-rules.pro:40`
  `kotlinx.serialization.KSerializer`; `router-android/router.go:1068`
  ровно одна схема `http://`/`https://` + тест
  `http://https://127.0.0.1:8090`.
- [ ] 2.5 Сверка 2 расхождений трекера: `aragent-cli/src/main.rs`
  `first_user_text` реально ограничен по длине (иначе ограничить как
  в `store/journal.rs` + тест); `chat_status_context` в
  `core/chat-ui` vs `agent-app` строковых ресурсах (унифицировать
  `%1$s`, если ещё `%1$d%%`).

## Блок 3 — тест-долг

- [ ] 3.1 Выделенный тест `foreground`-гейта overflow-проб
  (`AgentChatViewModel`): при `foreground == false`
  `canResyncOverflowNow` = false и фоновые пробы не уходят в runtime.
- [ ] 3.2 `badgeAnchorTurnId`: чистая
  `internal fun resolveBadgeAnchorTurnId(...)` в `AgentChatScreen.kt`
  + unit-тест (валидный anchor, устаревший/выпавший → fallback на
  последний `TurnFooter`, пустой список).
- [ ] 3.3 Баннер `confirmHookTrust`: при `running == true` не гасится;
  при `idle` + ошибке `openSessionInternal` остаётся; при `idle` +
  успешном `open` снимается.

## Верификация

- Локально: `rustfmt --edition 2024 --check`, `ktlint --editorconfig
  .editorconfig`, detekt jar с baseline, `gofmt`, `gen-protocol-dto
  --check`, `enumerate-contracts --check`, `check-docs.py`,
  `git diff --check`.
- CI: `workflow_dispatch` Android APK, все 21 джоба зелёные.
- По завершении обновить этот файл и старый
  `att44-stabilization-plan-2027-01-01.md`, вывести сводку по пунктам.
