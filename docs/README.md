---
title: "Документация aragent"
kind: index
status: active
date: 2026-12-09
updated: 2026-12-27
domain: meta
---

# Документация aragent

Единый комплект: нормативные документы, предложения и архив исследований.
Нормативный статус имеет только первый раздел; остальное — основания и история.

**Код и тесты — единственный источник фактического состояния.** Журнал обсуждения — источник пользовательских целевых решений; он не описывает реализацию и не доказывает, что цель уже работает. Разрыв «цель — не реализовано» фиксируется явно, а не выдаётся за работающее поведение.

## Статусы

- **Цель** — решение пользователя (журнал и действующие пункты решений); не доказывает реализацию и не предписывает немедленную миграцию.
- **Факт** — что реально в коде/CI (handoff, разделы «фактическое состояние»); может расходиться с целью.
- **Историческое** — прежнее решение/реализация; сохраняется с контекстом, не действует как предписание.
- **Отложено/открыто** — решения нет; не выдавать за принятое.

## Порядок чтения

1. [План работ](status/implementation-plan.md) — порядок работ, факты срезов и что осталось; не заменяет целевые решения.
2. [Решения](decisions/architecture-decisions.md) — действующие цели, исторические решения и границы D01–D83, D97.
3. [Минимальная реализация](architecture/minimal-agent-router-implementation.md) — нормативная спецификация текущего стека (engine/android, JNI, UI) и журнал отступлений §14.
4. [Дорожная карта улучшений](architecture/improvement-roadmap-vs-original.md) — батчи работ vs OMP TS и явный YAGNI-reject список с причинами и триггерами пересмотра.
5. [Журнал обсуждения 2026-11-29](decisions/omp-discussion-2026-11-29.md) — целевые решения пользователя, открытые вопросы и подтверждённые расхождения с кодом.

При расхождении фактов: код и тесты описывают, что есть; журнал и решения — что должно быть. Если новые целевые решения журнала расходятся со старыми целевыми пунктами, действует журнал; старый текст сохраняется как история того решения/реализации. Исследовательский документ не является требованием, даже если содержит «принято».

## Нормативные

| Файл | Роль | Актуальность |
|---|---|---|
| `status/implementation-plan.md` | порядок R0–R16, критерии и факты срезов; R9/R10 и другие исторические срезы помечены | обновляется при закрытии среза |
| `decisions/architecture-decisions.md` | действующие цели, исторические решения, факты и отложенные вопросы | обновляется при новом решении |

## Журнал целевых решений

Не нормативный план реализации и не подтверждение работы кода. Хранит целевые решения пользователя и открытые вопросы; при расхождении с прежними целевыми пунктами действует журнал, старый текст остаётся историей того решения/реализации.

| Файл | Роль | Актуальность |
|---|---|---|
| `decisions/omp-discussion-2026-11-29.md` | решения обсуждения `arag`/OMP, отложенное и открытые вопросы; статические расхождения с кодом | обновляется при новом решении или закрытии вопроса |

## Предложения и проекты

Не нормативны, пока решение не внесено в `decisions/architecture-decisions.md`.

