---
title: "OMP 19.8.14 settings UI catalog — concise reference (2026-12-27)"
kind: status
status: historical
date: 2026-12-27
updated: 2026-12-27
domain: android
---

# OMP 19.8.14 settings UI — concise reference

Source: full catalog extraction `~/tmp/omp-settings-ui-19.8.14.md`
(191 KB, **not copied wholesale** — per-key tables stay there) from the
Termux-fork slice: upstream `can1357/oh-my-pi` 19.8.14
(slice commit `3766207235cff9469925705895436938820722e6` recorded in the
source report; official tag identity `b5d5c078…` — see
`omp-ts-version-diff-2026-12-27.md`) + Android patches
`android/patches/01..05`; catalog produced by executing the registry
(`orderedSettings()` → `createSettingsHost()` → `getAllSettingDefs()` /
`getSettingsForTab()`, `packages/coding-agent/src/config/settings-defs.ts`,
window `src/ui/overlays/settings/settings.tsx`).

Consumer-side counterpart: `opencode-settings-analysis.md` (OpenCode web
settings page). This doc is the *producer* registry model; that one is a
consumer UI surface.

## Catalog summary

| Metric | Count |
|---|---|
| Registered settings | **728** |
| With UI metadata (`ui`) | 549 |
| Actually built in UI (`getAllSettingDefs`) | **510** |
| Conditionally hidden rows (`condition` predicates) | 67 |
| With a `warning` | 1 |
| No UI (config/CLI/internal only) | 179 |
| UI metadata dropped by type rules | 39 |

Tabs render in `SETTING_TABS` order; the `/settings` window also has a
separate **Installed** plugins page outside the tabs:

| # | Tab | Sections | Settings | Covers |
|---|---|---|---|---|
| 1 | `appearance` | 5 | 63 | theme, composer, status line, transcript |
| 2 | `model` | 7 | 64 | thinking, sampling, prompt, retries, helper models |
| 3 | `interaction` | 12 | 76 | input, approvals, notifications, speech, startup |
| 4 | `context` | 4 | 34 | what the model sees, compaction |
| 5 | `memory` | 5 | 34 | cross-session memory + backends |
| 6 | `files` | 4 | 27 | read/summarize/edit, LSP |
| 7 | `shell` | 2 | 14 | bash tool, eval runtimes |
| 8 | `tools` | 15 | 92 | tool availability/limits, external integrations |
| 9 | `tasks` | 4 | 47 | modes, subagents, isolation, commands |
| 10 | `providers` | 6 | 59 | services, protocols, timeouts, privacy |

## Catalog mechanics worth mirroring

- **Controls:** `switch` (bool), `cycle` (enum by Enter), `choice`
  (submenu), `number / choice` (numeric submenu with steppers),
  `text` / `text (secret)` / `text (JSON)`, `multi` / `multi (ordered)`
  (toggle list), `provider limits` (dedicated `Edit…` editor).
- **Conditional visibility (67 rows):** predicates include feature
  gates (`advisorEnabled`, `autolearnActive`, `hindsightActive`,
  `mnemopiActive`, `composerPredictionsEnabled`), thinking
  (`autoThinkingActive` ⇔ `defaultThinkingLevel = auto`), platform/
  capability (`macOS`, `nativeRendering`, `hasImageProtocol`), and
  **provenance** gates (`lspLocalBinariesNotProject`,
  `contextFilesExtraNotProject`, `perCallModelAllowNotProject`, …).
  A false predicate removes the row from both rendering *and* search.
- **Dynamic option lists** are resolved at catalog build time, not
  static enums: `theme.dark`/`theme.light` via `listThemes()`,
  `composer.shape`, `todo.backend`, live input/output devices,
  `defaultThinkingLevel` (session levels; unknown level label = value),
  and `providers.maxInFlightRequests` via a per-provider editor fed by
  the session's `getAvailableModels()`.
- **Env overrides are surfaced:** a setting with `envName` gets a UI
  note that the env var overrides it.
- **Excluded rows (Appendices A/B of the source, not reproduced):**
  39 settings whose UI metadata is dropped by `entryToSettingDef`
  type rules (numbers without option steps, arrays without
  options/JSON editor — config/CLI only), and 179 registered settings
  with no `ui` metadata at all (config/CLI/internal, e.g. `auth.*`).

## Relevance to rust-agent PR 4.6 (decisions in `unified-continuation-plan.md`)

PR 4.6 fixes: catalog-driven `Settings` via JSON-RPC
(`settings.catalog` / `settings.set` in `IAgentService.request`, live
reload in `AppHost`), DataStore for UI prefs, Keystore write-only
secrets, **expert mode**, **Global/Project scopes**, `aragent://` deep
links. Consequences drawn from the OMP catalog above:

- **Expert mode is a visibility contract, not a theme:** OMP hides
  67 conditional + 39 type-dropped + 179 no-UI keys from the default
  surface. Our default Settings surface should likewise render only
  the basic catalog subset; expert keys appear only behind the expert
  toggle (and only non-secret ones are ever returned in catalog
  values).
- **Scopes need provenance in the catalog:** OMP's `*NotProject`
  predicates show rows whose *effective* value differs by provenance.
  `settings.catalog` entries should carry scope (global/project) +
  provenance/override source (incl. env vars, per OMP's env note) so
  the UI can show "set at project level" instead of silently editing
  the wrong layer.
- **Secret entries are write-only:** the `text (secret)` control type
  is the model — `settings.set` accepts, `settings.catalog` never
  returns secret values (Keystore-backed, per PR 4.6).
- **Options can be dynamic:** themes, devices, thinking levels, and
  per-provider limits are resolved per session — the catalog format
  needs dynamic option lists (and a limits-editor pattern), not only
  static enums.
- **JSON-typed settings** (`text (JSON)`) cover advisor/rules/TTSR
  style config; the catalog needs a validated-JSON control rather
  than free text.

Full per-key tables (labels, keys, controls, defaults, choices,
conditions, env vars per tab) remain in
`~/tmp/omp-settings-ui-19.8.14.md`; import a slice into docs only when
a specific setting family is scheduled.
