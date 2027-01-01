---
title: "ATT-44: план стабилизации кодовой базы (HEAD >= 95161b5c)"
kind: status
status: active
date: 2027-01-01
updated: 2027-01-01
domain: cross-platform
---

# ATT-44 — план стабилизации кодовой базы

Отдельный план вне `PLAN.md`. Источник: промпт-план владельца
(ATT-44, 2027-01-01). База: HEAD `>= 95161b5c` (старт работ —
`b95c0e0b`, CI success `53011441312`).

## Адаптация исполнения под контракт репозитория

- Verify-before-edit: пункт отмечается `Already Fixed`, если дефект
  на текущем HEAD отсутствует (Batch 0 это проверяет до правок).
- Гейты батчей: тяжёлые `cargo test`/`gradlew` на Termux запрещены
  `AGENTS.md`; локально — rustfmt/ktlint/detekt/gen-dto/contracts/
  check-docs/diff-check, а cargo/gradle-доказательство — CI после
  пуша батча. Батч зелёный только при зелёном CI.
- Регрессионные тесты пишутся в том же коммите, что и фикс P0/P1.
- DTO/протокол: паритет `protocol.rs` ↔ `ProtocolDtos.kt` через
  `scripts/gen-protocol-dto.py --check`; R8 keep при новых полях.
- Никаких секретов в логах (только тип исключения и метаданные).

## Трекер батчей

| Батч | Скоуп | Статус |
|---|---|---|
| 0 | Pre-flight аудит 8 зон (только чтение) | done 2027-01-01 |
| 1 | Rust P0: skills symlink, config patch completeness, binary patch cap, SSE cap, hashline checked_sub, hooks payload/trust, router-port SSRF | done (CI 53072811518) |
| 2 | Android P0: UTF-8 CoderResult, rememberSaveable, clearLogs path, R8 DTO keeps, WebView hardening | done (CI 53072811518) |
| 3 | Rust P1: CI pi-shell, shadow walk/mutate/gitignore, artifacts next_id, web_search entities, engine batch/folds, deny matcher, memory_store, eval_kernel RAII | done (CI 53072811518) |
| 4 | Android P1: cancelled Ask, FAB dock, image previews, customThinkingLevel SoT, hook_warnings проводка, гонки, AragentIcons | done (CI 53072811518) |
| 5 | P2: perf/resources/diag/полировка | done (финальный CI после фикс-коммитов) |

## Жёсткие границы (не делать)

1. Не переключать `SubagentSemaphorePolicy` Queue → Reject.
2. Не снимать `MAX_FIND_SCAN_FILES = 64` — только предупреждение.
3. Не добавлять plaintext `api_key` для embeddings в config.toml.
4. Не писать `.gitignore`-парсер с нуля при наличии `ignore` /
   `gix-ignore` в `Cargo.lock`.
5. Не пересобирать `SqliteMemoryPort` на каждый `session.open`.
6. Не локализовать массово внутренние/диагностические строки.
7. Не переписывать протокол Go-роутера ради verbose-переключателя
   без готового runtime-API.

## Батч 0 — чеклист зон

