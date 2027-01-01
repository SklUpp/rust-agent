---
title: "Документация aragent"
kind: index
status: active
date: 2026-12-09
updated: 2026-12-30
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
| `status/unified-continuation-plan.md` | **historical**: мастер-план PR 2.4 → Core hardening → External tracks (2026-12-27); действующий forward-план — корневой `PLAN.md`, факт исполнения — `status/plan-execution-state.md` |
| `status/go-router-ram-measurement-a3.md` | A3: процедура замера RAM Go-роутера (`dumpsys meminfo` + `GODEBUG=gctrace=1`) и пороги решения по GOMEMLIMIT; лимит не меняется до данных |
| `decisions/architecture-decisions.md` | действующие цели, исторические решения, факты и отложенные вопросы D01–D83, D97 |
| `decisions/omp-discussion-2026-11-29.md` | журнал целевых решений пользователя по `arag`/OMP; при расхождении со старыми целевыми пунктами действует журнал |
| `architecture/minimal-agent-router-implementation.md` | нормативная спецификация текущего стека (engine/android, JNI, UI) и живой журнал отступлений §14 |
| `contracts/execution-contract.md` | исполнение: активная поверхность runtime-контракта + историческое предложение (владеет родительский агент) |
| `contracts/provider-mcp-contract.md` | provider и MCP: предложение реализации (`draft`, не действующая норма; MCP в активных зависимостях пока нет) |
| `contracts/cross-os-exec-pipeline.md` | кросс-платформенный пайплайн изоляции/запуска команд (`pi-sys::exec`, Linux/Android/macOS/Windows; `draft`-предложение) |
| `status/patterns.md` | конвенции кода и UI: токены/типографика/форматтеры, ошибки/unwrap/логирование, usage-семантика |
| `status/chat-containers-unification.md` | норматив UI/контейнеров чата: плоская модель тул-блоков, рельсы, палитра, правила read/edit/ask/todo/thinking; UI polish 2026-12-27 landed (`2229019d`, слот-тест `571bae1a`) |
| `specs/chat-ui-design-system.md` | норматив Chat UI: хронологическая лента, FollowState, изоляция активности, 5 архетипов карточек + 3-слотовая шапка, контракт ToolDetails, компоновка 392dp, меню/диалоги |
| `status/edit-modes-design.md` | проект всех режимов `edit` (replace/patch/hashline/apply_patch/sloppy) и model-facing typed схемы; D6 решён (`apply_patch {input}` + `patch` алиас, PR 2.3), D1 = OMP-compatible xxh32; hashline — полный порт OMP TS 18.1.5 (Option B) |
| `status/omp-hashline-reuse-decision.md` | решение Reuse-First Gate по hashline (PR 2.3): Option B, полный порт чистых источников + тестов в `edit_core` по OMP TS `@oh-my-pi/hashline` 18.1.5; block ops через одобренный `pi-ast`; seen-line wiring — PR 2.5 (до него fail-closed) |
| `status/pr-d-interface-rules.md` | правила интерфейса агента (приоритет 2): монохром, плотность, значки/разделители, лента/ход, единый шаблон вывода, полный просмотр, оболочка/листы, платформа |
| `status/pr-d-assets-sourcing.md` | ассеты PR-D: Inter v4.1 / JetBrains Mono v2.304 / Material Icon Theme 5.41.0 — URL, пины, маппинг иконок, решения по умолчанию |
| `status/final-audit-2026-12-30.md` | **historical**: финальный аудит HEAD `cd3cf477`: верификация 8 блоков (brush-дубль, overflow-классификатор отсутствует, Denied≠Failed, CLI-блокеры E.3), отбор DO-NOW/LATER/STRIKE и roadmap фазами 0–3 с гейтами; roadmap исполнен как ATT-20 (Дополнение 3 в `PLAN.md`) |
| `status/deep-audit-att22-2026-12-30.md` | **active**: глубокий аудит после ATT-22 (HEAD `0dcfd3f1`): ядро/UI vs доноры, blind spots (checkpoint GC, мёртвые hooks, artifact budget), переоценка отложенного, roadmap и решения владельца; верификация скаутов родителем |
| `status/deep-audit-att22-scouts-raw-2026-12-30.md` | **active**: сырые выходы шести скаутов этого аудита целиком без сжатия (PlanScout, ScoutBase, A, B, C, D); тела дословны, проверены sentinel-extract diff |
| `status/audit-recheck-batch-d-2026-12-31.md` | **active**: повторный аудит после Batch D (HEAD `95161b5c`) теми же четырьмя агентами (Blindspots, RustClosure, AndroidClosure, PhaseSeams); тела дословны в sentinels; сводка родителя и открытые блокеры сверху |
| `status/att44-stabilization-plan-2027-01-01.md` | **active**: ATT-44 план стабилизации (батчи 0–5, verify-before-edit, гейты через CI); трекер статусов и чеклисты пунктов; продолжение — ATT-44.1 |
| `status/att44-1-regressions-testdebt-plan-2027-01-01.md` | **active**: ATT-44.1 добивка регрессий и критичного тест-долга ATT-44 (база `5fa2399a`): блоки 1–3, гейты локально + CI `workflow_dispatch` |
| `status/att45-phases-6-8-2027-01-01.md` | **active**: ATT-45 Фазы 6–8 (UI-троттлинг/SAF/RW-файлы/android-grammars, Find C6/session_search/web_fetch Stage-2/taint/soft_double_remind, aragent-mcp); связан с `PLAN.md` §5.1 и ATT-44/44.1 |
| `status/att45-grammars-audit-2027-01-01.md` | **active**: ATT-45 6.3 аудит всех 57 грамматик `pi-ast` под Android NDK (ABI/сканеры/исключения) |
| `status/att46-security-correctness-plan-2027-01-01.md` | **active**: ATT-46 стабилизация после ATT-45 (Engine/MCP/Host/UI): безопасность SSRF/MCP, компиляция, конкурентность, телеметрия, зависимости; Go-роутер не трогать (решение владельца) |
| `status/deep-audit-att23-scouts-raw-2026-12-30.md` | **active**: сырые выходы скаутов ATT-23 целиком без сжатия (Трек 1 проверки 1–12, Трек 2 omp-ts/omp2+codex+goose/opencode UI); тела дословны, проверены sentinel-extract diff |
| `status/research-att26-scouts-raw-2026-12-30.md` | **active**: сырые выходы шести скаутов ресёрча ATT-26 целиком без переписывания (ResearchB1–B6, HEAD `307d1864`); тела дословны, скопированы программно из `agent://` |
| `status/appconfig-research-scouts-raw-2026-12-30.md` | **active**: сырые выходы пяти скаутов архитектуры AppConfig целиком (OMP/Codex/Claude+OpenCode/Gemini+Goose/rust-agent, HEAD `d2594284`); тела дословны, скопированы программно из `agent://` |
| `status/deep-audit-att23-2026-12-30.md` | **active**: консолидированный ATT-23 (HEAD `6f20c446bb`): таблица 12 проверок [CHECK]/[H] с вердиктами, матрица доноров (omp-ts upstream +677, omp2/codex/goose, opencode UI), карточки Take Now, единая очередь волн 0–3 и вопросы владельцу |
| `status/plan-execution-state.md` | живой реестр исполнения `PLAN.md`: блоки A–E и дополнения 1–5 (ATT-19…ATT-22) по коммитам, остатки (5.6 E.3/Device Smoke), отложенные модули, унаследованные P3-риски |
| `status/project-history.md` | обзор и история проекта: архитектура трёх процессов, инварианты, хронология вех (2026-11 → блоки A–E → ATT-22), порядок чтения доков; живое состояние — в `plan-execution-state.md` |
| `status/pr-d-hybrid-monochrome-mockup.html` | мокап дизайн-системы (приоритет 1): поведение/паттерны, не значения; токены L0–L4, 3 темы, слот-шапки, FullTextDialog-вкладки |

