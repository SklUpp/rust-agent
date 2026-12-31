---
title: "Повторный аудит после Batch D (AuditBlindspots, AuditRustClosure, AuditAndroidClosure, AuditPhaseSeams)"
kind: status
status: active
date: 2026-12-31
updated: 2026-12-31
domain: cross-platform
---

# Повторный аудит после Batch D — целиком

Read-only выходы четырёх аудит-агентов (2026-12-31, HEAD `95161b5c`),
повторная проверка тех же скоупов, что в аудите на `136d261c`, после
Batch D и compile/detekt/test фиксов. Тела агентов воспроизведены
дословно (verbatim) в sentinels `BEGIN/END <name>`.

## Сводка родителя (не дословно)

Закрыто полностью: fail-closed permissions (yolo-класс), фон без
Binder-drain, sessionStats leak, queued-chip recheck, RouterClient
unbind order, durableSeqGap, SQLite, migrateLegacyThinkingLevel
guard, FileTypeIcons, ToolContainer header height, ToolMetaPills,
ContextUsedPopup, BoltOutline/Menu, StatusBar chevron, freeze-gap,
lease-before-spawn, unpin tracking, OpLock capture/preview,
glob-тесты, policy/deny без регрессий, std::fs в engine prod = 0.

Открыто (блокеры из отчётов ниже):

- (а) P1: restore пишет mode поверх config.toml при transient
  RPC-fail (prompt-класс clobber) и при невалидном mode в конфиге
  (yolo) — `AgentChatViewModel.kt:1748`, `AndroidAgentRuntime.kt:608-614`.
- (а) P1: subagent-дети не видят hooks, поставленные `set_hooks`
  после `session.create` — stale fork в `active_hook_pipelines`
  перекрывает живой snapshot спавнера (`app_host.rs:2240-2245`).
- (а) output-first таб pair-шита для bash/shell/eval недостижим
  (`ChatToolCards.kt:1949,2363`).
- (а-тест): `parent_max_steps_grants_one_tools_disabled_wrap_up_step`
  — тест задаёт кап не тем каналом (см. RustClosure п.6).
- (а-тест): `parse_response_rejects_*` — кейс dim=2 при
  `expected_dim=None` противоречит learn-dim семантике (см. ниже).
- (б): `policy.set` неперсистентен; NextSession→restart дрейф;
  утечка записи ребёнка при отмене spawn; paths-filter скипаемость
  обязательных джоб; мёртвые chat-ui строки ctx; LaunchedEffect
  realignment и нереактивный reduce-motion без изменений.

BEGIN AuditBlindspots

# Повторный аудит Block 1 — HEAD `95161b5c` (read-only, только код)

## Закрытие прошлых находок (1–9)

| # | Класс | File:line | Суть |
|---|---|---|---|
| 1.1 | (в) | `AndroidAgentRuntime.kt:595-614` | Fail-closed закрыт частично: stored prefs → иначе `configEffective()`; RPC-fail (`effective==null`) → `"prompt"` (:608-609), yolo **только** при present-конфиге без ключа/невалидном значении (:611-614). Путь «transient fail → yolo поверх config.toml» устранён. |
| 1.2 | (а) | `AgentChatViewModel.kt:1748-1752` + `AndroidAgentRuntime.kt:617-643` | **Остаточный путь записи поверх конфига:** restore безоговорочно зовёт `setPermissionMode(mode)`. При RPC-fail mode=`"prompt"` → `policy.set(prompt)` + `configPatch(mode="prompt")` переписывает config.toml (fail-closed по правам, но конфиг пользователя теряется). Аналогично: опечатка в `permissions.mode` в config → fallback yolo (:614) → запись yolo. Yolo-класс бага закрыт, prompt-класс — нет. |
| 1.3 | (в) | `AndroidAgentRuntime.kt:703-721` | `migrateLegacyThinkingLevel`: guard на месте — при заданном `execution.thinking_level` в config legacy-ключ дропается без перезаписи (`setCustomThinkingLevel(null); return`). |
| 2.1 | (в) | `AgentChatViewModel.kt:3218-3224, 3481-3482` | Фон: `drainEvents()` не вызывается при `!foreground` (синтетический пустой батч) — Binder-тика в `:server` больше нет; 1000 мс остался только локальный poll-delay. События не теряются: не вынуты из очереди моста, наверстываются при возврате; + foreground-probe `recoverGatesOnForeground` → RESYNC при завершившемся фоне (`:1032-1046`, `AskCoordinator.kt:758-791`). Оговорка (б): переполнение очереди моста в фоне обнаружится только при возврате — маркер overflow → resync-путь есть. |
| 3.1 | (в) | `AgentChatViewModel.kt:2060` | `sessionStats`: `?: if (it.sessionId != id) UiSessionStats() else it.sessionStats` — leak между сессиями закрыт, same-session reopen сохраняет счётчики. |
| 4.1 | (в) | `AgentChatViewModel.kt:2568-2574` | Chip: recheck на месте — `stale = sessionId != sessionId || !state.running` внутри `_state.update` в момент ack. |
| 5.1 | (в) | `RouterClient.kt:111-119` | `unbind()`: `connection=null; messenger=null` **до** `unbindService(conn)` (conn захвачен в локал). Порядок исправлен. |
| 5.2 | (в) | `AndroidAgentRuntime.kt:286-313, 757-764, 784-791` | Agent binder без изменений: `service=null` перед `unbindService`, `connection=null` после. |
| 6.1 | (в) | `ProtocolEventDecoder.kt:109-121; AgentChatViewModel.kt:3567-3569, 3653` | `durableSeqOrNull`: только 5 watermarked видов; `ContextMasked→null` (:117), renamed/ttsr → `else→null`. Gap → только лог `durable_seq_gap` («not resyncing»), resync не вызывается. Ложных resync нет, без изменений. |
| 7.1 | (в) | `memory_store.rs:149-161, 377, 940, 1217-1241` | Без изменений: DDL с `model`+`dim` (+PK, FK CASCADE), one-time `VACUUM` при `auto_vacuum!=2`, `incremental_vacuum(64)` после TTL при `removed>0`, FTS: токены только alphanumeric → `"token"*` OR, bound param. |
| 8.1 | (б) | `android-apk.yml:111,155,234,267,1179,1249,1326` | Гейтинг paths-filter **не изменился**: rust/kotlin/detekt/Android-джобы по-прежнему скипаемы при `output != 'true'`. Нативные/16KB/license/APK-джобы без гейта (`:311,402,582,661,737,1391,1497`). Что шарды запускались и падали — следствие триггера фильтра, не снятия гейта. Required-check статус репозитория по-прежнему (г) вне кода. |
| 9.1 | (а)/(г) | glob | `.graphtrail/` **присутствует** на диске (db/wal/shm/retry.db) — как и раньше; `packages/coding-agent/` отсутствует. Tracked/untracked без `git ls-files` неверифицируемо (г). |

