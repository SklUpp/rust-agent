---
title: "Документация aragent"
kind: index
status: active
date: 2026-12-09
updated: 2026-12-27
domain: meta
---

# Документация aragent

Единый комплект: нормативные документы, действующие проекты/исследования,
закрытые записи решений и архив. Нормативный статус имеют документы
первого раздела; остальное — основания, факты срезов и история.

**Код и тесты — единственный источник фактического состояния.** Журнал
обсуждения — источник пользовательских целевых решений; он не описывает
реализацию и не доказывает, что цель уже работает. Разрыв «цель — не
реализовано» фиксируется явно, а не выдаётся за работающее поведение.

## Статусы

- **Цель** — решение пользователя (журнал и действующие пункты решений); не доказывает реализацию и не предписывает немедленную миграцию.
- **Факт** — что реально в коде/CI (handoff, разделы «фактическое состояние»); может расходиться с целью.
- **Историческое** — прежнее решение/реализация; сохраняется с контекстом, не действует как предписание.
- **Отложено/открыто** — решения нет; не выдавать за принятое.

При расхождении фактов: код и тесты описывают, что есть; журнал и решения —
что должно быть. Если новые целевые решения журнала расходятся со старыми
целевыми пунктами, действует журнал; старый текст сохраняется как история.
Исследовательский документ не является требованием, даже если содержит
«принято».

## Нормативные

Порядок чтения — в этом порядке. Статус среза меняется только в плане;
решение — только в решениях.

| Файл | Роль |
|---|---|
| `status/unified-continuation-plan.md` | мастер-план PR 2.4 → Core → внешние треки: границы, Reuse-First Gate, зафиксированные решения, фазы и гейты (forward-план; владеет родительский агент) |
| `decisions/architecture-decisions.md` | действующие цели, исторические решения, факты и отложенные вопросы D01–D83, D97 |
| `decisions/omp-discussion-2026-11-29.md` | журнал целевых решений пользователя по `arag`/OMP; при расхождении со старыми целевыми пунктами действует журнал |
| `architecture/minimal-agent-router-implementation.md` | нормативная спецификация текущего стека (engine/android, JNI, UI) и живой журнал отступлений §14 |
| `contracts/execution-contract.md` | исполнение: активная поверхность runtime-контракта + историческое предложение (владеет родительский агент) |
| `contracts/provider-mcp-contract.md` | provider и MCP: контракт интеграции (предложение реализации) |
| `contracts/cross-os-exec-pipeline.md` | кросс-платформенный пайплайн изоляции/запуска команд (`pi-sys::exec`, Linux/Android/macOS/Windows) |
| `status/patterns.md` | конвенции кода и UI: токены/типографика/форматтеры, ошибки/unwrap/логирование, usage-семантика |
| `status/chat-containers-unification.md` | норматив UI/контейнеров чата: плоская модель тул-блоков, рельсы, палитра, правила read/edit/ask/todo/thinking; UI polish 2026-12-27 landed (`2229019d`, слот-тест `571bae1a`) |
| `specs/chat-ui-design-system.md` | норматив Chat UI: хронологическая лента, FollowState, изоляция активности, 5 архетипов карточек + 3-слотовая шапка, контракт ToolDetails, компоновка 392dp, меню/диалоги |
| `status/edit-modes-design.md` | проект всех режимов `edit` (replace/patch/hashline/apply_patch/sloppy) и model-facing typed схемы; D6 решён (`apply_patch {input}` + `patch` алиас, PR 2.3), D1 = OMP-compatible xxh32; hashline — полный порт OMP TS 18.1.5 (Option B) |
| `status/omp-hashline-reuse-decision.md` | решение Reuse-First Gate по hashline (PR 2.3): Option B, полный порт чистых источников + тестов в `edit_core` по OMP TS `@oh-my-pi/hashline` 18.1.5; block ops через одобренный `pi-ast`; seen-line wiring — PR 2.5 (до него fail-closed) |

## Действующие проекты, исследования и статус

Не нормативны, пока решение не внесено в `decisions/architecture-decisions.md`
или мастер-план. Снапшоты фиксируют состояние на дату; актуальность —
код, тесты и §14 implementation-документа.