## Действующие проекты, исследования и статус

Не нормативны, пока решение не внесено в `decisions/architecture-decisions.md`
или мастер-план. Снапшоты фиксируют состояние на дату; актуальность —
код, тесты и §14 implementation-документа.

| Файл | Тема |
|---|---|
| `status/behavior-ux-architecture-audit-2026-12-29.md` | **historical**: поведенческий/UX аудит (band/slot промпт и KV-латч, state machines, event contract, функциональная карта UI); verbatim-отчёты — `archive/scout-behavior-{a,b}.md` |
| `status/qa-eval-architecture-audit-2026-12-29.md` | **historical**: QA/eval аудит доноров и 4-уровневый тестовый контур; verbatim — `archive/scout-qa-block{1,2,3}.md` |
| `status/reuse-first-donor-audit-2026-12-29.md` | **historical**: Reuse-First аудит доноров (omp2/blyzer, OMP TS, legacy @ тег): D83-инвентарь, матрица A/B/C; verbatim — `archive/scout-reuse-*.md` |
| `status/pr23-pre-merge-re-audit.md` | **historical**: re-audit утверждений ревью перед merge PR 2.3: HookPipeline × parallel batches, validate-once vs typed parse-once, seams, rollback (2026-12-27) |
| `status/router-cpa-update-2026-12-27.md` | **historical**: CPA `v8.1.17 → v8.1.38` (6 патчей применились, `convertModelToMap` всё ещё без cost/thinking/modalities) + router model refresh/retry и SSE token/usage нормализация; изменения на `main` (`bbb1207f`) |
| `status/opencode-settings-analysis.md` | **historical**: разбор страницы настроек OpenCode web: табы, секции, поля, дефолты, сохранение/API и релевантность rust-agent (2026-12-27) |
| `status/omp-settings-ui-reference-2026-12-27.md` | **historical**: концизный референс каталога настроек OMP 19.8.14 (728 зарегистрировано / 510 в UI): вкладки, контролы, условная видимость, следствия для `settings.catalog` PR 4.6 (expert mode, Global/Project scopes); полные таблицы — в `~/tmp/omp-settings-ui-19.8.14.md` |
| `status/omp-ts-version-diff-2026-12-27.md` | **historical**: дифф версий OMP: TS hashline 18.0.9→18.1.5 без изменений `src/` (заморожен на 18.1.5); Rust hashline v19.8.14 ≡ main (изменился только `sloppy/apply.rs`); SHA-факты: tag `b5d5c078…`, main `a5437f9f…`; задачи владельцам портов |
| `status/agent-registry.md` | **historical**: реестр субагентов и ревьюеров (снимок до PR 2.3; ATT-19…23 здесь не отражены — факты в git log и аудитех) |
| `status/review-registry.md` | **historical**: сводный реестр находок аудита по крейтам/модулям (хвост — находки pre-ATT-19; новые находки — в аудитех и плане) |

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
| `archive/large-work-plan.md` | superseded 2026-12-27: исполнение L1–L11 ушло в `archive/deferred-implementation-plan.md`, forward-план — `status/unified-continuation-plan.md` (L11b/C1b-2c отслеживаются там) |
| `archive/consolidated-audit-and-research.md` | superseded 2026-12-27: решения D1–D4 извлечены в `decisions/architecture-decisions.md` и брифы D2/D3; §10 был входом deferred-плана; §3 — исторический снимок 2026-12-25 |
| `archive/pack-1-engine.md` … `pack-6-donor.md` | superseded 2026-12-29: handoff-снапшоты 2026-12-28; живое состояние — код, unified-план и decisions |
| `archive/scout-*.md` (29 файлов) | superseded 2026-12-29: разведки Scout-6..10, Scout 1/5–5/5, VFS/app-server/completeness, verbatim-отчёты аудитов 2026-12-29 и корневые досье design-surface/logging; у каждого `superseded_by` + `archived_reason` во frontmatter, синтез — в status-аудитах или плане |
| `archive/audit-wave0-2-linux-env-2026-12-27.md`, `cache-tokens-audit-2026-12-28.md`, `ui-scroll-cards-audit-2026-12-28.md` | superseded 2026-12-29: аудиты закрыты волнами 0–2, паритетом кэш-токенов и UI-батчами |
| `archive/pr15-pr23-implementation-summary.md` | superseded 2026-12-29: исторический снимок PR 1.5–2.3 |
| `archive/master-plan-phases-0-5-2026-12-29.md`, `archive/rfc-four-wave-architecture-2026-12-29.md`, `archive/architecture-audit-2026-12-29-part{1,2}.md`, `archive/deferred-implementation-plan.md`, `archive/minimal-agent-router.md`, `archive/improvement-roadmap-vs-original.md`, `archive/pr-d-mockup-audit-2026-12-28.md`, `archive/file-icons-research.md`, `archive/subagent-portability-analysis.md`, `archive/sync-brief-chat{1,2,3}-2026-12-29.md` | superseded 2026-12-29 консолидацией: один канонический план — `status/unified-continuation-plan.md`; verbatim/body не переписаны, у каждого `superseded_by` + `archived_reason` |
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