## Новые пятна Batch D

| # | Класс | File:line | Суть |
|---|---|---|---|
| 10.1 | (в) | `app_host.rs:454-468, 1921-1926` | Spawner sharing корректен сам по себе: `get_or_init` единожды на хост; `hooks: Arc<Mutex<…>>` и `active_hook_pipelines` клонируются из хоста (`Arc::clone(&self.hooks)`, :460-461) — `set_hooks` виден спавнеру через общий мьютекс. Но см. 10.3. |
| 10.2 | (в) | `session_actor.rs:974, 1092-1093` | `hooks_pipeline` local в run loop — `Arc::clone(&self.hooks)`, тот же объект; mid-turn `SetHooksEnabled` работает на общем pipeline. |
| 10.3 | (а) | `app_host.rs:351-355, 1663-1682, 2240-2245` | **Корень падающего `app_host_task_child_sees_hooks_set_after_session_open` (subagents.rs:806) — гипотеза подтверждена по коду, цепочка:** (1) `session.create` → actor snapshot: `base_hooks = hooks_snapshot()` = пустой default (:226), `actor_hooks=forked_for_session()` пустоты (:1663-1675; fork копирует векторы — `hooks.rs:386-398`), регистрируется в `active_hook_pipelines[session]` (:1679-1682). (2) `host.set_hooks(pipeline)` заменяет только слот `self.hooks` (:351-355) — ни `active_hook_pipelines`, ни actor'а не обновляет (это задокументированная snapshot-семантика :348-350). (3) Spawn ребёнка: lookup родителя в `active_hook_pipelines` **находит stale-пустой fork** (:2240-2243), fallback `hooks_snapshot().forked_for_session()` (:2245) недостижим, хотя именно он (общий мьютекс спавнера, :460) увидел бы новый pipeline. Ребёнок получает пустой pipeline → mutator/observer (`subagents.rs:795-797`) не срабатывают → `log != ["b.txt"]`. Т.е. фикс sharing мёртв именно на главном пути (родитель всегда зарегистрирован после open). Фикс-опции: в `set_hooks` перерегистрировать/refork `active_hook_pipelines`, либо в spawn предпочитать живой `hooks_snapshot()` при расхождении с зарегистрированным, либо тест противоречит документированной семантике (:348) и должен ставить hooks до create. |
| 10.4 | (б) | `app_host.rs:2279-2287` | Spawn tail: `outcome_result?` после `remove(&registry_child_id)` — ошибка супервизора пробрасывается после cleanup, корректно. Но cleanup стоит **после** `outcome_rx.await` в вызывающем фьючере: отмена spawn-фьючера → строка remove не выполняется, запись ребёнка в `active_hook_pipelines` (вставлена :2248-2253) утекает (удержанный `Arc<HookPipeline>`), супервизор при этом detached продолжается (spawn :2275-2278). |
| 11.1 | (а) | `embeddings.rs:611-633` vs `:384-392, 259-263` | **Корень `parse_response_rejects_*` (гипотеза исключением по таблице кейсов):** все кейсы таблицы отклоняются кодом, кроме одного — `{"data":[{"index":0,"embedding":[1.0,2.0]}]}`, count=1, `expected_dim=None` (:625). При `None` парсер принимает любой dim (learn-dim семантика вызывающего: :259-263, dim выучивается из первого ответа), а inconsistent-check (:384-391) при одном векторе триггериться не может. Тест ждёт reject (`unwrap_or_else(panic "must reject")` :629-631) → panic. Либо кейс теста ошибочен (нужен `Some(1)`), либо семантика `None` изменилась без обновления таблицы. Продакшн-код при этом внутренне консистентен. Подтверждение без запуска cargo — исключением по остальным 12 кейсам; точный суб-кейс помечаю как выведенный, не наблюдённый. |
| 12.1 | (в)/(г) | `detekt-baseline.xml:1131; AndroidAgentRuntime.kt:1` | Detekt: baseline содержит прежние записи (в т.ч. `SwallowedException:…$timeout` :1131), file-suppress `TooGenericExceptionCaught` на месте. Новых подавлений по TimeoutCancellationException не видно; diff к прошлой ревизии без git неверифицируем (г). |