| Файл | Тема |
|---|---|
| `architecture/minimal-agent-router.md` | минимальный агент v0 с роутером: crates, JSONL-сессии, tools, router adapter, инварианты (проект v0, 2026-12-21) |
| `architecture/improvement-roadmap-vs-original.md` | дорожная карта улучшений vs OMP TS: батчи I–IV, YAGNI-reject список с причинами и триггерами пересмотра (проект, 2026-12-23; hashline-пункты superseded решением Option B) |
| `status/deferred-implementation-plan.md` | исполнение волн A–C после Gate 0: закрытые пакеты, батч-статус и критический путь (запись исполнения; forward-план — `unified-continuation-plan.md`) |
| `status/pr15-pr23-implementation-summary.md` | сводка реализации PR 1.5 → PR 2.3: baseline-аудит на `7247eb86` + обновление после PR 2.3 engine; hashline-правки запушены (`5becb880`, `571bae1a`), ре-ревью `RevHashlineFixes` — APPROVE-WITH-NITS (2026-12-27) |
| `status/pr23-pre-merge-re-audit.md` | re-audit утверждений ревью перед merge PR 2.3: HookPipeline × parallel batches, validate-once vs typed parse-once, seams, rollback (2026-12-27) |
| `status/audit-wave0-2-linux-env-2026-12-27.md` | аудит волн 0–1 и Wave 2 / Linux Env на `bd8e259ec6`: чек-лист по коду, швы под OMP-перенос, CPA-стыки, гейты, ключевые файлы проектирования (2026-12-27) |
| `status/router-cpa-update-2026-12-27.md` | CPA `v8.1.17 → v8.1.38` (6 патчей применились, `convertModelToMap` всё ещё без cost/thinking/modalities) + router model refresh/retry и SSE token/usage нормализация; изменения на `main` (`bbb1207f`) |
| `status/file-icons-research.md` | ресерч file/language иконок: OMP TS path→language→glyph, пакеты (Material Icon Theme MIT — рекомендуемый, vscode-icons CC BY-SA artwork — avoid), план `FileIcons.kt`; реализован в PR-D (`FileIcons.kt` + тесты) |
| `status/subagent-portability-analysis.md` | переносимость subagents (Wave 4, PR 4.7): Reuse-First Gate, рекомендация B — `ArtifactStore` + read-only `TaskTool` core после Wave 2; требует одобрения пользователя |
| `status/opencode-settings-analysis.md` | разбор страницы настроек OpenCode web: табы, секции, поля, дефолты, сохранение/API и релевантность rust-agent (2026-12-27) |
| `status/omp-settings-ui-reference-2026-12-27.md` | концизный референс каталога настроек OMP 19.8.14 (728 зарегистрировано / 510 в UI): вкладки, контролы, условная видимость, следствия для `settings.catalog` PR 4.6 (expert mode, Global/Project scopes); полные таблицы — в `~/tmp/omp-settings-ui-19.8.14.md` |
| `status/omp-ts-version-diff-2026-12-27.md` | дифф версий OMP: TS hashline 18.0.9→18.1.5 без изменений `src/` (заморожен на 18.1.5); Rust hashline v19.8.14 ≡ main (изменился только `sloppy/apply.rs`); SHA-факты: tag `b5d5c078…`, main `a5437f9f…`; задачи владельцам портов |
| `status/scout-dossier-6-vcs-forges-licenses.md` | досье Scout-6: `pi-vcs` (gix vs CLI), OMP forge/ssh контракты, лицензии/D83 |
| `status/scout-dossier-7-android-adapters-shell.md` | досье Scout-7: Android-адаптеры (`paths`/`workspace`/`file_search`/`shell`/`web_search`/router/store/bridge) и `pi-{shell,walker,sys,iso}` |
| `status/scout-dossier-8-omp-reuse-mcp-subagents.md` | досье Scout-8: Rust reuse (MCP rmcp, skills, memory, hooks, ArtifactStore), OMP TTSR/Task/Hub/yield, eval `@tool` и streaming-output |
| `status/scout-dossier-9-agent-app-ui-lifecycle.md` | досье Scout-9: agent-app UI и lifecycle (`durableSeqOrNull`, `AgentService`/FGS, VM→RPC seam, composer/picker, `:router` bridge) |
| `status/scout-dossier-10-dirty-tree-quality.md` | досье Scout-10: снапшот дерева на `c12685db`, `args: Value` re-parsing якоря по 14 инструментам, flaky/`#[ignore]` тест-якоря |
| `status/scout-vfs-integration.md` | досье ScoutVfsIntegration (полностью, без обрезки): порты после 2.4/2.5, `VirtualWorkspace`, intake `path/sub_path`, in-tree URL-роутер, upstream `crates/vfs` + internal-urls/`:`-коллизии; итог интеграции VFS |
| `status/scout-app-server-distribution.md` | досье ScoutAppServerDist (полностью): инвентарь модулей, шов prompt→engine→UI, misplacement-таблица (header/facts, footer fold, digest, error mapping), порядок перераспределения backend↔UI |
| `status/scout-project-completeness.md` | досье ScoutCompleteness (полностью): полнота подсистем done/partial/absent, тест-постура, drift D1–D9, карта расширения E1–E12 (ArtifactStore, typed facts, VFS, error codes, web_fetch/find, MCP, device harness) |
| `status/scout-prd-diff-2026-12-28.md` | Scout 1/5 (полностью): дифф-аудит PR-D пакетов 1–9 против мокапа на HEAD `542b14e6` — DONE/PARTIAL/NOT-DONE по пакетам, stale-комментарии, реально оставшиеся хвосты |
| `status/scout-tool-details-matrix.md` | Scout 2/5 (полностью): матрица `ToolResult.details` всех 15 тулов — engine `with_details` ключи/типы/условия ↔ UI-читатели, unread keys, ключи без писателя, риски typed DTO |
| `status/scout-prl-logs.md` | Scout 3/5 (полностью): PR-L Rust NDJSON subscriber + panic dumps против Kotlin redaction-контракта, сборка логов UI/`:server`/`:router` в `DiagnosticsExporter` |
| `status/scout-poll-drain-overflow.md` | Scout 4/5 (полностью): цикл poll/drain в `AgentChatViewModel` + `bridge.overflow` — стейт-машина, гонки потери событий и двойного счёта при ресинке снапшота |
| `status/scout-qjs-hooks.md` | Scout 5/5 (полностью): цепочка qjs CI→APK→JNI→eval (точки обрыва) и `HookPipeline` L0–L3 против Security Gate перед PR 4.4 |
| `status/pack-1-engine.md` | handoff-пак 1: `aragent-engine` (ports/protocol/domain/turn loop/tools/edit core) |
| `status/pack-2-adapters.md` | handoff-пак 2: Android L3-адаптеры, JNI, store, eval kernel, router |
| `status/pack-3-android-ui.md` | handoff-пак 3: Android UI (консолидированный): agent-app, core/ui, chat-ui, router-ui |
| `status/pack-4-contracts-ci.md` | handoff-пак 4: контракты, CI, router, упаковка |
| `status/pack-5-state.md` | handoff-пак 5: состояние репозитория, инвентарь доков, история git, инварианты, открытые дефекты |
| `status/pack-6-donor.md` | handoff-пак 6: карта доноров для Reuse-First (OMP TS upstream + legacy-доноры в репозитории) |
| `status/master-plan-pr-l-pr-d-2026-12-28.md` | мастер-план 2026-12-28 дословно: Этап 0 sync → PR-L (Logging & Diagnostics) → PR-D (Visual Design System & Polish) |
| `status/master-plan-pr-l-pr-d-delta-2026-12-28.md` | дельта мастер-плана PR-L/PR-D с unified-планом: закрытое на HEAD, новое, устаревшие якоря |
| `status/pr-d-hybrid-monochrome-mockup.html` | мокап дизайн-системы (приоритет 1): поведение/паттерны, не значения; токены L0–L4, 3 темы, слот-шапки, FullTextDialog-вкладки |
| `status/pr-d-interface-rules.md` | правила интерфейса агента (приоритет 2): монохром, плотность, значки/разделители, лента/ход, единый шаблон вывода, полный просмотр, оболочка/листы, платформа |
| `status/pr-d-assets-sourcing.md` | ассеты PR-D: Inter v4.1 / JetBrains Mono v2.304 / Material Icon Theme 5.41.0 — URL, пины, маппинг иконок, решения по умолчанию |
| `status/pr-d-mockup-audit-2026-12-28.md` | двойной аудит мокапа PR-D против реализации: исправленный follow-up пакет, оставшиеся поведенческие/значения расхождения, override владельца |
| `status/agent-registry.md` | реестр всех субагентов и ревьюеров проекта с коммитами и вердиктами |
| `status/review-registry.md` | сводный реестр находок аудита по крейтам/модулям; обновляется при закрытии находки |
| `status/cache-tokens-audit-2026-12-28.md` | аудит цепочки кэш-токенов CPA → host → engine → Kotlin → футер против OMP (HEAD `c2497468+`); находки D1–D8, B23 = OMP-паритет по `usage-row.ts` |
| `status/ui-scroll-cards-audit-2026-12-28.md` | аудит чата: скролл/follow-машина, лента, карточки инструментов (HEAD `c2497468`); находки A1–A8, B9–B21 для UI-батча 2026-12-28 |