`specs/` — параллельный bigpowers-корпус вне docs-индекса; checker
валидирует только его ссылки на `docs/*.md`.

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

### Стандарт документации

**Обязательные инварианты (проверяет `check-docs.py`, CI `docs-lint`):**

- Один документ — один первичный режим (Diátaxis-карта без пустых
  секций): `contracts/` и `architecture/*implementation*` — reference;
  `decisions/` и аудиты в `status/` — explanation; how-to живёт в
  корневом README, пока не появится реальная потребность. Смешанный
  документ ссылается на владельца нормы, а не дублирует её.
- Имена — `kebab-case.md`; датированный снимок несёт суффикс
  `-YYYY-MM-DD`, равный frontmatter `date`; живые нормы — бездатные;
  `-v2`/`-final`/`-new` запрещены. Префикс `scout-` — только verbatim.
- Frontmatter: 6 ключей (`title/kind/status/date/updated/domain`);
  `date` неизменяем, `updated >= date` и бампается при правке.
- `status: superseded` ⇒ frontmatter `superseded_by` (разрешимый путь
  `docs/…`) + `archived_reason`; `docs/archive/` ⇔
  `kind: archive` + `status: superseded`; superseded вне архива —
  ошибка. Дубли `title` запрещены.
- Каждый неархивный `docs/**/*.md` индексируется ровно одной строкой
  таблицы выше; корневые `*.md` кроме `README.md` запрещены
  (tracked), `*.local.md` — только gitignored.