## Блокеры

- **(а) P1** Остаточный clobber конфига: transient RPC-fail на cold start → restore пишет `"prompt"` поверх config.toml (`AgentChatViewModel.kt:1748` + `AndroidAgentRuntime.kt:608-609,641`); невалидное значение mode в config → запись yolo (:614).
- **(а) P1** Child hooks: `set_hooks` после `session.create` не доходит до subagent-детей — зарегистрированный stale fork перекрывает живой snapshot спавнера (`app_host.rs:2240-2245`); падающий тест `subagents.rs:806` — следствие, не кривой тест на поверхности.
- **(а) P1/P2** Тест `parse_response_rejects_bad_count_index_shape_and_dimension` падает на кейсе dim=2 при `expected_dim=None` — рассинхрон теста и learn-dim семантики (`embeddings.rs:625` vs `:384-391`).
- **(б) P2** Утечка записи ребёнка в `active_hook_pipelines` при отмене spawn-фьючера (`app_host.rs:2279-2287` cleanup после await).
- **(б) P2** CI: обязательные Rust/Kotlin/detekt-джобы по-прежнему скипаемы paths-filter; защита только через required-checks вне репозитория (г).
- **(а) P2** `.graphtrail/` присутствует в дереве рабочего каталога (db/wal/shm); tracked-статус — (г).

Закрыто полностью: фон без Binder-drain (2.1), sessionStats (3.1), chip recheck (4.1), RouterClient unbind order (5.1), durable gap (6.1), SQLite (7.1), migrateLegacyThinkingLevel guard (1.3).

END AuditBlindspots

BEGIN AuditRustClosure

# Block 2 — повторный аудит, HEAD 95161b5c (code-only)

## 1. bound_output pin / lease / unpin — **DONE (в)**, остаточный (б-low)

- Lease перед spawn — окно закрыто: `lease_store.session_opened(session_id).await` (`app_host.rs:1738-1740`) выполняется до `tokio::spawn(actor.run(rx))`. У child-актора аналогично: `session_opened` (`app_host.rs:2398`) до spawn (`:2400`).
- Unpin: trait default no-op (`ports.rs:2009-2011`); `FsArtifactStore` — только numeric id (`artifacts.rs:975-985`: `parse::<u64>` отсекает всё прочее до path join), удаление `.pin` через `contained_session`. Pin при маске создаётся в `compaction.rs:715` (`pin: true`).
- Трекинг: `(tool_seq, id)` в `masked_artifacts` (`session_actor.rs:223,1408-1417`), numeric-only фильтр на входе; seed на open из folded journal — `seed_masked_artifacts` (`session_actor.rs:1420-1427`), вызов в `app_host.rs:1726`.
- Summary-fold: `ContextCompacted` → `unpin_masked_artifacts(|seq| seq > until)` (`session_actor.rs:1457-1460`). Rewind: `unpin_masked_artifacts(|tracked| tracked < seq)` (`session_actor.rs:788`).
- **Поздние маски живые стабы не анпинят — верно (в):** маски эмитятся только отдельным `ContextMasked` (`compaction.rs:716-762`); ветка `ContextMasked` в `after_append` только трекает, анпин — только на `ContextCompacted`/`rewind`. Маска в той же компакции, что и summary, трекается и тут же анпинится корректно (стаб свёрнут summary).
- **(б-low)** Seed на open трекает маски и из уже свёрнутых summary событий (проходит по всем `ContextMasked`, `ContextCompacted` при seed не обрабатывает) — фантомные записи в векторе; pin-файлы при этом уже удалены исходной компакцией, вреда нет, очистка — при следующем live fold/rewind. Утечка файлов не воспроизводится, только лишние записи трекинга.

## 2. policy.rs glob / deny — **DONE (в)**, регрессий нет

