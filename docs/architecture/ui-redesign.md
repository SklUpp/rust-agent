---
title: "Android UI redesign wave — study, contract, lanes"
kind: architecture
status: active
date: 2026-12-09
updated: 2026-12-10
domain: android
---

# Android UI redesign wave — study, contract, lanes

Date: 2026-12-09. Scope: every Android screen, list, sheet, dialog and shared
component. Status: implemented and CI-verified (2026-12-10).

## 1. Grounding (what the redesign is based on)

- Material 3 adaptive navigation and panes: `NavigationSuiteScaffold`
  (`androidx.compose.material3:material3-adaptive-navigation-suite`, 1.5.0),
  `currentWindowAdaptiveInfoV2()`, `ListDetailPaneScaffold` +
  `rememberListDetailPaneScaffoldNavigator`, `calculatePaneScaffoldDirective`
  (`androidx.compose.material3.adaptive:{adaptive,adaptive-layout,adaptive-navigation}`,
  1.3.0). All artifacts are BOM-managed by `composeBom 2026.12.00`;
  adaptive `minSdk` is 23 so our `minSdk 26` is safe.
  <https://developer.android.com/develop/adaptive-apps/guides/build-adaptive-navigation>,
  <https://developer.android.com/develop/adaptive-apps/guides/use-window-size-classes>
- Edge-to-edge is opt-in below `targetSdk 35`: we call `enableEdgeToEdge()` and
  consume `WindowInsets.safeDrawing`/`ime` ourselves.
  <https://developer.android.com/develop/ui/compose/system/setup-e2e>,
  <https://developer.android.com/develop/ui/compose/system/insets>
- Predictive back: in-app transitions come from Navigation Compose 2.10
  (`predictivePopEnterTransition`/`predictivePopExitTransition`); the
  `enableOnBackInvokedCallback` manifest flag is ignored below API 33 and must
  never be used to intercept back at the root activity.
  <https://developer.android.com/codelabs/predictive-back>
- Lazy lists: stable, Bundle-saveable `key` on every dynamic item and
  `contentType` on every heterogeneous list; never collect shared state inside
  item content; hoist reads out of the lazy scope.
  <https://developer.android.com/develop/ui/compose/performance/bestpractices>
- Stability: strong skipping is on by default with Kotlin 2.4; do not blanket
  `@Immutable` models that hold collections.
  <https://developer.android.com/develop/ui/compose/performance/stability/strongskipping>
- Baseline profiles: `androidx.baselineprofile` plugin + `com.android.test`
  producer module + `profileinstaller 1.4.1`; generation needs a Gradle host
  and an API 29+ device/emulator, so it stays a manual/CI-dispatch job.
  <https://developer.android.com/topic/performance/baselineprofiles/overview>
- Original `omp` conventions (transcript: `agent://omp-ui-reference`): token
  theme (`ThemeColor`/`ThemeBg`), one status line under the composer, tool
  cards with state colours (pending/success/error), middle-dot metadata,
  sentence-case labels, empty-state wording (`No sessions found`), pinned error
  banner above the editor. Android mirrors the information architecture and
  wording, not the terminal glyphs.

## 2. Current debt (from `agent://android-ui-inventory`)

- Root-level `chatState/projectsState/routerState` collection recomposes the
  whole shell per streamed token (`AppNavHost.kt:136-138`).
- No string resources; zero `semantics`/`Role`; many 22–32 dp icon targets.
- IME handled only in the chat composer; other text fields and dialogs are
  covered by the keyboard. Chat also risks a double bottom inset.
- Unbounded `forEach` headers (`SubagentsBar`, `TodoTrackerBanner`, sessions
  branch points) and a non-wrapping `ChatContextBar`/router control row.
- Missing loading/error states: settings catalog swallowed, inspector has none,
  sessions list has none, WebView renderer crash remounts silently.
- Per-recomposition work: log `joinToString`, settings re-filtering,
  `visibleSessions` sorting on every read; logs list lacks keys.
- Four pill implementations, two action-row implementations, duplicated
  `formatTokens`/URL openers; `ModeChipRow` is dead code.

## 3. Token and component contract (`:core:ui`, frozen for this wave)

`Tokens.kt`: `AragentSpacing` (hairline 1dp, xxs 2, xs 4, sm 8, md 12, lg 16,
xl 24, xxl 32) via `AragentSpacingTokens`; `AragentDimens` (`touchTarget 48`,
`row 56`, `chip 32`, `rail 84`, `readingWidth 760`, `mediumBreakpoint 600`,
`expandedBreakpoint 840`) via `AragentDimensTokens`.

`Components.kt`: `AragentPill`, `StatusDot`, `SectionHeader`, `ListRowItem`,
`ActionRow`, `ErrorStateCard`, `LoadingRow`, `ScrollableChipRow`.

`Formatters.kt`: `formatTokens`, `formatCost`, `formatElapsed`, `formatPercent`.

Rules: screens must not introduce new pill/action/empty/error/loading variants;
dimensions come from the tokens; every interactive leaf reaches
`AragentDimensTokens.touchTarget` and declares a `Role`; icon-only buttons carry
a `contentDescription`; the only permitted `:core:ui` edit outside the owner is
`RichContent.kt` (lane B, markdown parse caching).

## 4. Lanes (disjoint file ownership, isolated worktrees)

- **A — shell and settings** (`android/app/**`): edge-to-edge + insets + IME,
  `NavigationSuiteScaffold` via `currentWindowAdaptiveInfoV2()`, scoped state
  collection, adaptive settings sheet, catalog/inspector loading + error
  states, log list keys/content-type and memoised export text, nav transitions,
  deep links (`aragent://…`), strings for the shell and settings.