## Закрытые решения и исторические записи

Тексты ниже — записи принятых решений или исторические снимки; как текущее
предписание не действуют (действующая норма — в разделах выше).

| Файл | Тема |
|---|---|
| `status/eval-magics-decision-brief.md` | бриф D2 по shell-магикам eval: **решение принято D2=A (2026-12-26)** — полный Deny на Android; тело §2–4 — исторический снимок baseline |
| `status/read-offset-decision-brief.md` | бриф D3 по базе `read.offset`: **решение принято D3=C (2026-12-26)** — строгая 1-based семантика + селекторы; тело §2–4 — исторический снимок |
| `status/implementation-plan.md` | план R0–R16 и история срезов (2026-11-06…); **historical**: forward-план — `unified-continuation-plan.md`, факты — код и §14; путь сохранён из-за ссылок `specs/` |

## Архив

В репозитории (`docs/archive/`, не индексируется, `kind: archive` /
`status: superseded`):

| Файл | Статус |
|---|---|
| `archive/large-work-plan.md` | superseded 2026-12-27: исполнение L1–L11 ушло в `status/deferred-implementation-plan.md`, forward-план — `status/unified-continuation-plan.md` (L11b/C1b-2c отслеживаются там) |
| `archive/consolidated-audit-and-research.md` | superseded 2026-12-27: решения D1–D4 извлечены в `decisions/architecture-decisions.md` и брифы D2/D3; §10 был входом deferred-плана; §3 — исторический снимок 2026-12-25 |