- Новые тесты `policy.rs:1933-1937`: `*.yml`+/`ci.yml`, `*.yml`−`ci.yaml`, `.env.*`+`.env.local`, `.env.*`+`sub/.env.production`, `.env.*`−`env.local`. По построению матчера (`policy.rs:495-553`) все проходят: `*` внутри сегмента с backtracking (`:496-524`), относительный паттерн — skip сегментов (`:551`), `.env.*` требует literal `.env` в начале сегмента. Не запускал — вывод по коду; кейсов, ломающихся по построению, нет.
- Без регрессий: `permissions_failure=Prompt` (`config.rs:853`, тесты `:1374,1383,1511`); empty `protected_paths` (`policy.rs:1941`); anchored `deny.toml` pos/neg (`policy.rs:1554-1579`); fork-bomb/dd (`policy.rs:1951`).

## 3. pi-vcs OpLock / shadow_prune_forced — **DONE (в)**, поведенческий (б-low)

- `OpLock` — НЕблокирующий `try_lock` на отдельном fd (`shadow.rs:977-998`): дедлока (ожидания) быть не может по построению; вложенный захват тем же процессом даст `Err("lock exists")`, а не зависание.
- Вложенности нет: `capture_with_limits` держит лок (`shadow.rs:244`) → `capture_tree` (`:465`) лок НЕ берёт; `preview_worktree_full` (`:294`) → `capture_tree`/`render_tree_diff` без лока; restore берёт лок (`:406`) и зовёт `capture_tree` напрямую (`:409`), не `capture_with_limits`; `prune_inner` (`:334`) не зовёт публичных лок-владеющих методов. Все точки захвата: `:244,294,334,357,406` — перекрёстных вызовов внутри них нет.
- Restore-путь не сломан: лок удерживается через safety-capture → ref → мутацию воркспейса (`:406-445`), это и есть нужная сериализация.
- **(б-low)** Поведенческое изменение: конкурентный capture/preview/prune теперь **падает с ошибкой** вместо ожидания, пока держится лок (restore долгий). Fail-fast, не порча данных; вызывающие на android должны это переживать (`git.rs:489` prune_forced — best-effort warn).
- `shadow_prune_forced` grace=0 (`shadow.rs:321-328`): безопасно при текущем контракте — sweep под тем же `OpLock` (`:334`), reachable-маркировка по всем refs включая rollback (`:342-346`); in-flight capture/preview исключены тем же локом. Единственный unlocked-читатель — `shadow_diff_preview` (ref-to-ref), трогает только reachable объекты. Вызывающий: `git.rs:489` (session delete).

## 4. config_store / CLI — **DONE (в)**, выборочно без изменений

- `write_atomic` → `atomic_write_sync` + `DirSync::Required` (`config_store.rs:794,805`) — на месте.
- CLI: `max_steps: Option` (`main.rs:72`), `cli_flags_patch` (`main.rs:205`), `scan_skills_for` гейт `untrusted || !discovery_skills` (`main.rs:1000-1006`) — на месте.
- Embeddings IPv6 trim (`embeddings.rs:155-158`): трим скобок только для `host_str` сравнения loopback; endpoint собирается из исходного URL, тест `http://[::1]:11434/` → `.../v1/embeddings` (`embeddings.rs:513-516`) корректен.

## 5. app_host: policy.set / hooks fan-out — **PARTIAL (б)**, остальное DONE (в)

- `policy.set` **не изменился**: по-прежнему только in-memory — seed от `app_config()`, `apply_permissions`, запись в `live_config` (`app_host.rs:961-982`); записи в файл в android/cli нет (grep по HEAD — пусто). Прошлый (б) актуален.
- Reload fan-out `hooks.enabled`: `reload_config` пушит в snapshot и все per-session pipelines (`app_host.rs:336-345`) — DONE.
- `AppHostSpawner.active_hook_pipelines` — `Arc` shared с хостом (`app_host.rs:143,232,461`); child наследует pipeline родителя из общей карты, fallback — fork snapshot (`:2240-2246`), регистрируется в карте (`:2248-2253`) и удаляется после завершения (`:2283-2289`) — утечки записей нет, reload fan-out теперь покрывает и детей. DONE (в).

## 6. ApplyScope: max_steps — **(а) закрыто для продакшна; падающий тест — корень в тесте/API (а-тест)**

