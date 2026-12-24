---
title: "Реестр агентов проекта"
kind: status
status: active
date: 2026-12-22
updated: 2026-12-23
domain: core
---

# Реестр агентов

Агент — краткая задача. Транскрипт каждого: `history://<имя>`.

## Исследования (scout, read-only)

| Агент | Задача |
|---|---|
| BackendUiAudit | Аудит backend/UI |
| SteerAndRestore | Steer в ход + восстановление черновика |
| ParallelReadOnlyTools | Параллельные read-only инструменты |
| CpaModelsPassthrough | CPA `/v1/models` pass-through |
| ToolElapsedTimes | Время инструментов в заголовках |
| ToolUpdateWiring | Стриминг вывода bash (`tool.update`) |
| QueueVisibility | Видимость очереди |
| HeaderCorruptListing | Corrupt-сессии в листинге |
| ToolImages | Картинки из details в UI |
| ContextAssemblyDepth | Сборка контекста |
| ModelMetadataPicker | Метаданные моделей в пикере |
| UsageDepth | TTFT/длительности/cache-split |
| StreamingToolArgs | Стриминг аргументов инструментов |
| RewindImpl | Rewind сессии |
| CompactionImpl | Компакция контекста |
| AttachmentsImpl | Вложения в промптах |
| ToolsSlice2 | web_search/ask/ast_edit/eval (срез 2) |
| MistySilverfish | eval без python3 (PATH); diff в `edit` |
| UnusualOtter | Показ инструментов vs OMP TS |
| UnawareTurtle | Логи CPA-роутера, жизненный цикл и ключ |
| ViciousGazelle | Подсчёт in/out/cache от SSE до футера |
| TragicSparrow | Префикс контекста, волатильность кэша, происхождение |
| CourageousBobcat | Глубина инструментов vs OMP TS |
| PowerfulWoodpecker | Глубина ядра/сессий (компакция, журнал) |
| CuddlyShrew | Вложенность инструментов OMP, шов для движка |
| PastViper | Модульное переиспользование в OSS |
| SlightSailfish | Расширяемость OMP изнутри |
| StillChimpanzee | Трасса diff в `edit` |
| SocialistKoi | Отступы/плотность UI vs OMP |
| MuteSilkworm | Дублирование аргументов/текстов в UI |
| ColdDonkey | Учёт кэша (B1–B6) |
| AestheticMarmot | eval python в standalone APK |
| HiddenLion | Монолиты движка, швы декомпозиции |
| AdverseSquirrel | Perf hot paths |
| CoolFalcon | Декомпозиция UI/VM/router/store |
| UnconsciousSawfish | Карта архитектуры ours vs OMP TS |
| PainfulGuan | Легаси-паттерны pi-agent/aragent/omp2 |
| PetiteEarwig | Инвентаризация легаси для удаления |
| OuterAlligator | Улучшения loop/context/compaction vs OMP |
| NorthernJay | Улучшения инструментов vs OMP |
| EducationalFlamingo | Улучшения wire/providers vs OMP ai |
| CivilKrill | Улучшения сессий/хранилища vs OMP |
| FederalHawk | Улучшения UI vs OMP TUI |
| DistantCricket | Остаточные оптимизации (perf) |
| VagueHorse | Аудит документации (структура/содержание/сетевые паттерны) |
| CardsAudit | Аудит карточек/футера: паддинги, раскрытие, скролл, размеры, diff |
| TokensAudit | Свежий аудит токенов in/out/cache vs OMP (B1–B6) |
| StyleResearch | Нормы M3/Compose из официальных источников |
| ThemeInventory | Инвентарь темы/токенов/литералов по android-проекту |
| BackendPatterns | Инвентарь паттернов бэкенда (ошибки, unwrap, логи) |
| RustStyleResearch | Rust API Guidelines/clippy чеклист |
| DetailedMockingbird | OpenCode web UI pattern inventory |
| ScoutDocsArch | Аудит актуальности §§1–13 implementation-документа и minimal-agent-router.md (2026-12-23) |
| ScoutDocsDecisions | Аудит architecture-decisions/implementation-plan/omp-discussion (2026-12-23) |
| ScoutDocsPatterns | Аудит patterns/ui-plan/registry/contracts/blueprint/decomposition/roadmap (2026-12-23) |
| OmpBlocksScout | OMP non-tool blocks taxonomy + execute/read merging evidence → ~/tmp/omp-blocks/research.md |
| UiPatternsAudit | UI duplication hotspots + unified template proposals P1–P14/V1–V8 → ~/tmp/ui-patterns-audit/report.md |