- **B — chat** (`android/feature/chat/**` + `core/ui/RichContent.kt`): split the
  4462-line screen into timeline/composer/sheets/errors/tool-cards files, keyed
  and content-typed lists everywhere, markdown parse caching, provider-error
  card (429/quota with Retry/Switch model, raw detail collapsed), capped and
  scrollable banners, 48 dp controls with semantics, model-picker loading,
  stats skeleton, queue/retry wording aligned with `omp`.
- **C — projects and sessions** (`android/feature/projects/**`,
  `android/feature/sessions/**`): list-detail panes on medium/expanded, sticky
  status/error rows, memoised session filtering, lazy branch points, preview
  loading/error, share/export through the app `FileProvider`, 48 dp targets,
  strings.
- **D — router** (`android/feature/router/**`): inset-correct WebView shell,
  wrapping control band, renderer-crash error state with retry, page-progress
  and dark-mode handling, 48 dp controls, strings; `RouterUrlGuard` semantics
  frozen (tests must keep passing).

## 4.1 Decisions taken after study

- M3/platform conventions are the primary authority; the upstream agent UI is a
  secondary reference for information architecture, wording and semantic colour
  roles. Terminal glyph fidelity is intentionally dropped on touch screens.
- Theme: static brand schemes by default (`system`/`light`/`dark`), `dynamic`
  (wallpaper) is an explicit fourth mode; extended roles live in
  `LocalAragentColors`, mono styles in `AragentMono`.
- Panes: token breakpoints (600/840 dp) with verified APIs; experimental
  `ListDetailPaneScaffold` is deferred until its artifact is available for API
  grounding (no local dependency cache).
- Deep links: destination routing (`aragent://chat|projects|sessions|router`,
  `aragent://settings?tab=…`) with `launchMode="singleTop"`; per-session links
  are deferred.
- Share/export uses the app `FileProvider` (`${applicationId}.files`,
  files+cache roots); SAF export stays.

## 4.2 Profiling tooling (opt-in)

`android/benchmark` (`com.android.test` + `androidx.baselineprofile` 1.5.0,
macrobenchmark 1.5.0, uiautomator) is included only with
`-PbaselineProfile=true`, so the normal 7-job CI never resolves or applies the
profiling plugins. It ships a `BaselineProfileGenerator` (cold start + first
chat frame) and a `StartupBenchmark`.

Generate a profile on an API 29+ device/emulator **after** staging the native
libraries exactly like `build-android-apk` does (`libaragent.so`,
`librouter.so`, eval runtimes, `python314.zip`):

```bash
cd android && ./gradlew :benchmark:generateBenchmarkBaselineProfile -PbaselineProfile=true
./gradlew :benchmark:connectedBenchmarkAndroidTest -PbaselineProfile=true
```

The generated `app/src/main/baseline-prof.txt` is consumed by
`androidx.profileinstaller` and shipped inside the APK. Device time is the
limitation: generation cannot run in the default GitHub job because `:app`
needs the native libraries staged by the other workflows.

### 4.3 Verification budget (Termux)

Phone-side checks stay low-load: no Gradle/cargo/go builds; `nice -n 10` on every
command; a single compiler invocation at a time; `kotlinc` over the touched files
only; JVM harnesses limited to `-Xmx512m`, single-threaded; a check is not
re-run when no code changed. Heavier verification is CI's job.

## 5. Verification

- Each lane: parse/format its Kotlin with `kotlinc -no-stdlib -no-reflect`
  (syntax only; one invocation at a time, touched files only, `nice -n 10`), keep or add pure-JVM unit tests for extracted logic
  (error parsing, deep-link parsing, filtering), and report exact checks.
- Parent: independent `reviewer` per lane, integration onto `feat/android-apk`,
  then `.github/workflows/android-apk.yml` (`android-unit-tests` compiles every
  module) plus `docs-lint`. No local Gradle builds.
- Baseline profile module + profiling CI job land after the four lanes.

## 6. Outcome (2026-12-10)

All four lanes were built in isolated worktrees, reviewed by an independent
`reviewer` per lane, fixed in the originating lane, re-reviewed to PASS, and
merged onto `feat/android-apk`. CI `48386295828` is green (7/7: Rust host
tests, 16 KB `libaragent.so`/`librouter.so`, Go router with `/v0`+`/v8`
management logs, CPython+QuickJS eval runtimes, Android JVM unit tests, D83
license gate, debug+release APK build); `docs-lint` `48386295664` is green.

Lane commits (parents in merge order):

- A — shell/settings: `5a3bfc8`, `b683d07`, `25a0cfc`, `2b36363`, `756e075`,
  `9c7badd` (adaptive `NavigationSuiteScaffold`, scoped state, deep links,
  adaptive settings sheet, catalog/inspector error+retry, plural resources).
- B — chat: `c276a1c`, `92711e1`, `1ac7b34`, `bfbfedb`, `59c7f9f`, `42e5a3c`
  (split screen, markdown parse/inline caches with CR-safe block boundaries,
  provider-error card + parser, lazy keys/content types, string resources).
- C — projects/sessions: `a4ff3a7`, `0f4e1aa`, `ee67f59`, `4f30b9e`, `3d7208d`
  (token-based panes, sticky headers, memoised filtering, preview states,
  FileProvider sharing gated on the export's owning session, strings/tests).
- D — router: `561ac32`, `99493ed` (inset-correct WebView shell, failure state
  machine, hoisted progress, guarded dark mode, explicit panel theme
  preservation, status parser + tests, strings).

Reviewer-confirmed limits: compile safety was checked statically against the
pinned AndroidX artifacts (no Gradle build on Termux); device/visual
verification was not performed in this wave, and no screenshots were supplied.
APK installation still requires explicit approval.