- Продакшн: root `session_cap = live.execution_max_steps` без min (`session_actor.rs:2047-2050`), child — `min(live, hard_step_cap)` где кап явным сеттером спавнера после `min(hard_cap)` (`app_host.rs:2192,2374,2396`). Live в обе стороны для root — противоречие закрыто.
- **Корень падающего `parent_max_steps_grants_one_tools_disabled_wrap_up_step`:** construction-cap детекции в `SessionActor::new` **нет** — `hard_step_cap: None` безусловно (`session_actor.rs:383`). Тест передаёт `EngineConfig{max_steps:1}` (`turn_loop_core.rs:1041-1044`), но `AppHost::new_with_extra` сеет `live_config` из `config.app_config` (`app_host.rs:198`) — embedded `AppConfig::default` с `execution_max_steps=100`; при open `actor_engine_config` делает `apply_app_config(&app)` (`app_host.rs:424-432`) → `EngineConfig.max_steps := 100` (`engine.rs:337`). Итог: cap=100, wrap-up не срабатывает, второй запрос tools-enabled — ассерты `turn_loop_core.rs:1058-1063` падают. Это расхождение контракта теста с API: `EngineConfig.max_steps` более не является каналом для root-cap — тест должен задавать `app_config.execution_max_steps=1` (или `new()` должен захватывать construction-cap при расхождении с `app_config`). Продакшн-поведение при этом корректно.
- NextSession-means-restart дрейф **(б) актуален**: bridge reload по-прежнему только `host.reload_config` (`bridge.rs:1634,1649`), порты строятся один раз (`bridge.rs:1477-1499`) — embeddings ×4, `web.fetch_allow_local`, checkpoints-лимиты, `tools.git_bin` применяются с рестарта процесса, а не со следующей сессии.

## 7. std::fs в engine prod — **DONE (в)**: 0

Grep `std::fs|use std::fs|tokio::fs|File::open|File::create` по `crates/aragent-engine/src` — единственные хиты `edit_core/hashline/snapshot.rs:609-619` внутри `#[test]`.

---

## Блокеры

1. **(а-тест)** `parent_max_steps_grants_one_tools_disabled_wrap_up_step` падает по построению: нет construction-cap в `SessionActor::new` (`session_actor.rs:383`), тест задаёт кап не тем каналом (`turn_loop_core.rs:1041` vs `app_host.rs:198,424-432` + `engine.rs:337`). Продакшн-код верен; чинить тест или добавить детекцию в `new()`.
2. **(б)** `policy.set` неперсистентен на диск (`app_host.rs:961-982`) — без изменений с прошлого аудита.
3. **(б)** NextSession→restart дрейф для embeddings/web.fetch/checkpoints/git_bin в Android-хосте (`bridge.rs:1477-1499,1634,1649`) — актуален.
4. **(б-low)** OpLock fail-fast: конкурентные capture/preview/prune теперь получают `Err` вместо ожидания (`shadow.rs:986-998`); **(б-low)** фантомный seed-трекинг масок (`session_actor.rs:1420-1427`).

Критических блокеров продакшн-логики в срезе нет: lease-окно закрыто, unpin-треккинг корректен, OpLock без дедлоков и реентрантности, max_steps Live восстановлен.

END AuditRustClosure

BEGIN AuditAndroidClosure

**Повторный аудит Block 2 — HEAD, code-only (без сборок)**

**1. FileTypeIcons — DONE (в).** Гейт теперь `ch == '#' || ch == '1'` (`FileTypeIcons.kt:230`). Других символов у вызывающих нет: `PIXEL_FONT:253-289` — только `0/1`, все 10 паттернов (`:291-334`) — только `#/.`. Итог: 40 монограмм рендерятся корректно (`0` пуст), 10 `#`-паттернов не сломаны. Багер из прошлого аудита закрыт полностью.

**2. ToolContainer header — DONE (в).** Условная высота убрана: `heightIn(min = TOOL_COLLAPSED_HEADER_HEIGHT)` безусловно (`ToolContainer.kt:848`, сама константа 36.dp — `:175`), chevron-`IconButton` — `.size(TOOL_COLLAPSED_HEADER_HEIGHT)` безусловно (`:945`, глиф `:948`). Скачка collapsed↔expanded больше нет.

**3. showInputFull — PARTIAL (а).** Input-first ожил: `onHeaderExpand` для bash/shell/eval ставит `showInputFull = true` (`ChatToolCards.kt:2360-2362`), пара-шит гейтится на нём (`:2524-2526`), `initialTab=0` при `showInputFull` (`:2540`). Но **output-first для pair-тулов по коду недостижим**: всего два присваивания `showOutputFull = true` во всём файле — `:1949` (grep-footer, не pair) и `:2363` (`else`-ветка, pair перехватывается раньше на `:2360-2362`); truncated-output подпись (`:2293`) — обычный некликабельный `Text`. Т.е. `openedFromOutput → initialTab=1` (`:2518,2540`) для bash/shell/eval мёртв (внутри шита табы переключаются вручную, но старт всегда input).

**4. ToolMetaPills — DONE (в).** Unpaired guard: `if (!pairedState) return@buildList` до state-пилла (`ToolMetaPills.kt:286-313`) — failed unpaired recall не получает второй пилл. `errorPillSegment:403-423`: параметр `maxChars` удалён, текст — полный (`code.toString()` / первое слово без обрезки по длине); fade-гейт в рендере: `spec.tone == Error && spec.text.length > maxChars` (`:655`) + `widthIn(max = ERROR_PILL_MAX_WIDTH)` (`:662`, константа 96.dp — `:84`). Единственный прод-вызов цел: `ChatToolCards.kt:1624-1627` передаёт только `message/exitCode`. Тест `errorPillSegmentKeepsFullTextForFade` (`ToolMetaPillsTest.kt:629-634`) точно соответствует: `"supercalifragilistic"` возвращается целиком.