Ранние безымянные сессии (батчи 1–28): `AttractiveTakin`,
`DangerousPlatypus`, `FewCrow`, `OldWhippet`, `DefeatedFrog`,
`MuddyApe`, `UsefulTahr`, `MagnificentFish`, `OrganisationalReptile`,
`ConsciousCod`, `ConfusedDeer`, `GratefulFish`.

## Реализации (изолированные срезы)

| Агент | Задача |
|---|---|
| (slice) | Steer + восстановление черновика |
| (slice) | Параллельные read-only инструменты |
| (slice) | Время инструментов, стриминг bash, очередь, corrupt-листинг |
| (slice) | Картинки, сборка контекста, метаданные моделей |
| (slice) | CPA patch 0006 (модели) |
| (slice) | Стриминг аргументов инструментов |
| UsageDepth | Usage TTFT+attempt |
| (slice) | Rewind |
| (slice) | Компакция |
| (slice) | Вложения |
| (slice) | ToolsSlice2 (web_search/ask/ast/eval) |
| ResidentialBobcat | Показ инструментов, вариант A |
| ModernElk | Numbered diff в движке |
| SpareBobcat | pi-shell PATH + eval hint |
| ShallowMockingbird | Ключ роутера, Go fingerprint-restart |
| PotentialChimpanzee | Логи роутера (ротации, строки) |
| VitalTiglon | Батч A: корректность инструментов |
| MarxistFinch | Батч C: хранилище (журнал/meta/prompt-records) |
| StraightTurtle | Векторизация глифов |
| NarrowFirefly | Фиксы loop/context аудита |
| DueGull | Фиксы wire/SSE аудита |
| IntellectualCrow | Фиксы инструментов аудита |
| YawningBobolink | Фиксы журнала аудита |
| SaltyCaterpillar | Фиксы UI/VM аудита |
| UnhappyScorpion | Фиксы UI-ревью (epoch, rewind attachments, resync) |
| ArmedAnglerfish | Stale-batch non-delta drop |
| GrotesqueBoa | Снятие delta-exemption |
| GeneralHawk | Фиксы backend-ревью (6 пунктов) |
| CurvedPrawn | Diff в движке: `write` перезапись + `edit` fallback |
| SpontaneousSloth | Дедуп двухсекционный + трим отступов UI |
| AtomicHaddock | Eval: bundled python в APK + CI-стейджинг |
| CasualSquirrel | Фиксы учёта кэша B1–B6 |
| ShyMollusk | Collapsed diff preview (отменён, сделано родителем) |
| AbundantHalibut | Фаза 1: engine.rs → todo/diff/context_build/args |
| ExperiencedSole | Фаза 1: ports.rs → sanitize/history/folds |
| ClumsyRooster | Фаза 1: ToolPresentation.kt + JVM-тесты |
| LegalPig | Фаза 1: RichContent split |
| MutualPeacock | Удаление легаси S0+S1 (откачено) |
| SensitiveKite | Удаление легаси S2 Rust (откачено) |
| ZippyMacaw | Удаление легаси S3 Android (откачено) |
| (parent) | Collapsed diff preview; откат удаления легаси |
| UnacceptableQuail | Perf: sanitize-once, estimate без аллокаций, компакция |
| RepulsiveLemur | Разрез store.rs → journal/meta |
| RegulatoryVole | Разрез sse.rs → framing/accumulator/usage |
| ImpossibleCoral | VM-сплит: DraftStore/RewindController/AskCoordinator |
| NutritiousThrush | Фаза 2a: tool-реестр (read-only) + compaction.rs |
| RoyalPigeon | Фаза 2b: реестр мутирующих инструментов + generic xd:// |
| WhisperingPrawn | Фаза 3: декомпозиция run_turn → turn_loop.rs |
| ChronicWolverine | Perf: Cow-overlay ModelRequest (оценка/реализация) |
| SelectHornet | JVM-тесты DraftStore/RewindController |
| UiCardsFix | UI-долги: отступы, дифф-цифры, раскрытие группы, скролл-гейт, футер |
| TokensFix | Токены: B2/B3/B5 фиксы + B4 legacy, B1/B6a диагностика |
| StyleUnify | Унификация стиля UI (токены/типографика) и паттернов backend |
| ComposePrototypeImpl | Assembled prototype UI: icon actions, inline digest, context groups, jump pill |
| (parent) | Crash-fix grep regex, CI single-APK/crypto slimming, видимый и mockup-essence проходы UI |
| MockupWebA | Веб-мокапы с нуля A Ledger/B Sheet/C Console (`~/tmp/mockups-web/index.html`) |
| (parent) | Feedback-пакеты `3875d12`/`4d50e60`, Compose-мокапы, глубокий аудит и обновление документации (2026-12-23) |
| MockupWebB | Веб-мокапы v2 на основе текущего интерфейса по рекомендациям Compose/Kotlin (`~/tmp/mockups-web-v2/index.html`) |
| MockupElabA | Проработка мокапов v3→v4.3 по ревью и дизайн-фидбэку (`~/tmp/mockups-web-v4/`, NOTES.md) |
| MockupElabA-2 | Веб-мокапы v5 (adoption) → v6 (унификация карточек, spec U) + v6.1 исправления аннотаций (`~/tmp/mockups-web-v6/`, NOTES.md) |
| ResearchUiGuidesA / ResearchUiPriorArtA / CompareServeA | Исследование UI по гайдам Compose/M3 и prior art; сверка с OpenCode serve (`packages/desktop`) по исходникам (`~/tmp/ui-research/`) |
| (parent) | UI adoption `a1880b8`, фиксы ревью `1b5aa49`/`5c5136e`, унификация карточек `026a174` (2026-12-23) |
| StudyExpandedA / ExpandUnifyA | Исследование единой expanded-раскладки карточек и реализация Target/Facts/Payload/Body (`06aaaa7`, `46d30aa`) |
| StudyOcWebA / StudyOcMobileA | Полное UI-исследование opencode (web преимущественно) и opencode-mobile-next: addendum'ы покрытия (`~/tmp/ui-research/opencode-web.md`, `opencode-mobile-next.md`) |
| Round2ImplA | Uniformity round 2: facts values-only, body dedupe, одна кнопка composer, ↑/↓ футер, trim ApprovalCard (`041ef4d`) |
| MockupElabA-2 (v7–v8) | Мокапы v7 (unified expanded) → v8 (round 2: collapsed strict, values-only facts, single-face composer, ↑/↓, trimmed approval) |
| AdoptCardsA / AdoptApprovalA / AdoptPickerA | Research adoption раунд (все пакеты по выбору пользователя): header facts/gap-folding/tail-keep/shimmer/fold; approval stack + очередь AskCoordinator; picker favorites/sessions grouping/connection kinds |
| ClosureCardsA / ClosureApprovalA | Requirements closure: плоский digest-список инструментов + inline-раскрытие, collapsed edit без строк, eval-title/diff full-view; Stopped kind + approval receipt (`f7f132b`, `af5216c`, merge `0bebafd`) |
| FixRoundA | Fix-раунд по QA с устройства: 48dp-шапки, digest группы без вложенности, статус без дублей, отмена ×1, Ask auto-expand, нейтральные заголовки, xd-имена, разделители `\|`, diff в конец edit |
| MockupElabA-2 (v9–v10) | Мокапы v9 (research adoption) → v10 (requirements closure: flat digest, header-only collapsed, diff full-view, approval receipt) |
| DigestFlatA / HeaderDiffEndA | Плоский digest без группировки/автораскрытия; diff-stats в конец заголовка |
| QaFollowA | QA followup: copy/chevron removal, todo header dedupe, gathered-context rename removed, completed file segments, composer flattened |
| FixRoundB | Fix wave: todo failure-target, grouped todo labels, TalkBack stateDescription, eval title-only naming, realtime running elapsed |
| UiAskA | UI wave 1: Ask pinned buttons, clearFocus, markdown-strip options, ask haptic |
| UiCardsA | UI wave 2: ast_edit single diff + Proposed, todo progress rows hidden, elapsed<1s omitted, diff icon in header, inner borders off |
| UiFeedA | UI wave 3: scroll pill hysteresis+End, todo bar in flow, message copy removed, footer tokens to details, model prefix strip, table full-view, haptics |
| MockupElabA-6 | Mockup v16 three-variant comparison (his Calm / ours v15 / hybrid); user picked hybrid |
| MockupElabA-7 | Mockup v17: hybrid rolled into full current mockup |
| UiPolishA | Polish: block-shaped ripple clips, fold fade sync, per-tool+aggregate status indicators, blended composer, digest list container tone |
| RevertPackA | Reversals: footer tokens restored, tool ms elapsed restored, thinking bg removed, user bubble extended bg + 48dp min height |
| ApprovalFixA | Agent-feedback fixes: tonal Allow, live-row dedupe, needs-you warning, SessionInfo compact, diff line numbers + wrap toggle (approval one-at-a-time and steer-clear verified OK in code) |
| ThinkStartupA | Startup availability gate removed (fire-and-forget router start); thinking opens from start, tinted block, think header italic |
| IndicatorEndA | Indicators moved to header end; nested unfinished dimmed; user bubble full-width default height; approval warning tint; sessions/info tone-only cards |
| StreamDockA | Streaming dock at bottom + stick state machine; RCA-proven scroll-yank chain |
| QaCardsA | QA batch slice A: borderless card fills, digest live-name/final header, cache always in footer, glob hidden fact off, grep highlight yellow, body end padding |
| QaShellA | QA batch slice B: actions segmentation by assistant text, single-action plain card, user bubble wrap/85%/min48, LiveStatusRow removed, top-bar session title, composer scrim, focus-only outline, slim status bar, thinking merge+stripes |
| ThemeAmoledA | AMOLED dark neutral ramp (pure black), semantic/brand colors preserved |
| MockupElabA-14 | Mockup v24: QA batch + AMOLED, live actions header, segmented lists, cache 0, thinking stripes |
| HeadersPillsA | Headers/pills/states: bold name only + colon formats, name-state accent (success normal, no green), per-tool indicators removed (digest aggregate kept), contour time pill on cards/digest/children, body indent sm<md, todo body states + dedent |
| MockupElabA-15 | Mockup v26: completed QA feature set (incl. phone 8 approval queue), implemented-state reference |
| MockupElabA-16 | Mockups v27 (superseded — muddled per user) → v28 clean before/after unification pairs built from v26 base |
| ColorStripesA | Colored highlight bgs → black-shade fills + 3dp left stripes in semantic color (diff rows, grep span exception, approval receipt, error/context banners, composer stop); shared LeftStripe component |
| PillBottomA | Time pill to bottom-left contour (10dp straddle); digest header block-expand button removed, tap-to-toggle + chevron indicator |
| HeaderExpandA | Header-content expander button: only at header, only block-expanded && truncated; wraps full header pushing body; EN/RU strings |
| TodoBarBtnA | Floating todo bar expand/collapse button: two-stroke chevron, summary <-> full list in bar, saveable state, visible only with >1 items |
| FixRound3A | ReviewerRound3A fix round: P0 compile+stripe layout, P2 logic (pending accent reachable, grep split, glob sentinel, todo op=done, RU plurals), P3 (name-span accent, dead helpers deleted), generated names removed from tool headers |
| FixTodoDoneA | F1 fix: todo args fallback gated on phases-array absence (re-done task renders DoneBefore, not DoneJustNow) + missing-key test |
| MonoSweepA | Remaining FontFamily.Monospace sites in core/ui + router-ui tokenized to AragentMono (feature/* legacy excluded) |
| UiQaShellB | Bubble standard (min48 centered), transparent composer dock, scrim 48dp away-from-bottom gradient, picker contour-only 2dp + no section labels |
| UiQaCardsB | Pills to header (children fixed), bash/grep formats (+skipped from engine trailer), AstEdit=Edit diff, thinking dividers no body stripes, Ask/Todo blank headers + todo counter/indent, header untruncate fix, footer spaces, feed spacing |
| PerfSelectA | Selection per-block containers (whole-turn lag fix), inline code neutral AragentMono spans |

## Ревьюеры (по областям)

| Агент | Задача |
|---|---|
| ApparentHedgehog | Ревью батчей 32–33, CPA, audit-remainder |
| BatchReviewer12 | Ревью audit-remainder |
| BatchReviewer013 | Ревью большого аудит-батча |
| BackendReviewerA | Ревью `crates/**` + `router-android` |
| UiReviewerA | Ревью `android/**` Kotlin |
| BroadAlligator | Ревью UI аудит-фиксов и пакета жалоб |
| MightyCarp | Ревью backend аудит-фиксов и пакета жалоб |
| FreshUiReview | Ревью UI-пакета: saver-блокер + scroll-gate P2 |
| FreshBackendReview | Ревью токен-пакета: usage P2/P3 |
| AttractiveLobster | Prototype package review: grep/rate-limit blockers |
| ReviewerFixRound | Ревью crash-fix + CI-слимминга (APPROVE-WITH-NITS, P3×2 закрыты до пуша) |
| ReviewerStackA | Ревью стека a236708..5657e04: P2 jump-target → фикс → re-review APPROVE |
| ReviewerFeedbackA | Ревью feedback-пакета 3875d12: REQUEST-CHANGES (скобки/гейтинг/Popup) → фикс 4d50e60 → APPROVE |
| ReviewerMockupB | Ревью веб-мокапов v2→v4.3: 3 раунда REQUEST-CHANGES → фиксы → APPROVE |
| ReviewerUiAdoptA | Ревью UI adoption + унификации `cc53d46..026a174`: 2 раунда REQUEST-CHANGES (P0×4, потеря статистики popup) → фиксы → APPROVE |
| ReviewerAdoptB | Ревью research adoption `82cd2ae..193ce5a`: REQUEST-CHANGES (2 лишние скобки ChatToolCards, Target-clipped, scroll picker) → фиксы следом |
| ReviewerCloseA | Ревью requirements closure `258c831..0834716`: REQUEST-CHANGES (eval-facts тест, receipt resets) → фиксы → APPROVE |
| ReviewerQaA | Ревью QA-батча+AMOLED `e80d3d1..41efaaf`: REQUEST-CHANGES (P0 скобка футера, P1 дубль первого тула дайджеста, P2 primary/обводки, P3 док/SelectionContainer) → фиксы `658c2b2..f09f5a3` → APPROVE |
| ReviewerRound3A | Round-3 range `f09f5a3..5cf6a98`: REQUEST-CHANGES (P0×5 compile/layout, P2×5, P3×8) → fixes `937a9e2`/`3dbe5f4` → delta re-review APPROVE-WITH-NITS (N1–N3 doc nits closed locally) |