| # | Зона | Статус | Файл:строки | Действие |
|---|---|---|---|---|
| 0.1 | Фон: diag-watchdog removeCallbacks на onStop; overflow-пробы при !foreground | BUG×2 | `ProcessDiagnostics.kt:245-286` (ticker без removeCallbacks); `AgentChatViewModel.kt:3099-3445` (overflow-ветки без foreground-гейта) | watchdog → Батч 5.5; foreground-гейт проб → Батч 4.6. VM drain OK, freeze-gap OK |
| 0.2 | rememberSaveable String/List/DTO в agent-app и chat-ui | BUG×1 | `ChatToolCards.kt:1353` writeFullContent String? без капа | → Батч 2.2 (Boolean + presentation); прочие saveable — только id/bool/query, OK |
| 0.3 | SSRF: диапазоны OK (все приватные + CGNAT + mapped целиком, `web_fetch.rs:86-177`), redirect re-check OK, rebinding pin OK; порт роутера при allow_local не исключён | BUG×1 | `web_fetch.rs:313-326` (IP-литерал при allow_local пропускается; блокируется только имя localhost) | → Батч 1.7: блок loopback-порта роутера независимо от allow_local |
| 0.4 | Go router: bind 127.0.0.1 OK, per-boot CSPRNG cookie OK, WebView file/content access OK; серверных Host/Origin проверок нет; allowUniversalAccessFromFileURLs не выставлен явно | BUG×2 low | `router.go:1044-1110` (нет middleware); `RouterScreen.kt:984-995` (нет явного false) | Host/Origin middleware → Батч 5; явный false → Батч 2.4 |
| 0.5 | Хуки: enumeration только `.aragent/hooks/` (`hooks.rs:1010-1051` engine), хэш не покрывает внешние скрипты (`hooks.rs:124-139` android), protected_paths без внешних путей (`config.rs:84-89`) | BUG | цепочка: trust не сбрасывается при правке `scripts/check.sh`, исполнение под старым trust (`hooks.rs:1466-1479`) | → Батч 1.6: расширить enumeration на workspace-relative скрипт-токены (хэш покрывает) |
| 0.6 | FGS specialUse OK (targetSdk 28), смерть :server OK без DeathRecipient, reconnect-цикла нет; PDEATHSIG отсутствует в eval_kernel и pi-shell; R8: JNI keeps OK, kotlinx.serialization keeps нет (латентно только release) | BUG×3 | `kernel.rs:191-199`; `brush-core commands.rs`/`pi-sys process.rs:56-73`; `proguard-rules.pro:15,20` | PDEATHSIG eval → Батч 3.8, pi-shell → Батч 3.9; R8 DTO keeps → Батч 2.4 |
| 0.7 | busy_timeout 5s на обоих Connection::open OK; GC: mark+sweep под OpLock с grace, forced при delete OK | OK | `memory_store.rs:358-359,387-389`; `shadow.rs:304-348` | Уже исправлено — работ нет (pragma-порядок open_at остаётся в 3.7) |
| 0.8 | HelpOutline в вьюпорте OK (точка 0.01 намеренна, Round cap); Language возврат кривой ctrl1=(7.5,25.5) вне вьюпорта, знак dy неверен | BUG×1 | `AragentIcons.kt:805-820` (:816-817) | → Батч 4.7 как запланировано |

## Батч 1 — Rust P0

- [x] 1.1 `skills.rs scan_root`: symlink_metadata до canonicalize,
  шаги цикла не рокируются (dev,ino)/canonical-dirs; тест на петлю.
- [x] 1.2 `config_store.rs`+`bridge.rs`: секции embeddings/hooks в
  patch_to_toml (источник — CONFIG_META); 4 shake/413 ключа в
  patch_keys/patch_table/effective_to_json; отклонять
  permissions_failure до записи; set_raw с актуальным workspace
  trusted без сброса AddOnly; round-trip тест всех ключей.
- [x] 1.3 `patch.rs decode_binary_block`: cap до аллокации; тест.
- [x] 1.4 `framing.rs push_event_data`: cap в обычном SSE-режиме; тест.
- [x] 1.5 `recovery.rs validate_duplicate_context`: checked_sub; тест.
- [x] 1.6 hooks payload вне workspace (cacheDir, O_EXCL, 0600, RAII
  cleanup), изолированный exec без persistent shell с сохранением
  env/timeouts/cancel, on_error=block при ошибке записи,
  read_whole/TooLarge для hooks.json и скриптов, read_trust под lock,
  trust-хэш покрывает локальные скрипты; тесты.
- [x] 1.7 (Batch 0.3) web_fetch: блокировать loopback-порт Go-роутера
  независимо от `web.fetch_allow_local` (порт пробрасывается в
  fetcher из bridge); тест на `127.0.0.1:<router-port>`.

