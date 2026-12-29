---
title: "Документация aragent"
kind: index
status: active
date: 2026-12-09
updated: 2026-12-29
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
| `status/architecture-audit-2026-12-29-part1.md` | аудит 7 блоков @ `67bd6665`, часть 1: снимок/LOC, изоляция engine PASS, карта модулей, послойные факты §§1–3 (IPC 18 стадий, Tokio/FFI, подпроцессы/VCS, RAM/SQLite/Go, UI, сборка/D83) |
| `status/architecture-audit-2026-12-29-part2.md` | аудит, часть 2: перекрёстные конфликты §4, реестр проблем P0–P2 §5, карта тестов и порядок рефакторинга §6 |
| `status/rfc-four-wave-architecture-2026-12-29.md` | RFC по 4 волнам на HEAD `83dc70bc`: дельта A1–A20 по коду (11 CLOSED / 4 CHANGED / 5 OPEN), зазоры G1–G5 и A8/A9/A3-хвосты с дизайнами (сигнатуры/edge cases/тесты), PR Blueprint (DOC-FIX…W3-SPLIT, A20) и развилки на гейте; реализация — только после подтверждения владельца |
| `status/go-router-ram-measurement-a3.md` | A3: процедура замера RAM Go-роутера (`dumpsys meminfo` + `GODEBUG=gctrace=1`) и пороги решения по GOMEMLIMIT; лимит не меняется до данных |
| `status/sync-brief-chat1-ui-2026-12-29.md` | Sync Brief Чату 1 (UI): размеры, шип thinking/slash/@, 90 Hz-статус, PR-D 23 хвоста (a/b/c), ToolWarnings, готовность группировки 10с/+2с |
| `status/sync-brief-chat2-code-2026-12-29.md` | Sync Brief Чату 2 (код): волны 0–3 по коду, PR-L диагностика, Post-Wave-2 таблица, lifecycle/RAM (NO_DEVICE), пороги G3/G5 |
| `status/sync-brief-chat3-rnd-2026-12-29.md` | Sync Brief Чату 3 (R&D): влитое из PR 4.0–4.5, VFS-схемы и OutputSink-шов, детерминизм/sidecar, PR 4.7a/4.4 gate, Git/CPA v8.1.38 |
| `status/behavior-ux-architecture-audit-2026-12-29.md` | Поведенческий/UX аудит: band/slot промпт и KV-латч, state machines (steer/subagent/hooks), event contract + Hot vs latched, функциональная карта UI по 5 сценариям, рекомендации |
| `status/master-plan-phases-0-5-2026-12-29.md` | Мастер-план Фаз 0-5 verbatim (2026-12-29): Фаза 0 1-fix, Legacy Cleanup, BandAssembler/RosterLatch, edit/VFS depth, верификация и субагенты 4.7a; Шаг 0 preflight at ebb0b604 (Фаза 0 closed, legacy graph замкнут внутри себя, output_sink/virtual/log факты) и список коммитов по фазам |
| `status/qa-eval-architecture-audit-2026-12-29.md` | QA/eval аудит: инвентарь тестовых подсистем доноров (evalgate/cassette/scripted gateway), 4-уровневый контур для rust-agent, топ-10 паттернов по фазам и что не перенимать |
| `status/scout-qa-block1.md` | Verbatim отчёт скаута QA Block 1: evalgate/verification/roster-probe/security в omp2-blyzer (src parity) |
| `status/scout-qa-block2.md` | Verbatim отчёт скаута QA Block 2: детерминированные харнессы, ScriptedInference, CassetteTransport, proptest/conformance в omp2-src/blyzer |
| `status/scout-qa-block3.md` | Verbatim отчёт скаута QA Block 3: TS live-eval, RPC/NDJSON автоматизация, trajectory тесты, MockModel/Fake-SSE |
| `status/scout-behavior-a.md` | Полный verbatim-отчёт scout-а Behavior A: промпты/KV, state machines, события, конфиг |
| `status/scout-behavior-b.md` | Полный verbatim-отчёт scout-а Behavior B: Agent Hub, displays[], Approval/Ask, сессии/fork, grouping |