**5. ContextUsedPopup — DONE (в).** Percent-only tier: `showPercent` при `!showLabel` и размерах ≥ порогов (`ContextUsedPopup.kt:396-398`), ветка `:422-442` — `Box(fillMaxSize, Alignment.Center)` с единственным `Text(formatContextPercent(...))`, центрирование цело (внешний паддинг симметричный). Локальная `@Composable fun CellContent()` — `:401`, вызывается из ячейки `:452`. `mapOf` цветов (`:386-392`) — ровно 5 ключей, enum `ContextUsedCategory` — ровно 5 записей (`:114-122`, полный набор покрывает все категории; fallback `?: surfaceVariant` — `:394`).

**6. BoltOutline / Menu — DONE (в).** `AragentIcons.kt:494-505` BoltOutline — stroke-контур, точки в (4…20, 2…22), в вьюпорте; использование в футере — `ChatTurnFooter.kt:257`. `Menu` — `aragentStrokeIcon("Outlined.Menu", strokeWidth = 1.5f)` (`:510-518`), линии x 4→20 на y=6/12/18. Импорт `dev.aragent.core.ui.AragentIcons` в `AgentChatScreen.kt:175` на месте, TopBar-использование `Outlined.Menu` — `:1589`.

**7. TopBar ctx — PARTIAL (б).** Вызовы переведены: `AgentChatScreen.kt:1626-1628` и второй call site `AgentSheets.kt:1999-2000` — оба `R.string.chat_status_context` + `formatContextPercent(...)`; агентские строки `chat_status_context = "ctx %1$s"` есть в en (`agent-app/.../values/strings.xml:231`) и ru (`:222`). Но `chat_status_context_under_one_percent` **не удалён** — остался в `core/chat-ui/res/values/strings.xml:31` и `values-ru:31` (кодовых ссылок нет ни одной — только сами определения). Там же живёт устаревший дубль `chat_status_context = "ctx %1$d%%"` (`:30`), который chat-ui кодом не используется (0 совпадений в `core/chat-ui/src/main/kotlin`). Compile-риска нет, но мёртвые ресурсы остались.

**8. ChatStatusBar chevron при null-callback — DONE (в).** Null-ветка `ThinkingLevelSegment` (`ChatStatusBar.kt:307-331`) теперь рендерит `Row` с текстом **и** `Icons.Outlined.KeyboardArrowDown` (`:324`) перед `return` — шеврон не исчезает без колбэка.

**9. ProcessDiagnostics freeze-gap — DONE (в), с (б)-оговоркой.** Ребейз добавлен в `stalledMs` (`ProcessDiagnostics.kt:345-356`): если `foreground && lastCheckMs != 0 && now - lastCheckMs > 6_000` (`MAIN_STALL_FREEZE_GAP_MS:34`) — `lastPongMs = now, reported = false`; `lastCheckMs` обновляется на каждом вызове (`:356`). Foreground-freezer false-dump закрыт; ложных срабатываний не вносит (ребейз только подавляет). Оговорка (б): если сам watchdog-поток будет голодать >6 c при подлинном main-stall, дамп будет пропущен (false-negative, не false-positive).

**10. ChatComposerCore / rememberReduceMotion — без изменений, остаются (б).** `LaunchedEffect(fieldValue) { rawFieldValue = fieldValue }` — `ChatComposerCore.kt:227-229`; SideEffect-вызова нет (упоминание только в комментарии `:215`). `rememberReduceMotion` — `remember(context) { Settings.Global.getFloat(...) }` (`AragentTheme.kt:216-231`): per-callsite, нереактивно к смене настройки при живом процессе. Как раньше.

**11. ChatStatusBar nullability + ToolContainer импорты — DONE (в), регрессий нет.** Цепочка `((String)->Unit)?`: `ChatStatusBar:181 → ModelThinkingBlock:395 → ThinkingLevelSegment:303`, null-ветка `:307`; вызовы `AgentChatScreen:867,916` → `selectThinkingLevel(String?)` (`AgentChatViewModel:1642`). Импорты ToolContainer целы и используются: `clickable:21→:1638`, `outlined.Close:22→:1605`, `minimumInteractiveComponentSize:23→:1601`.

---

**Блокеры**
- **(а)** П.3: output-first initial tab для bash/shell/eval недостижим — `showOutputFull=true` для pair-тулов выставить некому (`ChatToolCards.kt:1949,2363` — оба не-pair).
- **(б)** П.7: мёртвые ресурсы в chat-ui — `chat_status_context_under_one_percent` и дубль `chat_status_context (%1$d)` не удалены (`core/chat-ui/.../strings.xml:30-31`, en+ru).
- **(б)** П.9: freeze-gap ребейз может проглотить подлинный stall при голодании watchdog >6 c (`ProcessDiagnostics.kt:351-354`).
- **(б)** П.10: LaunchedEffect-realignment и нереактивный reduce-motion — без изменений с прошлого аудита.

