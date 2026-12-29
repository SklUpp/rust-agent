---
title: "Behavioral coherence / prompt ergonomics / functional UX audit (2026-12-29)"
kind: status
status: historical
date: 2026-12-29
updated: 2026-12-29
domain: cross-platform
---

# Поведенческая связность, промпт-эргономика и функциональный UX

Read-only аудит (2 scout-а: A — runtime-механика, B — UI/UX) по
`~/tmp/omp2-src`, `~/tmp/omp2-blyzer`, `~/omp-ts-latest` со стыковкой в
`~/rust-agent` HEAD `532f82c4`. Verbatim (архив): `docs/archive/scout-behavior-a.md`,
`docs/archive/scout-behavior-b.md`. Дубли с reuse-аудитом не повторяются.

## 1. Архитектура промпта и удержание KV-кэша

**Band/slot модель (Rust-доноры):** классы `Frozen(0)→Stable(1)→Dynamic(2)→
Volatile(3)` упорядочивают префикс провайдера (`omp2-src/crates/agent/src/prompt/slots.rs:30-38,261`);
каталог слотов фиксирован `Conventions=0…Delivery=14` (`slots.rs:45-47`);
дефолты: Conventions/Role/Runtime/Workflow/Delivery→Frozen,
Tools/Policy/Skills/Rules/Guidance/Workspace→Stable, Memory/Standing→Dynamic,
Recall/Status→Volatile (`slots.rs:397-405`). Сборка `CanonicalPromptSource`:
Frozen=conventions→role→runtime→workflow→delivery; Stable=custom→tool-policy→
Guidance→computer-safety→project→active-repo; Dynamic=memory+standing;
Volatile=recall+status (`prompt/mod.rs:76-111`); per-band `BandHash`
(`mod.rs:112-120`). Детерминизм форсится: двойной рендер, mismatch ⇒
`PromptError::VolatileSource` (`slots.rs:310-320`); порядок `(class, slot,
priority desc, owner)` (blyzer `slots.rs:233-245`).

**Три механизма неизменяемого префикса:**
- **Rust — latched wire roster** (blyzer ADR 0024): «roster never changes
  mid-session, because the tool array sits at the front of every provider's
  cached prefix» (`roster.rs:3-5`); защёлкивается на первом запросе из
  композиции сессии; re-lowering только на границе (смена модели/роута,
  замена host roster); `goal` mount монотонен (`roster.rs:100-115`);
  пост-латч ограничения — dispatch-time `ToolRestrictions`, не wire omission.
- **TS — committed head**: видимый текст рендерится из закоммиченного
  `PromptSurface` снапшота, не живых настроек — «mid-session toggles leave
  the cached prefix byte-stable» (`session-tools.ts:484-486`); смена головы
  только фолдом; сигнатура пересобирается при смене сегментов
  (tool-name order, per-tool name/label/desc/wireName/readsSkillUris,
  MCP instructions/routes, skill mounts, security segment) (`:3495-3525`).
- **rust-agent сегодня**: бандованной сборки НЕТ; `context_build.rs:128-200`
  перечитывает файлы на запрос (config base → SYSTEM.md append → external
  far→near → RULES/AGENTS → CLAUDE/GEMINI, caps держат авторитетный хвост);
  единственный cache-device — date/cwd prepend на КОПИЮ первого user-сообщения
  (`context_build.rs:23-47`). Rollout: ввести Frozen/Stable/Dynamic/Volatile
  сплит уже существующих блоков + latched tool-array (per-actor registry из
  Block 1 — естественный шов: roster = реестр актора, защёлкнутый на open).

**Что инвалидирует префикс:** новый факт/правка файла — Volatile re-project
на след. запрос, Dynamic только на compaction/reset границе; steering —
журналится в `<queues><steering>`, никогда не правит префикс; non-MCP
mount churn — notice-only; смена модели — единственная санкционированная
re-lowering; compaction — bump Dynamic generation + journaled boundary
(`prompt/mod.rs:17-36`).

