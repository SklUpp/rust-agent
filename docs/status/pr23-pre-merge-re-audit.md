---
title: "PR 2.3 pre-merge re-audit (2026-12-27)"
kind: status
status: historical
date: 2026-12-27
updated: 2026-12-27
domain: cross-platform
---

# Re-audit (read-only, два прохода: карта → сверка якорей)

> **Historical snapshot (2026-12-27, pre-PR 2.3 merge, HEAD `7247eb86`).**
> Это снимок входного аудита, не активная инструкция. Errata после
> реализации: (a) D1 финализирован как OMP-compatible
> `xxh32(normalize, 0) & 0xFFFF` (BOM stripped before hash;
> `xxhash-rust` уже в workspace) — см. `edit-modes-design.md` §6/§8;
> (b) `«Fast slot» = MAX_CONCURRENT_READ_ONLY_TOOLS=4` ниже — ошибка:
> `fast` model slot и read-only concurrency — разные вещи, `fast` слот
> остаётся пунктом PR 2.4; (c) `router-android/.cpa-src/internal/registry/model_registry.go`
> существует (gitignored checkout) — реальный якорь для `convertModelToMap("openai")`;
> (d) PR 2.3 engine landed локально в `bd3870a9`, follow-up xxh32 +
> original-mode rollback restore landed в `d444a7206f` (плюс UI-тест
> `c9a759b8c5` и terminal-newline fix `fc3235fdbd`); review/push pending.

Подтверждение: Pass 1 — codegraph-карта всех пяти областей; Pass 2 — прямые `read`/`grep` по каждому якорю ниже. Тяжёлых сборок не запускал, файлов не менял.

## 1. HookPipeline vs parallel batches — **TRUE** (с уточнением)

**Механизм.** `crates/aragent-engine/src/hooks.rs:260-262`: `has_tool_hooks()` = `!mutators.is_empty() || !gates.is_empty()` (observers и stream_rules **не** считаются). `crates/aragent-engine/src/engine.rs:1870-1875`: `read_only_call_is_concurrent_eligible` начинается с `!self.hooks.has_tool_hooks() && …`. `crates/aragent-engine/src/turn_loop.rs:683-690`: run-расширение требует eligibility на каждый вызов; run из одного или неeligible → последовательный `execute_call`. Тест-фиксация: `engine.rs:9732-9735` («tool hooks must disable the hookless concurrent path»).

Текущий sequential-путь (`engine.rs:1751-1762,1788-1794`): L1-mutators → L2-gates внутри `hooks.before_tool_call` (`hooks.rs:294-315`) → `prepare_depth0_call` → Policy. После исполнения: `append_tool_result` (`engine.rs:1701,1709`) делает L1 `after_tool_call` → L0 `on_tool_result` → journal `ToolResult`.

Параллельный путь сейчас хуки **обходит полностью**: `execute_read_only_run_concurrent` (`engine.rs:~1887-1955`) резолвит тул по имени из реестра и зовёт `tool.execute(ctx, args)` напрямую — ни mutator, ни gate, ни `prepare_call`, ни Policy (eligibility пре-флайт их заменяет).

**Точный шов PR 2.4 (не редактировать сейчас):**
- `hooks.rs`: расщепить `before_tool_call` на `run_before_mutators(args)` и `run_gates(args) -> HookDecision`, порядок сохранить.
- `engine.rs:1870`: убрать `!has_tool_hooks()` из eligibility, но вынести в хелпер «prepare+policy» (object-check → `prepare_depth0_call` → `Policy==Allow`).
- `turn_loop.rs:670-725`: перед JoinSet — последовательный проход по run: L1-before (клон args) → `prepare_call` → L2-gate → Policy; собирать `Vec<(ToolCall, ValidatedCall)>`.
- `engine.rs:execute_read_only_run_concurrent`: принимать `ValidatedCall`, исполнять `prepared.execute(&ctx)` параллельно (I/O), результаты индексировать позицией.
- После JoinSet, в исходном порядке: существующий `append_tool_result` (`engine.rs:1701` after → `1709` on_tool_result → journal) — уже делает L1-after+L0 в правильном порядке; concurrent-цикл `turn_loop.rs:~708-720` его уже вызывает, менять не надо.
- Тесты: расширить `hook_pipeline_mutates_blocks_and_observes_tool_calls` (`engine.rs:9718`): параллельный run из 2 read-only с mutator+gate+observer — мутированные args доехали, gate-Block не исполнил, observer получил оба результата в call-order; stream_rules-only pipeline по-прежнему параллелен.

## 2. ValidatedCall parse-once — **PARTIALLY TRUE / OPEN**

`ports.rs:1052-1058`: `ValidatedCall { tool, name, arguments: Value, limits, concurrency }` — сырого JSON-текста нет, но и типизированного парса нет. `ports.rs:1030-1034,1091`: `execute(ctx, args: Value)`, `self.arguments.clone()`. `tools/mod.rs:81-94`: `prepare_call` валидирует один раз (`tool.validate`) — это закрыто.