Пункты 1, 2, 4, 5, 6, 8, 11 — закрыты чисто (в).

END AuditAndroidClosure

BEGIN AuditPhaseSeams

# Повторный аудит Block 3 — HEAD `95161b5c`, read-only, только код

База сравнения: `136d261c`. Коммиты между ними по существу: `647e8742` (masked refresh, artifact unpin, hard_step_cap), `cfc4ec40` (rewind unpin retain fix, capture op-lock), `145e30fe` (op-lock preview), `adeb7617`/`95161b5c` (compile/test fixes).

## 1. Слой 3.1 — без изменений, подтверждено выборочно — (в)/(б)

| Пункт | Класс | Код |
|---|---|---|
| `attempt_emitted`: ровно 2 store — Text non-whitespace и ToolArguments | (в) | `turn_loop.rs:665`, `:713`; сброс `begin_attempt` `:730`, `DecodeSpan::default()` `:766`, `attempt_emitted=false` `:770` — те же строки, что на `136d261c` |
| Anthropic thinking/redacted blocks | (б) без изменений | Только `reasoning_content`-строка: `router.rs:1666`. `redacted_thinking` в проде — 0 совпадений. Риск прежний (native Anthropic endpoint) |
| Overflow probe 30s vs `retry_sleep` | (в) | `OVERFLOW_STALE_RUNNING_QUIET_MS=30_000L` `AgentChatViewModel.kt:4443` (сдвиг нумерации), gate `:3345-3349,3397-3401`, `overflowProbeEligible` `ProtocolEventDecoder.kt:185`. Взаимодействия с engine retry нет, как раньше |

## 2. Слой 3.2 — бюджет, потребители, wrap-up — (в)/(г)

| Пункт | Класс | Код |
|---|---|---|
| Schema budget 13_600 | (г) без запуска | Тест неизменен: лимит в коде `tools/mod.rs:311-313` (`<= 13_600`), актуальное число байт без запуска не верифицируется — как в прошлый раз |
| Потребители `edit_mode`/`RosterLatch` (4) | (в) без изменений | `turn_loop.rs:1061,1072`; `session_actor.rs:424` (+ breakdown-only `:1367`); `app_host.rs:1543` (breakdown-only caveat прежний); `tool_scheduler.rs:213,541` |
| Wrap-up KV invariant | (в) без изменений | `session_actor.rs:2131-2138`: tools пустые + ephemeral user tail на копии запроса, `system_messages`/журнал не тронуты |
| `hard_step_cap` (новое) | (в) | Поле `session_actor.rs:230`; ребёнок-субагент: `min(live.execution_max_steps, hard)` `:2047-2050`, ставится в `app_host.rs:2374-2396`; корневая сессия следует live-перезагрузке в обе стороны |

## 3. Слой 3.3 — unpin и Masked-refresh

| Пункт | Класс | Код |
|---|---|---|
| Чистота `apply_history_event` / parity live==reopen | (в) | grep `std::fs\|tokio::fs\|OpenOptions\|File::` в `ports/history.rs` — 0 совпадений; механизм единый, без изменений |
| `ArtifactStore::unpin` в trait | (в) теперь есть | `ports.rs:2008-2011`: `async fn unpin(&self, _session_id: &str, _artifact_id: &str) {}` (default no-op) |
| Реализация `FsArtifactStore` | (в) | `artifacts.rs:975-991`: numeric-only guard (`parse::<u64>`), `spawn_blocking`, удаляет только pin-marker `{id}{PIN_SUFFIX}` в contained-корне сессии; байты остаются evictable хостом |
| Вызовы и семантика retain | (в) для `tool_seq>0` | Трекинг: `session_actor.rs:1406-1414` (strip `artifact://`, parse u64), запись в `after_append` при Masked `:1454-1456`, **compaction: retain `seq > until`** `:1457-1460` — корректно против fold (`ContextCompacted` дропает `seq <= compacted_until_seq`); **rewind: retain `tracked < seq`** `:788` — корректно против `truncate_before(seq)`; seed на открытии `app_host.rs:1725` → `session_actor.rs:1419`. Утечка из прошлого аудита закрыта |
| Legacy `tool_seq == 0` | (б) остаточный, низкий | Трекер ключ = `tool_seq`; у до-tool_seq журналов 0: при compaction `0 > until` = false ⇒ pin сбрасывается даже если stub жив в хвосте (evictable при живой ссылке), при rewind `0 < seq` всегда ⇒ никогда не сбрасывается (утечка). Только legacy-журналы |
| AtCompaction при `ContextMasked` — P1 прошлого аудита | (в) закрыт | `after_append`: `boundary_model = Some(None)` для Masked (`session_actor.rs:1465-1475`) ⇒ тот же путь: `mutation_epoch++` + `refresh_config_at_compaction_boundary`. Побочный эффект: refresh дропает `latched_bands` и перестраивает с таймаутом 2с (`:2009-2028`, для Masked модель = `turn_model`); при пустой модели — defer до следующего хода, безопасно. Порядок: `apply_history` → track/unpin → refresh → accounting — корректен. (б)-заметка: если AtCompaction-поля реально изменились, system-префикс меняется целиком (та же семантика, что у Compacted до фикса) — экономика маски (гейт 10%) рост bands не учитывает |
| Итог по unpin | утечка закрыта для всех текущих журналов; остаток — только legacy `tool_seq=0` | |