## Батч 2 — Android P0

- [x] 2.1 `validateStagedTextFile`/`isTextLikeBytes`: CoderResult
  проверки, pending только неполный хвост ≤3B; тесты UTF-8 split,
  битый 0xFF 0xFE, не-UTF8 без NUL.
- [x] 2.2 `writeFullContent` → Boolean showWriteFull + прочие
  находки Batch 0 по rememberSaveable.
- [x] 2.3 `DiagnosticsExporter.clearLogs`: filesDir/router/logs;
  тест паритета с DiagnosticsZipWriter.
- [x] 2.4 (Batch 0.4/0.6) R8: стандартные keep для
  kotlinx.serialization (`@Serializable` Companion/KSerializer);
  WebView: явные `allowUniversalAccessFromFileURLs=false` +
  `allowFileAccessFromFileURLs=false`.

## Батч 3 — Rust P1

- [x] 3.1 CI: `-p pi-shell` в rust-host-tests.
- [x] 3.2 shadow walk pruning по is_ignored для директорий; mutate
  delete_checkpoints без агрессивного .lock-удаления (или по
  возрасту под lock); gitignore-матчер (ignore/gix-ignore из
  Cargo.lock если есть); set_config_file атомарно; checkout_tree
  reject_checkout_symlink_ancestors при удалении; тесты.
- [x] 3.3 artifacts: персистентный next_id (.next_id, не эвиктится,
  только dispose_session); unpin validate_artifact_id (ASCII
  digits, "+1" reject); put_reserved без thread+sleep, cancel в
  цикле 64KiB; тесты.
- [x] 3.4 web_search decode_html_entities без `;` — дублирование; тесты.
- [x] 3.5 engine: wrap-up refund с жёстким лимитом повторов;
  run_tool_batch cancelled Shared slot_executed=false;
  execute_read_only_run_concurrent свои call_id/progress;
  run_turn без shadow-чекпоинтов для subagent-сессий;
  supervise_subagent dispose git/eval_kernel;
  folds: ContextCompacted не перезаписывает turns.last.model,
  TtsrInjection не проецируется в UI-user (history не трогать).
- [x] 3.6 policy deny_command_matches: `=` не резать; простые
  команды по `; && || | \n`; `dd of=` = имя команды + аргумент
  с префиксом of=; `of=/dev/` один токен-префикс; тесты.
- [x] 3.7 memory_store: RRF порог шума + NaN-проверка нормы;
  backfill батч ≤16/бюджет 2–3с/cancel; memory_edit(Update)
  валидация importance до записи + одна транзакция + embedding
  пересчёт; reflect гибрид/лимит/приоритет query; open_at pragma
  auto_vacuum read-before-update + VACUUM с SQLITE_FULL-обработкой.
- [x] 3.8 eval_kernel: AbortOnDrop RAII для spawn_escalation;
  _pool_map max_workers cap.
- [x] 3.9 (Batch 0.6) pi-sys: PDEATHSIG(SIGKILL) в pre_exec для
  не-detached дочерних процессов (detach_reparent — без изменений).

## Батч 4 — Android P1

- [x] 4.1 Cancelled turn чистит ask/pendingAsks.
- [x] 4.2 Todo/баннеры из overlay в нижний док Column; FAB в Box
  LazyColumn; высота дока ограничена.
- [x] 4.3 Превью >128KiB: dataBase64 из liveAttachments +
  decodeStagedThumbnail fallback.
- [x] 4.4 customThinkingLevel: config SoT (patch при nonNull);
  ModelPickerRow ветка else получает thinking-параметры.
- [x] 4.5 hook_warnings/hook_pending_next_session: DTO → state →
  компактный баннер с действиями.