**Формулировки-паттерны для LLM (дословно ценные):**
- `Matching skill → MUST read skill://<name> before acting.` (`prompts/system/runtime.md:5`)
- Repo identity одной строкой с inline truncated-флагом (`project.md:32`)
- Делегация: «Subagents start blank; each assignment MUST carry all slice
  requirements» (blyzer `tool-policy.md:117`); overlap one-integration-owner (`:101`)
- Subagent skeleton: `# Shared Context` → `# Validation` → `# Runtime / Workspace root:`
  (`subagent/system.md:1-46`); «Incremental yield paths accumulate until a terminal
  yield; never repeat assembled sections» (`:45-46`)
- Spill-объявление: `[full output: artifact://sha256/<hash>; <n> bytes]` (blyzer)
  — rust-agent футер `artifact://<id>:raw:1-N` уже совместим по смыслу
- Loop-breaker: «NEVER call {{tool_name}} with those arguments again this turn…»
  (`recovery/tool-call-loop-redirect.md:5-7`)
- Deferred-тулы модели НЕ объясняются (NOT FOUND в обоих Rust): withheld
  просто отсутствуют в roster; enforcement на диспетче (`dispatch.rs:908-913,1501-1510`)

## 2. State Machines

**Turn + parallel tools + steer/cancel** (blyzer `dispatch.rs`):
- Контракт: read-only конкурентно, мутирующие эксклюзивно; результаты батча
  модели — **в порядке батча**; журналинг per-event по прибытии (`:1759-1765`).
- Steer во время батча: `skip_pending` — не стартовавшие сетлятся
  `Abort::Skipped` с model-facing причиной «pending steering message. Do not
  count this skipped result as completed work… retry if still needed»;
  запущенные steering НЕ отменяет (`:346-347,1857,2444-2465`).
- Tool-scoped abort: только `call_id ∈ reason` прерывается; сиблинги целы;
  во время inference завершённые сиблинги получают neutral placeholder
  (`steering.rs:31-35`).
- Cancel awaiting-approval ⇒ prompt withdrawn, `Skipped{cancelled while awaiting approval}`.
- Превышение blocking limit ⇒ detach в JobBoard (модель получает job ref).
- Safe point перед запросом: steering флашется в контекст ДО отправки
  («model never answers the stale request») (`loop.rs:1473-1485,1542-1544`).
- RA стыковка: аналогичная семантика нужна в scheduler — steer уже есть
  как queue, batch-skip семантики (`Abort::Skipped` reason text) нет.

**Subagent lifecycle:** admission (depth/disabled/concurrency до журналинга,
hooks `subagent_spawn`) → journal-first composition (factory lease, restartable
attach) → handoff `shared_context + task` одним `run_turn` с child RunControl
(deadline + soft budget) → прогресс родителю: Rust — только coarse
`TaskUpdate{id,status}` (incremental text forwarding NOT FOUND в Rust;
есть в TS monitor) → steer/kill ребёнка: собственный CancellationToken
(child cancel не идёт вверх; parent cancel идёт вниз), mailbox steer,
terminate cooperative→grace→force, already-settled сохраняет результат →
settle/salvage: schema-bound без yield ⇒ warning prefix + до 3 reminder turns;
cancelled child изолирован и НЕ мержится; TS salvage богаче: last assistant
text + `[cancelled after N req, M tok — last activity: "…"]` (`executor.ts:3708-3714`) →
учёт вверх: `ChildResult{tokens_in/out}` суммируется в родителя.
Rewind: удаление узла ⇒ terminate; retained remap по durable id, не respawn.