| Файл | Тема |
|---|---|
| `contracts/provider-mcp-contract.md` | provider и MCP: контракт интеграции |
| `contracts/execution-contract.md` | исполнение инструментов, admission и границы эффекта |
| `contracts/cross-os-exec-pipeline.md` | кросс-платформенный пайплайн изоляции/запуска команд (`pi-sys::exec`, Linux/Android/macOS/Windows) (2026-11-27) |
| `architecture/minimal-agent-router.md` | минимальный агент v0 с роутером: `crates/aragent-engine`+`crates/aragent-android`, `android/agent-app`, JSONL на сессию, tools, router adapter, инварианты (проект, 2026-12-21; актуальность 2026-12-27 — один CI `android-apk.yml`) |
| `architecture/minimal-agent-router-implementation.md` | минимальная реализация v0: точечные изменения, новые крейты/модуль, протокол/JNI/UI/CI, тесты и открытые решения (проект, 2026-12-21; §14 — живой журнал, актуальность 2026-12-27) |
| `architecture/improvement-roadmap-vs-original.md` | дорожная карта улучшений vs OMP TS: батчи I–IV (корректность/инструменты/perf/условные фичи), YAGNI-reject список (проект, 2026-12-23) |
| `status/agent-registry.md` | реестр всех субагентов и ревьюеров проекта с коммитами и вердиктами (обновлён 2026-12-27) |
| `status/pr15-pr23-implementation-summary.md` | сводка реализации PR 1.5 → PR 2.3: baseline-аудит на `7247eb86` + обновление после PR 2.3 engine (`bd3870a9`, `d444a7206f`, `c9a759b8c5`, docs/fixes; review/push pending) — коммиты, поведение, тесты, контракты, in-progress и проверенные пробелы (2026-12-27) |
| `status/pr23-pre-merge-re-audit.md` | re-audit утверждений ревью перед merge PR 2.3: HookPipeline × parallel batches, ValidatedCall validate-once vs typed parse-once, tag/BOM/schema seams, rollback edge cases, process/hygiene и требуемые правки плана (аудит ScoutPr23Audit, 2026-12-27) |
| `status/opencode-settings-analysis.md` | разбор страницы настроек OpenCode web (`localhost:4096`, проход 2 по публичным `i18n/ru.json`, `split-manifest.json`, JS-чанкам, `boot.js`): табы, секции, поля, дефолты, сохранение/API и релевантность rust-agent (ScoutOpenCodeSettings, 2026-12-27) |
| `status/patterns.md` | конвенции кода и UI: токены/типографика/форматтеры, ошибки/unwrap/логирование, usage-семантика (2026-12-27) |
| `status/chat-containers-unification.md` | унификация контейнеров чата: плоская модель тул-блоков (`UnifiedBlockCard(bordered=false)`), прямой левый рельс 2dp, `LocalBlockMaxHeight`, статусные контуры, вертикальные полосы и палитра `AragentStripeColors`, правила read/edit/ask (включая «Свой вариант…» и `hint`)/todo/thinking и ответов агента; **UI polish 2026-12-27 (цель, in progress): Output/Diff — `RoundedCornerShape(8.dp)` на всех углах + padding 10dp×8dp, `BlockMaxHeight=300dp`, viewer Read-всегда+overflow с badge backdrop, шапки без двоеточия, unified display names (`Web search`, `AST grep`, `AST edit`), staged chip без output-рейла, plain write без diff, compact gutter, стабильный contentPadding/FAB**; reference-прототип `docs/Chat Containers Interactive Prototype.html` (служебный хром прототипа не переносится, `apply_patch` — это Edit multi-file); инвентарь compact facts; бэкенд-разрывы read/bash/edit по OMP TS; **реализация UI/бэкенда подтверждена через `e15c346c`, остаточные разрывы и открытые вопросы — §2/§3.4** |
| `status/edit-modes-design.md` | проект всех режимов `edit` (replace/patch/hashline/apply_patch/sloppy), корректировка model-facing typed схем (`old_string/new_string`, `apply_patch{input}`), details, задел `edit.mode` для будущих settings без auto-routing/fallback и справочный роутинг по семействам моделей (обновлён 2026-12-27); **D6 решён: `apply_patch {input}` канонический + постоянный `patch` алиас (ровно один ключ), реализовано в PR 2.3; D1 = OMP-compatible xxh32**; **hashline — полный порт OMP TS 18.1.5 (Option B, block ops через одобренный `pi-ast`), in progress/not landed, seen-line wiring PR 2.5 fail-closed (2026-12-27)** |
| `status/omp-hashline-reuse-decision.md` | решение Reuse-First Gate по hashline (PR 2.3): **Option B, полный порт** — чистые источники + тесты в `edit_core` по свежему OMP TS `@oh-my-pi/hashline` **18.1.5** (authority; `~/tmp/omp2-blyzer` — только cross-check, официальный 19.8.14 доступен как Rust-rewrite reference) вместо зависимости от `omp-edit`; block ops — через одобренную зависимость `pi-ast` (реальный `block_range_at`), v1 `PUT >0` удалён в пользу `<1` head; атрибуция — root LICENSE (три держателя) + per-file headers + `THIRD-PARTY-NOTICES.txt`; snapshot-store read-side wiring — PR 2.5 (до него явная fail-closed ошибка seen-line guard); **реализация in progress, review pending, not landed (2026-12-27)** |
| `status/router-cpa-update-2026-12-27.md` | CPA `v8.1.17 → v8.1.38` (go.mod/go.sum/prepare-cpa.sh, 6 патчей применились, `moego alpha.6`, scout-вердикт «patch content не меняется», `convertModelToMap` всё ещё без cost/thinking/modalities) + worktree router model refresh/retry и SSE token/usage нормализация; открытые P2 находки `RevRouterFresh` (in progress, не landed) |
| `status/file-icons-research.md` | ресерч file/language иконок: OMP TS path→language→glyph (special basenames, final extension, case-insensitive, default/directory), пакеты (Material Icon Theme MIT — рекомендуемый, Catppuccin MIT, vscode-icons CC BY-SA artwork — avoid, Devicon/Codicons/Seti), план интеграции FileIcons.kt и точки потребления; код не начат |
| `status/subagent-portability-analysis.md` | ресерч переносимости subagents (Wave 4, PR 4.7): OMP TS executor / Rust pi-agent closure boundary-риск, Reuse-First Gate (порт только малых pure-алгоритмов), рекомендация B — вынести `ArtifactStore` + read-only `TaskTool` core после Wave 2, остальное после 4.1–4.6; требует одобрения пользователя |
| `status/review-registry.md` | сводный реестр находок аудита (2026-12-25): crates/aragent-engine, crates/aragent-android, crates/pi-shell, android/agent-app + core/{ui,router-ui,nativebridge}, android/core/chat-ui, legacy android/feature | обновляется при закрытии находки |
| `status/large-work-plan.md` | план крупных работ по отложенному бэклогу (потоки L1–L11, зависимости, файлы, приёмка, открытые решения) для передачи агентам (2026-12-25) | обновляется при старте/закрытии пакета |
| `status/consolidated-audit-and-research.md` | сводный аудит и ресерч для planner: текущий батч, double-pass OMP TS по четырём решениям, legacy split-brain, security audit, глобальный ресерч-бэклог (2026-12-25) | обновляется при завершении аудитов/решений |
| `status/deferred-implementation-plan.md` | план PlannerGlobalPlan по волнам A–C (Gate 0, D2/D3 финальные, D4/legacy B+, старые сессии, шесть швов, критический путь и открытые решения) (обновлён 2026-12-27) | обновляется по мере закрытия пакетов/CI |
| `status/eval-magics-decision-brief.md` | бриф решения D2 по shell-магикам eval на Android/Termux: варианты, временный baseline полного Deny; **решение принято: D2=A (2026-12-26), §6; тело §2–4 — исторический снимок** | обновляется при новом решении |
| `status/read-offset-decision-brief.md` | бриф решения D3 по базе `read.offset` и селекторам строк: варианты, временный baseline строгой 1-based семантики; **решение принято: D3=C (2026-12-26), §6; тело §2–4 — исторический снимок** | обновляется при новом решении |
| `status/unified-continuation-plan.md` | поэтапный план Волн 1.5 → 4: Core Hardening, Linux Env на `fastproot`, целевой срез OMP; режим работы, зафиксированные решения (роли, `HookPipeline`, `Hashline`, память, rewind-checkpoints, Agent Hub, FGS/сеть, `fastproot` контракт), Reuse-First Gate и Chat UI polish (решения 2026-12-27), архитектурные границы и PR-гейты; PR 1.5 закрыт на `f431a3a3` (2026-12-27, базовая точка `bd8e259ec6`); **2026-12-27 worktree batch status: PR 2.3 full port/edit_variants parity, CPA v8.1.38 + router token work, UI polish/streaming/status bar/picker, subagents/file-icons research — uncommitted, review/CI pending** | обновляется при закрытии PR |