## 4. Падающий тест `compaction_context_overflow_halves_and_retries` — корень

**Это не регрессия Batch B/C/D.** `git diff 136d261c..95161b5c` по `compaction.rs`, `engine/tests/compaction.rs`, `engine/tests/harness.rs` — пустой. Виновник — `3b392a80` («413 headroom-guard»), задолго до `136d261c`.

Арифметика по коду:

1. Фикстура `harness.rs:1144-1152`: `big = "x"×4000`, история из 6 сообщений, `window=1000, used=900`.
2. `keep_recent = min(20_000, 1000/4) = 250` (`compaction.rs:640-644`); cut находит user-boundary на индексе 2 (`"second ask"`, `find_compaction_cut :325-343`) ⇒ dropped prefix = два big-сообщения, conversation ≈ 8023 символа (cap 256k не срабатывает, `:852`).
3. Halving сам по себе работал бы: `tail_suffix(conv, len/2)` (`:959`) ≈ 4011 символов хвост — содержит `"xxxx"`.
4. **Но затем работает 413-cap**: `http413_conversation_char_cap(window=1000, headroom=10%, output=latched.compaction_max_output_tokens=4096 [config.rs:201], fixed_prompt_tokens)` (`:968-973`, функция `:127-139`): `1000 − 100 − 4096 − fixed → saturating_sub → 0`, cap = **0 байт**. `halved.len() > 0` ⇒ `conversation = tail_suffix(halved, 0) = ""`.
5. Второй вызов уходит с пустой conversation (только framing промпта) ⇒ `calls[1].2.contains("xxxx")` ложно — `compaction.rs:283` в тестах. Утверждение `calls[1].len < calls[0].len` при этом проходит тривиально.

Классификация: **(а) малый продовый дефект** — при `window ≲ 4400` токенов cap вырождается в 0 и retry после overflow отправляет пустую conversation: успешный summarizer зажурнаолит summary из ничего (тихая потеря контекста). Плюс несовместимость фикстуры (window=1000 против резерва 4096). Чинить либо пол cap'а (например `max(cap, min(halved.len(), …))` / масштабировать output-резерв окном), либо window фикстуры ≥128k — но тест в текущем виде красный с `3b392a80`, а не с батчей.

## 5. Слои 3.4/4/5 — выборочно, регрессий не видно — (в)

| Пункт | Код |
|---|---|
| `fallback_html_to_markdown` h1–h6 | `output.rs:39,44` — без изменений |
| `render_fetch_body` query-less → preview 300 | `web_fetch.rs:323,355,361` — без изменений |
| `AndroidGitPort` op_lock | `git.rs:195-202`; **OpLock в capture/preview не противоречит порту**: все `*_sync` идут через единственный `run_blocking` (`:234`), обёртки `create_checkpoint :596-599` и `checkpoint_preview :610-613` ровно один раз берут lock; внутри sync-тел вложенных `run_blocking` нет (`capture_with_limits :435` и `shadow_diff_preview :471` — методы pi-vcs `ShadowRepo`, порт не дёргают) ⇒ deadlock/reentrancy нет, только сериализация preview за capture |
| filesDir checkpoints | без изменений (`with_shadow_dir(files_dir)` в bridge) |
| Hooks payload TOCTOU | `hooks.rs:1233` (UUID-имя), `:1236` `0o600`, `:1241` env-переменная, exec `:1248-1249` — без изменений |
| Memory retain → embedding id | `memory_store.rs:1802`, захват id `:1843`, `put_embedding :1866` — без изменений |
| TLS | `tls.rs:34,36,57` (roots, ALPN, no redirects), `danger_accept_invalid` — 0 совпадений |

## Риски P0–P2

- **P0:** нет.
- **P1:** красный тест `compaction_context_overflow_halves_and_retries` (pre-existing с `3b392a80`, не батчи) — корень в п.4; заодно продовый вырожденный cap=0 при малых окнах.
- **P2:** (1) legacy `tool_seq=0` в unpin-трекинге — только старые журналы; (2) Masked-refresh может целиком сменить system-префикс при реальных AtCompaction-изменениях — экономика маски это не тарифицирует; (3) Anthropic thinking-блоки по-прежнему только `reasoning_content`-строка (б) — без изменений; (4) актуальный размер схемы против 13_600 по-прежнему (г) без запуска теста.

END AuditPhaseSeams