Вне git: 2026-12-23 архивный корпус (исследования 2026-11-05/06/27,
замороженные проекты и снимки статуса) вынесен из репозитория в
`$HOME/rust-agent-docs-archive` с сохранением структуры; архив не
обновляется и не является источником требований. 2026-12-27 туда же
перенесены устаревшие UI/проектные документы (`Chat Containers Interactive
Prototype (1).html`, `architecture/design-patterns.md`,
`decomposition-optimization-plan.md`, `modular-reuse-blueprint.md`,
`android-apk-agent-design.md`, `status/android-apk-agent-plan.md`,
`ui-text-scheme-plan.md`, `container-visual-mockups.{html,svg}`,
`engine-review-chunk-02bc.md`, `engine-review-chunk-03.md`,
`ui-review-chunk-04.md`). Актуальные UI-нормы — `status/chat-containers-unification.md`
и `docs/Chat Containers Interactive Prototype.html`; план работ —
`status/unified-continuation-plan.md`. Ссылки на архивные файлы в живых
документах оформлены plain-text пометкой «архив вне git».

## Правила обновления

- Статус среза меняется только в плане; решение — только в решениях.
- Целевое решение пользователя из обсуждения — в журнал; оно не становится описанием реализованного поведения.
- Фактическое состояние подтверждают только код и тесты; старые нормативные документы и исторические тексты не стираются и не переписываются как факты.
- Состояние HEAD/CI фиксируется в git log и §14 минимального пакета; отдельный снимок статуса не ведётся.
- Старые исследования не переписываются; новое состояние оформляется решением или срезом плана.
- Удалённые документы не восстанавливаются из истории молча: замена указывается в решении.
- Новые scout-отчёты из `~/tmp/` импортируются копией с frontmatter и provenance-строкой либо концизной сводкой с указанием источника; уже отражённые в docs факты дубликатами не копируются.
- Живые документы (README, план, контракты, нормативы) правятся на месте; git хранит историю, файлы `-v2` не создаются.
- Записи решений (ADR/брифы) не переписываются: новое решение заменяет старое через `superseded` и ссылку; старый текст остаётся как история.
- Исследование/досье обязано содержать вопрос, метод/срез (дата, коммит/SHA), проверяемые факты с `path:line`, ограничения и следствия для решения; сырые выгрузки не копируются, только выжимка с указанием источника. После принятия решения рабочий ресёрч переносится в `archive/` со статусом `superseded` и ссылкой на решение.