## Архив вне git

2026-12-23: архивный корпус (исследования 2026-11-05/06/27, замороженные проекты и снимки статуса) вынесен из репозитория в `$HOME/rust-agent-docs-archive` с сохранением исходной структуры каталогов (`archive/`, `architecture/`, `status/`, `decisions/`, `specs/`). В git остаются только документы, прямо используемые при разработке; архив не обновляется и не является источником требований. Ссылки на архивные файлы в живых документах оформлены plain-text пометкой «архив вне git».

2026-12-27: после проверки актуальности в архив вне git перенесены устаревшие документы: `Chat Containers Interactive Prototype (1).html`, `architecture/design-patterns.md`, `architecture/decomposition-optimization-plan.md`, `architecture/modular-reuse-blueprint.md`, `architecture/android-apk-agent-design.md`, `status/android-apk-agent-plan.md`, `status/ui-text-scheme-plan.md`, `status/container-visual-mockups.{html,svg}`, `status/engine-review-chunk-02bc.md`, `status/engine-review-chunk-03.md`, `status/ui-review-chunk-04.md`. Актуальные UI-нормы — `status/chat-containers-unification.md` и `docs/Chat Containers Interactive Prototype.html`; план работ — `status/unified-continuation-plan.md`.

## Правила обновления

- Статус среза меняется только в плане; решение — только в решениях.
- Целевое решение пользователя из обсуждения — в журнал; оно не становится описанием реализованного поведения.
- Фактическое состояние подтверждают только код и тесты; старые нормативные документы и исторические тексты не стираются и не переписываются как факты.
- Состояние HEAD/CI фиксируется в git log и §14 минимального пакета; отдельный снимок статуса не ведётся.
- Старые исследования не переписываются; новое состояние оформляется решением или срезом плана.
- Удалённые документы не восстанавливаются из истории молча: замена указывается в решении.