- Ссылки — относительные; битые локальные ссылки/якоря запрещены.
- Заголовки: без пропусков уровней и пустых заголовков (ошибка
  checker); один H1 для новых active/draft не-verbatim документов
  (старые verbatim с ≠1 H1 — только warning, история не
  переписывается).
- Даты — ISO `YYYY-MM-DD`; числовые `DD/MM/YYYY` запрещены.

**Ревью-конвенции (не CI-ошибки):** sentence case заголовков; задачи —
голый инфинитив, понятия — существительное; active voice и второе
лицо в how-to; условия перед инструкцией; numbered list для
последовательностей; описательный текст ссылок без «здесь/тут»;
`owner:` — рекомендация для новых normative-документов; stale-review
active-документов старше 180 дней без правок.

**Single source:** одна норма — один владелец-документ (таблица
«Нормативные»); остальные ссылаются. Контракты сверяются с
`enumerate-contracts.py --check`. Документация изменения едет в том
же PR, что и код; `docs-lint` зелёный на merged SHA.

### Git / GitHub / commit workflow

Шаблон: `.gitmessage` (локально: `git config commit.template .gitmessage`).

- Commit — Conventional Commits 1.0.0:
  `<type>(<scope>)<!>: <imperative, ideally ≤50 chars>`, пустая
  строка, тело «почему/ограничение/ссылка» (не пересказ диффа),
  footers `BREAKING CHANGE:` / `Refs:`. Типы: `feat fix docs refactor
  perf test build ci chore revert`. Один коммит — одно логическое
  изменение; смешанный тип — два коммита.

  **Правила коммитов (кратко):**
  1. Заголовок: тип + необязательный scope в скобках + опциональный
     `!` перед двоеточием; описание — повелительное наклонение,
     строчными, без точки в конце; желательно ≤50 символов
     (рекомендация Git, не жёсткий предел спецификации).
  2. Тело — после пустой строки: зачем изменение и какое
     ограничение оно несёт; не пересказывать дифф построчно.
  3. Footers после пустой строки: `BREAKING CHANGE: <что ломается
     и миграция>` (заглавными) или `!` в заголовке — MAJOR;
     `Refs: #N`; версия: `feat`→MINOR, `fix`→PATCH, остальные типы
     версию сами не двигают.
  4. Один коммит — одно логическое изменение; если изменение
     попадает в два типа — два коммита. Откат — `revert: <заголовок>`
     + footer `Refs: <sha>`.
  5. Автор репозитория всегда
     `SklUpp <243209465+SklUpp@users.noreply.github.com>`
     (author и committer); чужие изменения в коммит не включать.
  6. Перед коммитом: scoped `git status`/`git diff`, дифф без
     секретов и сгенерированных артефактов; лёгкие проверки
     затронутой области на точных коммитах; тяжёлые сборки —
     в CI, не локально.