**Hooks lifecycle:** фазы `Precheck→Transform→Review→Approval→Observe`
(`hooks.rs:47-61`); легальность решений по фазам (`is_legal_in`), нелегальное
⇒ terminal Deny. Transform — ровно один проход (`MODIFY_ROUNDS=1`), каждый
патч бампит `derived_ir_revision`, оверрайты в `TransformTrail`; гейт
перечитывает effective args для поздних фаз. RA уже: L1 мутаторы →
пересчёт subjects → policy на финальных args (Block 1E) — порядок совпадает.
Failure: per-subscription `OnFailure::{Defer,Deny}`; таймауты 5s/30s/2s по фазам.
Exit0/exit2 конвенция: **NOT FOUND** ни у одного донора (in-process решения) —
для subprocess-хуков PR 4.4 это новое RA-решение, не порт.
Operator trust: Rust — нет промпта, trust через SourceRef ordering;
pre-approval `RequireApproval` очередь `<queues><prompts>` со скоупами
`Once|Call|Turn|Session|Persist` (`approvals.rs:23-165`); TS hasTrust always true.

**Reconnect/Rewind/Fork/Compaction:** envd — bounded retained history,
`sequence > after_sequence` replay, watermark старше окна ⇒ `ContinuityLost`
fail-closed → клиент переоткрывается со снапшота (`envd/src/mcp/mod.rs:519-559`).
RA-эквивалент: journal seq fold at open + snapshot reload при overflow/resync.
Rewind: prefix replay в свежий DOM + `LifecycleWork{terminate,spawn,retained}`
diff по durable id; host `flush` до проекции, `resync(dom)` после.
Fork: TS `forkBaseline` + trigger в заголовке файла (`session-entries.ts:109-179`);
Rust — тот же chain-prefix механизм что rewind. Compaction: boundary-validated
append, проекция подменяет summary, `CompactionSettled{applied}` гасит percent;
Dynamic generation бамп на границе — префикс меняется ровно один раз, не mid-turn.

## 3. Контракт событий и жизненного цикла настроек

| Plane | События/поля | Durable | Роль в recovery |
|---|---|---|---|
| Kernel→host (Rust) | InferenceStarted, StreamRedirected/Observed, InferenceRetry, Usage, TurnEnded, TextDelta, ThinkingDelta, ToolReady/Update/Settled, ApprovalRequested, CompactionSpeculating/Settled, JobsDelivered, WorkflowActionAnswered (blyzer `events.rs:14-115`) | Нет («journal and DOM remain authoritative») | UI re-derive из DOM; события только wake |
| Env daemon→client | monotonic sequence, bounded retained history, `after_sequence` replay, `ContinuityLost` fail-closed | Ring only | Reopen со снапшота на gap |
| TS AgentSessionEvent | AgentEvent ∪ agent_pause, compaction_*, auto_retry_*, cache_warming_*, model_changed, config_warnings_changed, advisor_*, ttsr_triggered, todo_*, notice, thinking_level_changed, goal_updated, queue_update (только на diff!) | Live | Queue mirrors `getQueuedMessages()` |
| RA AgentEvent | durable seq-bearing: turn.started(no seq), assistant.message, user.message, tool.result, turn.finished, session.compacted, ttsr_injection; ephemeral: deltas, tool.started/update/arguments_delta, approval/ask.requested, session.rewound (не watermark), bridge.overflow | Смешанно | Journal fold at open + snapshot reload |

**Hot vs SessionLatched:** литералы `SessionLatched`/`Hot` — NOT FOUND ни у
кого. Реальные механизмы: TS live-reload (`reloadFromDisk` валидирует ВСЕ слои
до замены любого; watcher keep-last-good, старт сессии не блокируется;
provenance env>runtime>overlay>project>global>default; project null = cleared
→ fallback на global, не конфликт) vs Rust con-слои (engagement>session>class>
inherited>project>archive>default; флаги PROJECT/SESSION/ARCHIVE/MODEL_WRITABLE/
READONLY; roster читает `sv_tools` один раз при латче). Маппинг на RA:
Hot = значения настроек; всё, что кормит Frozen/Stable банды или wire roster —
латчится на fold/open. Ошибки парсинга: non-fatal skip + per-key warning
(`config_warnings_changed` паттерн TS); Global vs Project — precedence, не ошибка.
RA сегодня: `settings.catalog` NOT FOUND; `SessionLimits` — только attachment caps.