Дубли семантического парса validate→execute (каждый тул заново экстрактит из `Value`):
- `write.rs:46-54` validate vs `:66-67` execute (`required_*` повторно). Плюс `serde_json::from_str(content)` в `:91` — это парс вложенного `xd://` JSON-в-строке, не дубль внешнего.
- `edit.rs:143-144` `parse_entries` vs `:158` повторный `parse_entries` (полный, с копиями).
- `apply_patch.rs:479-487` `parse_patch` vs `:499,503` повтор.
- `bash.rs:64-74` validate vs `:88,93-102` повторные `required/optional/pty-check`.
- Тот же паттерн: `read.rs:361/375`, `ast_edit.rs:113-114/154-155`, `ask.rs:93/107`.

Вердикт: JSON-текст парсится один раз (args уже `Value`), но **parse-once в типизированном смысле не закрыт** — фиксировать как open: нужен `ValidatedCall { parsed: Arc<dyn Any> }` либо `Tool::prepare -> PreparedArgs`. Риск сейчас — drift между validate/execute, не TOCTOU.

## 3. PR 2.3 seams — tag, snapshot, schema

**Read сегодня header не отдаёт**: в `tools/read.rs` совпадений `snapshot/tag/header` нет (Pass 2 grep — пусто); `docs/status/edit-modes-design.md:46` это подтверждает. Android-потребитель готов: `ToolPresentation.kt:3153` `READ_SNAPSHOT_HEADER_REGEX = ^\[([^#\]]+)#([^\]]+)\]\s*$`, strip в `:3158-3168` (только если path совпал с hint), call-site `:805`, fallback-путь в `readBodyLineOf:3191`.

**Единственный требуемый алгоритм тега** (legacy `crates/pi-agent/src/tools/hashline/hash.rs:14-31` + `snapshot.rs:325-328`):
```
normalize = per-line trim_end([' ','\t','\r']) по split('\n')
tag = format!("{:04X}", xxh32(normalize(text), 0) & 0xFFFF)
header = "[{display_path}#{tag}]"
```
⚠️ Расхождение документа: `edit-modes-design.md:247` пишет «strip BOM» в normalize, но legacy `normalize_hash_text` BOM **не** стрипит (`strip_bom` — отдельная функция). В PR 2.3 зафиксировать одно: BOM стрипится до snapshot-стора, в хеш не входит (или входит) — с тест-векторами CRLF / trailing spaces / trailing newline / BOM. D1 (`design.md:315`, xxh32 vs FNV) всё ещё открыт — требовать xxh32.

**Schema/policy конфликты**: `Tool::schema()` статичен (`ports.rs:1036-1037`), а `additionalProperties:false` у `edit` (`edit.rs:117-141`), `write` (`write.rs:30-39`), `apply_patch` (`apply_patch.rs:445-455`, только `{patch}`) блокируют hashline-`{input}` без смены схемы. Policy args не смотрит вовсе: `policy.rs:121-126` `evaluate(tool, _args)` — переключение режима по policy невозможно, только по имени тула.

**`stripHashlinePrefixes`**: в коде движка **отсутствует** (grep по `crates/` — пусто), есть только в планах (`docs/status/unified-continuation-plan.md:89,242`, `pr15-pr23-implementation-summary.md:365,447`). Требуемый шов по плану — WriteTool/EditEngine ingress (`tools/write.rs` execute ~`:66-68`): стрип префиксов `N|`/`N:` с каждой строки до записи. В PR 2.3 это чекбокс, а не факт.

## 4. Rollback edge cases — транзакций нет нигде, всё «applied stay»

- `edit` batch (`edit.rs:209-300`): стоп на первой ошибке, применённые остаются, `appliedCount/failedIndex` в details; cancel проверяется только между записями (`index>0`).
- `apply_patch` (`apply_patch.rs:489-590`): break на первой ошибке, сообщение «Files 1-N already applied… NOT applied». `apply_op:339-415`: **Move = write dest → remove source** — падение между ними = обе копии существуют, отката нет; Update-TooLarge отказывается до write (`:380-386`).
- `ast_edit` resolve (`ast_edit.rs:298-420`): cancel между файлами → `Err(cancelled)`, staged не тронут, применённые «read as stale on retry; applies are never transactions» (`:323-328`); per-file hash re-verify, failed остаются staged.
- `crates/aragent-android/src/atomic_write.rs`: инварианты `:1-21`; `CommitGate::rename` под локом `:117-127`; `AbortGuard` drop армит гейт `:144-152`; temp-cleanup `TempFileGuard :159-175`; последовательность `:259-292` — chunk-loop с cancel-check → `sync_all` → `apply_mode` (после sync, до rename) → rename → `guard.disarm()` → dir-sync (`BestEffort` игнор / `Required` ошибка **после** commit).