- Ветка от свежего `origin/main`: `<type>/<scope>-<slug>`. Draft PR
  рано, `Closes #N`; ready — после релевантных проверок; все
  conversations resolved.
- Merge: squash по умолчанию для WIP/малых PR (maintainer пишет
  финальный CC); rebase-and-merge — только когда каждый коммит
  логичен отдельно; merge-commit в `main` избегать. Rebase/amend —
  только неопубликованные ветки; `--force-with-lease` — только своя
  topic-ветка после `fetch` и с причиной; plain `--force` запрещён.
- `main` защищён branch protection: PR + 1 approval (dismiss stale),
  обязательные чеки зелёные на точном merged SHA, conversation
  resolution, no force-push/delete, linear history.
- Перед push: `git status`/`git diff` scoped (без чужих/несвязанных
  изменений), `git fetch`; дифф просканирован на секреты; тесты затронутой области выполнены на точных коммитах. Секреты
  не коммитятся, push-protection не обходится; при утечке сначала
  revoke/rotate, потом чистка истории.
- Сгенерированное — в `.gitignore`/release asset, не в git; если
  обязано лежать в репо — отдельным `build:`/`chore:` коммитом с
  генератором.
- Релиз — только с зелёного merged `main`: annotated tag `vX.Y.Z`
  (`fix`→PATCH, `feat`→MINOR, breaking→MAJOR по merged коммитам);
  опубликованный тег не двигать/удалять/переиспользовать — новый patch.
- Откат опубликованного — revert PR (`revert: …` + `Refs:` SHA),
  никогда reset/rebase общей истории.
- Агентский чек-лист перед push/PR: scoped status/diff; fetch;
  topic-ветка; CC-шаблон; без секретов/артефактов; проверки на точных
  SHA; PR draft→ready, чеки+ревью зелёные на head SHA; merge по
  правилу выше; после merge — проверка SHA на `main` и CI/APK-гейта.
- Push/tag/publish/PR — только по явной инструкции владельца
  (hard rule репозитория); batch-push после review+CI гейтов.

Источники стандарта: Diátaxis (diataxis.fr, compass/reference),
Google developer documentation style (headings/style/dates),
Microsoft Learn contributor metadata/markdown, GitHub Docs
(relative links, branch protection, push protection, releases,
merge methods), Conventional Commits 1.0.0, SemVer 2.0.0,
git-scm.com (commit/tag/revert/push).