## 4. Функциональная карта UI/UX (5 сценариев)

| Экран/блок | Обязательные данные | Состояния | Действия | Адаптация MD3 + Linux |
|---|---|---|---|---|
| Agent Hub roster | status, identity, parent, unread, role→model, task/activity, age (`agent-hub-types.ts:52-71`) | running/idle/parked/aborted; flat/tree | select, filter, toggle tree, open | MD3-список + Flat/Tree segmented; Alt+A на Linux. В RA шва нет (нет subagent events) |
| Hub aggregates | sum tokens/requests/tools/cost/durationKind (`:12-22`), `usage —` без оценок | partial per-row | — | Supporting-text строка; оценки не синтезировать |
| Inspector воркера | current tool+args, last intent, ctx use, lineage, outputPath/patchPath/branch (`:56-78`) | live vs persisted; advisor read-only | scroll, Tab на узком | Mobile: full-screen sheet; Linux: side pane |
| Live transcript + steer | tail транскрипта, status, editor на фокусного агента | running=steer, parked=revive-on-focus | type+send, session-only model/thinking switch, Return | MD3 composer переиспользуется + chip «focused agent» с явным Return |
| Pinned jump list | live агенты, 2-я строка current/last tool + elapsed>5s (`settings.ts:975,994`) | collapsed/full/off | tap → focus (parked оживает) | MD3 чипы над composer, не dock-overlay |
| Salvage card | `[cancelled after N req, M tok — last activity: "…"]` + usage + outputPaths (`executor.ts:3708-3714`) | partial vs complete vs failed | open artifact, revive | MD3 card с Salvaged badge, не success |
| displays[] compact | text/image wire (TS); eval Json/Image/Markdown/Status (SRC `eval.rs:489-527`); table/diff — renderer projections (NOT FOUND как wire enum) | inline vs expanded (global Ctrl+O toggle, стартует folded) | expand, tap artifact | Mobile: collapsed card + Expand; Linux Ctrl+O. RA wire: принять SRC 5-variant enum |
| Artifact viewer | blob ref/path, mime, description (`eval.rs:509-519`) | thumbnail vs fullscreen shell (`fullscreen.tsx:63-76`) | open, share/export | MD3 full-screen dialog; dedicated viewer в TS NOT FOUND — net-new |
| Approval dock | `Allow tool:` + Origin(MCP) + Reason + details; bash Command + per-segment ✓/? rows; write Path/Content; ast-edit Pattern/Replacement/Paths (`approval.ts:766-778`, `bash.ts:1055-1079`, `write.ts:405-408`) | queued, 0.5s anti-fat-finger guard, session grant только для mode-raised | Approve / Approve-for-session / Deny; Ctrl+Enter once, Esc deny | Mobile: bottom sheet; Linux: dock над composer. Diff для single edit NOT FOUND upstream — RA добавляет before/after как обязательное поле |
| Ask form | named fields, options+custom, timeout (`ask.ts:581-692`) | serialized single surface; steer закрывает с partial answers; timeout+required-empty ⇒ error | answer, queue-msg, abort | MD3 form sheet. Ask и Approval — разные лейны, два модала не рендерить |
| Workspace trust | path, gated inputs, changed flag, subtree pin (`chat_trust.rs:18-37`); digest binding Exact/Pin/DigestChanged (`workspace_trust.rs:464-529`) | Untrusted/DigestChanged/PinUnderSubtree/Denied/Trusted | trust once / pin subtree / deny | Pre-launch gate на workspace (не per-tool); TS per-edit hash prompt NOT FOUND |
| Sessions picker | recency, family grouping, fork-trigger, current marker (`session-families.ts:133-140`) | folded family vs graph lanes | resume, unfold, search | Mobile: expandable rows (graph→indented lanes); Linux commit-graph |
| Rewind/fork/edit/retry | entry id, branch position, trigger (`selector-controller.ts:1970-1999`); fork копирует артефакты | streaming⇒abort-first; off-branch ⇒ refusal | rewind, edit-in-editor, retry, fork | MD3 action sheet по long-press. **Warning про git-checkpoint vs необратимые bash-эффекты: NOT FOUND ни у кого — net-new RA** |
| Settings catalog | path/type/default/tab+group/label/warning?/secret?/provenance; env-note (`settings-defs.ts:32-98`) | Global/Project; hidden-by-condition; set чистит session override | edit scope, unset-to-default | MD3 grouped list + scope segmented + overridden badge из provenance. Флаг needs-new-session NOT FOUND upstream — RA добавляет `effectiveIn: live\|new-session\|restart` |