**Acceptance для ревьюера PR 2.3:** (1) cancel до первой операции → ни байта не тронуто, temp-` .aragent-*.tmp` нет; (2) cancel между операциями → applied/NOT-applied честно в details, без заявлений об откате; (3) cancel во время chunk-write → target байт-идентичен, litter отсутствует; (4) cancel racing rename → ровно один исход через `CommitGate`; (5) move-failure после dest-write → дубль детектируется и репортится; (6) mode существующего файла сохранён (тест `atomic_write.rs:~318`, 0o664); (7) `DirSync::Required` post-commit ошибка ≠ «не записалось».

## 5. Process/hygiene

- **Дерево**: HEAD `7247eb8`, main 0/0 с origin; unstaged `M docs/README.md`; untracked `docs/status/pr15-pr23-implementation-summary.md` (Pass 2, `git://status`).
- **`enumerate-contracts.py`**: scope узкий — только **первый** `match method` в `engine.rs` (`:63-65,105-117`, regex string-arm'ов) + `default_registry` (`tools/mod.rs`). **Аргументы протокольных методов не перечисляются** — дрейф аргументов скрипт не видит.
- **`compaction.rs` уже есть**: threshold 85%/keep 20k (`:14-20`), `find_compaction_cut:48-59` — границы только User (fallback Assistant), `MessageRole::Tool` границей быть не может (cut-guard через walk, не явный assert); окно: last_context → known windows → 128k (`:124-140`), keep_recent ≤ window/4 (`:149-152`); single-flight — ручной `bool` (`:250-263`, комментарий про Send `:247-251`), **не RAII**; cooldown 60s (`:306,318`).
- **`retry_sleep` уже есть**: `turn_loop.rs:28-36` (500ms сдвиг, cap экспоненты 4, `max(retry_after)`, cap 60s), floor из `error.retry_after_ms` (`domain.rs:66-77`), использование `:418-452`, тест `:759`. «Fast slot» = `MAX_CONCURRENT_READ_ONLY_TOOLS=4` (`engine.rs:136`). PR 2.4 не должен дублировать ни то, ни другое.
- **`with_guest_mount`**: определение `paths.rs:117-121`; продакшн-вызывающих **ноль** — только тесты `paths.rs:376-378,772,781,853`; все прод-сайты зовут `ContainedRoot::new` (`file_search.rs:90`, `shell.rs:48`, `workspace.rs:63`, `workspace_manager.rs:97`). Шов мёртв до Wave 4.
- **WalkerFileSearch leak — частично**: нормальные пути релятивны (`display_rel`, `file_search.rs:113-119`), но fallback `unwrap_or(absolute)` и walk-error `path.display()` (`:192-194`) отдают абсолютный host-путь в ошибку модели/UI.
- **router-android**: файла `model_registry.go` **нет**. Метаданные — CPA-патч `0006-models-metadata-passthrough.patch`: пробрасывает lowercase-ключи `reasoning,input,input_modalities,modalities,cost,pricing,capabilities` + display/context-поля (`:40-44`). В `router.go` совпадений `modalit/thinking` нет → PascalCase `SupportedInputModalities`/`Thinking` из upstream-реестра патч **не** покрывает (если реестр отдаёт их не map-ключами). Gap подтверждён частично.
- **CI flaky**: `task_process_kill::sigkill_after_admission_abandons_once_and_does_not_reexecute` — `crates/aragent/tests/task_process_kill.rs:338` (attempt-2 success, `docs/archive/consolidated-audit-and-research.md:137-138`). `daemon_broker_smoke` — **теста с таким именем в дереве нет** (grep по `pi-agent/tests` пуст; брокер-тесты называются `broker_owned_*`, `process_contracts.rs:434,449,468,514`) — якорь только в доках (`unified-continuation-plan.md:402-403`).

## Расхождения с прошлым отчётом
1. «Parse-once закрыт» — завышено (см. п.2).
2. «adjustment stripHashlinePrefixes» как факт — нет, только план.
3. BOM в normalize по design.md:247 ≠ legacy hash.rs.
4. `daemon_broker_smoke` не имеет кодового якоря в текущем дереве.
5. Уточнение п.1: параллель ломают только mutator/gate, а не «any hook» вообще.

## Требуемые правки доков/планов
- **PR 2.3 checklist**: единый tag-алгоритм + BOM-решение + тест-векторы; stripHashlinePrefixes в WriteTool/EditEngine; schema-конфликт `{input}` vs `additionalProperties:false` (edit/write/apply_patch); rollback-панель из п.4 как acceptance.
- **PR 2.4**: шов из п.1 (расщепление `before_tool_call`, ValidatedCall в параллель); не дублировать `retry_sleep`/compaction/fast-slot из п.5; RAII-guard для `compaction_in_flight` — с учётом Send-причины ручного bool (`compaction.rs:247-251`).
- **PR 2.5 / Wave 4 radar**: `with_guest_mount` без продакшн-вызывающих; walker host-path leak в error-ветках; router `SupportedInputModalities`/`Thinking`; старый якорь `daemon_broker_smoke` заменён на `process_contracts::broker_owned_*` / `task_process_kill`.
- **Post-Wave-2 audit**: typed parse-once для ValidatedCall (п.2) как отдельный пункт, а не закрытый.