- [x] 4.6 Гонки: ContextMasked чистит configPending.atCompaction;
  badgeAnchorTurnId lastOrNull; recoverGatesOnForeground только
  при подтверждённом idle+sync; sessionId-гарды в send/cancel;
  rewindFromMessage не сбрасывает running при ранней ошибке;
  без var-мутаций в _state.update; withSelectedModel при open;
  selectPermissionMode сериализация + fail-closed без yolo;
  удаление осиротевших stagedPath при drop/trim;
  (Batch 0.1) overflow-пробы/resync в poll-цикле гейтить по
  `foreground` (фон: только pollWake + существующий recover).
- [x] 4.7 AragentIcons Language dy1 +4.5 → −4.5 (если Batch 0
  подтвердит); HelpOutline по Batch 0.

## Батч 5 — P2

- [x] 5.1 BlobStore evict только при переполнении бюджета.
- [x] 5.2 TurnDigest без синхронного парсинга >64KiB на Main;
  previewGrepTrailer в GrepGroupsView + grepTrailer в FullView.
- [x] 5.3 ToolContainer: percent==null не рисовать как 0.
- [x] 5.4 AgentService DiagLog.flush перед killProcess; AIDL
  setVerboseUntil (без переписывания протокола роутера).
- [x] 5.5 knownToolCalls бюджет args; startup-GC staged_attachments;
  RouterCredentials ошибка Keystore в DiagLog + проброс в UI;
  clearOpenCodeKey рестартит :router; RouterScreenLog → DiagLog;
  watchdog-фикс Batch 0.
- [x] 5.6 Точечные: log.rs reopen с бэкоффом; turn_loop не ретраить
  exact_cycle после emitted; workspace read_ranges без хвоста до
  EOF; pi-vcs cli stdin конкурентно в select!; cli first_user_text
  cap; web_fetch host:port паритет с internal_url; find.rs
  предупреждение при cap 64; ApplyScope web.*/embeddings.*
  согласование; engine.rs комментарий Queue; удалить
  runner_qjs.js если не подключён; MarkdownParser 4-backtick/~~~;
  (Batch 0.4) Go router: Host/Origin middleware (whitelist
  `127.0.0.1:port`/`localhost:port`, Origin-проверка на не-GET);
  UI-мелочи (TableBlock кнопка, AskCard offsets, ctx-ресурс
  унификация, диалог 85%, isRustLifetime).

## Финальный отчёт

Таблица: Батч | Пункт | Статус (Fixed / Already Fixed / Deferred +
причина) | Изменённые файлы | Регрессионный тест.

## Результаты исполнения (2027-01-01)

- Коммиты: 49f374c8 (план+Батч 0), 6411a343 (Батч 1+1.7),
  87bdd4ac/7aa1a2f2/f392766e (Батч 2), 0fa9264c/c3358ef1/059502a1/
  5045ddb7/b47b1a31/f0027568/be7e8754/9dd03ec9/da6531ac/0b4db406/
  2d3baa9e (Батч 3+5), db7314ac/5eb7be89 (Батч 4 UI/security),
  fe91de63/4744fed7/89ebaeec/af27c04f/dfb4d78f (Батч 4 VM+5
  Kotlin), cdb21007/5c579482 (detekt-рефакторы), 79b13edd (auto_vacuum
  before WAL), 974b39b8 (verbose bridge, tool-args budget, compaction
  confirm), фикс-коммиты ревью (sudo -n, brush PDEATHSIG default path,
  restart badge, grep trailer, digest ledger, watchdogActive,
  ProviderException catch, read_ranges tail, exact_cycle gate).
- Ревью: per-agent ревью всех агентов + ReviewAtt44WholeBlock /
  ReviewAtt44B4Vm / ReviewAtt44B5Kotlin; все находки P1/P2 закрыты.
- Deferred: Go router runtime verbose API отсутствует (hard boundary
  #7) — verbose применяется к :server, в UI-подсказке отдельная
  пометка не добавлялась; `restart_keys` теперь рендерится бейджем.
- Гейты: локально rustfmt/ktlint/detekt(exit 0)/gofmt/gen-dto/
  contracts/check-docs/diff-check; cargo test/gradle — CI.