**Группировка ленты (сравнение):** OMP — per-type группы (read-group закрывается
концом фазы, settle по завершении всех чтений, replay реконструирует closed),
один глобальный expand-all toggle, per-group persisted expansion и таймеров нет.
RA сегодня (код): turn-split по user messages, maximal consecutive runs
(thinking прозрачен, assistant text рвёт), только runs ≥2 → digest с header-row,
single tool = standalone карточка, expansion `rememberSaveable` per session,
todo coalescing держит first id чтобы expanded не схлопнулась.
**10 с / +2 с в коде RA — NOT FOUND** (нереализованная спека владельца, не поведение).
Scroll-компенсация при вставке header выше вьюпорта — также NOT FOUND.

## 5. Рекомендации для rust-agent

**Перенять дословно по поведению:**
- Band/slot модель Frozen→Stable→Dynamic→Volatile + double-render determinism
  check + per-band hash (механика; слоты адаптировать под RA блоки).
- Latched roster: per-actor registry (Block 1C уже даёт шов) защёлкивается на
  open сессии; изменения — только dispatch restrictions + notice, re-lowering
  только на смене модели. Это же закрывает KV-стабильность tool-array.
- Steer batch-skip семантику с model-facing reason text (не считать skipped
  верификацией) + safe-point flush steering перед запросом.
- Subagent: journal-first composition, child CancellationToken (down-only),
  salvage format `[cancelled after N req, M tok — last activity]`, usage-first
  envelope (Block1 аудит), admission до журналинга.
- ContinuityLost fail-closed: gap ⇒ discard delta, reload snapshot (у RA уже
  snapshot-resync путь есть — формализовать как контракт, не stitching).
- Approval UX: per-segment ✓/? для батчей, Origin для MCP, 0.5s guard,
  session-grant только для mode-raised; Ask сериализация одной формы.
- Settings: validate-all-then-swap reload + keep-last-good watcher семантика;
  provenance per key как источник overridden-badge.

**Отказаться / не тащить:**
- TS committed-head machinery целиком (5097-LOC settings + effect graph) —
  достаточно RA band-split + латч на open.
- Per-group timer-группировку не изобретать из OMP (её там нет) — 10с/+2с
  остаётся RA-спецификацией для отдельной реализации со scroll-компенсацией.
- TS fullscreen shell как зависимость дизайна artifact viewer — у RA свой
  MD3 диалог; dedicated viewer нет ни у кого.
- Rust donor slot-связку с Dom/proto — только модель слотов, не типы.

**Net-new (нет ни у одного донора, проектировать в RA):**
- Rewind warning: git-checkpoint восстанавливаемое vs необратимые bash/вне-git эффекты.
- Settings `effectiveIn: live|new-session|restart` + overridden-marker UI.
- Approval diff (before/after) для single edit — обязательное поле RA.
- Scroll-compensation при вставке header выше вьюпорта (для плоской группировки).
- Exit-code протокол для subprocess-хуков PR 4.4 (exit0/exit2 NOT FOUND у всех).