| `status/reuse-first-donor-audit-2026-12-29.md` | Reuse-First аудит доноров (omp2/blyzer `~/tmp/omp2-blyzer`, OMP TS, legacy): D83-инвентарь, матрица A/B/C по открытым подсистемам, детализация P1-1/P1-2/P1-3, развилки |
| `status/scout-sync-chat1.md` | Полный verbatim-отчёт scout-а Sync Chat 1 (UI): размеры, PR-D 23, 90 Hz, ToolWarnings, группировка |
| `status/scout-sync-chat2.md` | Полный verbatim-отчёт scout-а Sync Chat 2 (код): волны 0–3, PR-L, Post-Wave-2 таблица, lifecycle |
| `status/scout-sync-chat3.md` | Полный verbatim-отчёт scout-а Sync Chat 3 (R&D): влитое PR 4.0–4.5, VFS, детерминизм/sidecar, Git/CPA |
| `status/scout-reuse-b0b1.md` | Полный verbatim-отчёт scout-а Reuse B0+B1: инвентарь/D83, OutputSink→artifact:// |
| `status/scout-reuse-b2.md` | Полный verbatim-отчёт scout-а Reuse B2: субагенты, per-actor ToolRegistry, Semaphore, depth/cancel |
| `status/scout-reuse-b3.md` | Полный verbatim-отчёт scout-а Reuse B3: VFS, Policy (scheme,path,capability), Hooks gate, qjs runner |
| `status/scout-reuse-b4.md` | Полный verbatim-отчёт scout-а Reuse B4: settings.catalog, SkillStore, memory://, export, Rich Display, L11b |
| `status/scout-reuse-b5.md` | Полный verbatim-отчёт scout-а Reuse B5: sticky prefix, DeferredRegistry, outbox, breaker, MCP, server, SSH |
| `status/scout-reuse-omp2-dual.md` | Полный verbatim-отчёт scout-а omp2-src vs omp2-blyzer (revived): идентичность репо, SAME/DIFF по элементам 1–6 |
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
| `status/pr23-pre-merge-re-audit.md` | re-audit утверждений ревью перед merge PR 2.3: HookPipeline × parallel batches, validate-once vs typed parse-once, seams, rollback (2026-12-27) |
| `status/router-cpa-update-2026-12-27.md` | CPA `v8.1.17 → v8.1.38` (6 патчей применились, `convertModelToMap` всё ещё без cost/thinking/modalities) + router model refresh/retry и SSE token/usage нормализация; изменения на `main` (`bbb1207f`) |
| `status/file-icons-research.md` | ресерч file/language иконок: OMP TS path→language→glyph, пакеты (Material Icon Theme MIT — рекомендуемый, vscode-icons CC BY-SA artwork — avoid), план `FileIcons.kt`; реализован в PR-D (`FileIcons.kt` + тесты) |
| `status/subagent-portability-analysis.md` | переносимость subagents (Wave 4, PR 4.7): Reuse-First Gate, рекомендация B — `ArtifactStore` + read-only `TaskTool` core после Wave 2; требует одобрения пользователя |
| `status/opencode-settings-analysis.md` | разбор страницы настроек OpenCode web: табы, секции, поля, дефолты, сохранение/API и релевантность rust-agent (2026-12-27) |
| `status/omp-settings-ui-reference-2026-12-27.md` | концизный референс каталога настроек OMP 19.8.14 (728 зарегистрировано / 510 в UI): вкладки, контролы, условная видимость, следствия для `settings.catalog` PR 4.6 (expert mode, Global/Project scopes); полные таблицы — в `~/tmp/omp-settings-ui-19.8.14.md` |
| `status/omp-ts-version-diff-2026-12-27.md` | дифф версий OMP: TS hashline 18.0.9→18.1.5 без изменений `src/` (заморожен на 18.1.5); Rust hashline v19.8.14 ≡ main (изменился только `sloppy/apply.rs`); SHA-факты: tag `b5d5c078…`, main `a5437f9f…`; задачи владельцам портов |
| `status/pr-d-hybrid-monochrome-mockup.html` | мокап дизайн-системы (приоритет 1): поведение/паттерны, не значения; токены L0–L4, 3 темы, слот-шапки, FullTextDialog-вкладки |
| `status/pr-d-interface-rules.md` | правила интерфейса агента (приоритет 2): монохром, плотность, значки/разделители, лента/ход, единый шаблон вывода, полный просмотр, оболочка/листы, платформа |
| `status/pr-d-assets-sourcing.md` | ассеты PR-D: Inter v4.1 / JetBrains Mono v2.304 / Material Icon Theme 5.41.0 — URL, пины, маппинг иконок, решения по умолчанию |
| `status/pr-d-mockup-audit-2026-12-28.md` | двойной аудит мокапа PR-D против реализации: исправленный follow-up пакет, оставшиеся поведенческие/значения расхождения, override владельца |
| `status/agent-registry.md` | реестр всех субагентов и ревьюеров проекта с коммитами и вердиктами |
| `status/review-registry.md` | сводный реестр находок аудита по крейтам/модулям; обновляется при закрытии находки |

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
| `archive/pack-1-engine.md` … `pack-6-donor.md` | superseded 2026-12-29: handoff-снапшоты 2026-12-28; живое состояние — код, unified-план и decisions |
| `archive/scout-*.md` (14 файлов) | superseded 2026-12-29: разведки Scout-6..10, Scout 1/5–5/5, VFS/app-server/completeness закрыты Блоками 1–4; у каждого `superseded_by` + `archived_reason` во frontmatter |
| `archive/audit-wave0-2-linux-env-2026-12-27.md`, `cache-tokens-audit-2026-12-28.md`, `ui-scroll-cards-audit-2026-12-28.md` | superseded 2026-12-29: аудиты закрыты волнами 0–2, паритетом кэш-токенов и UI-батчами |
| `archive/pr15-pr23-implementation-summary.md` | superseded 2026-12-29: исторический снимок PR 1.5–2.3 |
| `archive/master-plan-pr-l-pr-d-2026-12-28.md`, `master-plan-pr-l-pr-d-delta-2026-12-28.md` | superseded 2026-12-29: мастер-план PR-L/PR-D исполнен полностью |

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
и `docs/status/pr-d-hybrid-monochrome-mockup.html`; план работ —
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
