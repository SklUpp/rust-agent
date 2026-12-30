---
title: "Скауты архитектуры AppConfig целиком (CfgScoutOMP-2, CfgScoutCodex-2, CfgScoutClaudeOpenCode-2, CfgScoutGeminiGoose-2, CfgScoutLocal)"
kind: status
status: active
date: 2026-12-30
updated: 2026-12-30
domain: cross-platform
---

# Скауты архитектуры AppConfig — целиком, без переписывания

Read-only выходы пяти скаутов ресёрча перед Фазой 2.1 ATT-27 (HEAD d2594284, 2026-12-30; agent://CfgScoutOMP-2, agent://CfgScoutCodex-2, agent://CfgScoutClaudeOpenCode-2, agent://CfgScoutGeminiGoose-2, agent://CfgScoutLocal), записаны дословно программной копией read agent:// без редактуры. Первый запуск скаутов был остановлен владельцем; CfgScoutLocal успел завершиться в первом запуске и включён как есть.

## CfgScoutOMP-2 (agent://CfgScoutOMP-2)

# OMP settings deep-dive — evidence

Read-only. No edits/builds. Local `rust-agent` HEAD: `d2594284`
(*docs(plan): record ATT-27 phases 1-2 as Supplement 9*).

## Verified donors

| Clone | HEAD SHA | Branch / origin | License at that SHA |
|---|---|---|---|
| `~/omp-ts-latest` | `a5437f9f4403f4ea4347352bea1a2b22e7a82cd5` | `main`; `.git/logs/HEAD:1` clone from `https://github.com/can1357/oh-my-pi.git` | MIT — `LICENSE:1-21` (© 2025 Mario Zechner, © 2025-2026 Can Bölük, © 2026 Stencil Labs) |
| `~/tmp/omp2-src` | `2f92f3b5aa2035d21c9f016f9ff6350795e5685a` | `omp2`; same upstream URL (`.git/logs/HEAD:1`) | MIT — `LICENSE:1-21` (© 2026 Stencil Labs only) |

Paths below are relative to `~/omp-ts-latest` unless prefixed `omp2:`.
Key file sizes: `packages/coding-agent/src/config/settings.ts` **5,097 lines / 213.5 KB**;
`…/config/registry.ts` 1,072 lines; `…/config/settings-defs.ts` 333 lines;
`…/config/all-settings.ts` 141 lines; `docs/settings.md` 1,466 lines.

**Key count:** no authoritative count is stated in the repo. `register({` hits ~50 files
under `packages/coding-agent/src` (grep tool caps at first 10/file; paging its
`skip=20,40` result sets yields several hundred visible registrations, consistent
with the ~742 figure in the parent contract, but that exact number is **not**
independently verified here `[INFERENCE:several-hundred]`). `all-settings.ts:52-95`
lists **42 `DOMAINS`** + 2 `PLACED_DOMAINS` (`liveSettings`, `ttsSettings`, spliced
before `sessionSettings.cfgProvidersFetch`, :98-101) = **44 settings domains**.

## Mechanism evidence table

| Mechanism | Finding (file:line) |
|---|---|
| **Layer stack (exact)** | Highest→lowest: **runtime > env > `--config` overlay > project > global > default**. `docs/settings.md:125-134`; registry doc `config/registry.ts:463-467`. Stored layers are only 4: `OwnLayers{global,project,configOverlay,overrides}` “lowest precedence first” `config/settings.ts:344-350`. Merge order in `#mergeOwnLayers` `settings.ts:4851-4872`: deepMerge(global→project, `arrays:"layer"`) → session preset → overlay (`arrays:"layer"`) → overrides (plain replace). |
| **Env is not a layer** | Env lives on the setting *definition* and is consulted at read time in `Setting.get/#effectiveEnv`, outranked only by runtime override; fallback envs yield to any configured layer `registry.ts:68-85,586-603`. Default type parsers: bool via `parseFlag`, number finite, enum listed value, blank string ⇒ unset `registry.ts:689-700`. Provenance reports `"env"` only when the env value *actually takes effect* `registry.ts:863-866`. |
| **`getProvenance`** | Return type is a bare 6-value string enum — **no file/line/origin metadata**: `type SettingProvenance = "env"\|"runtime"\|"overlay"\|"project"\|"global"\|"default"` `settings.ts:79`, labels :82-89. Impl `settings.ts:1330-1341`: `!isConfigured ⇒ "default"` (a merged `null` counts unset); else first hit of overrides→overlay→`projectLayerForMerge(project)`→global, then recurse into overlay parent, else `"default"`. Caveat: for merge-strategy arrays provenance names the top layer even when values merged from below — separate `listReplacedBy` :1343-1359 exists for that. |
| **`dropSettingsGroupShadows`** | `settings.ts:446-468`. Computes group-only prefixes from every registered id’s dotted prefixes minus actual leaves (`settingsGroupOnlyPrefixes`, :428-444). A **non-object** value at a group-only prefix (e.g. project `"tui":"fullscreen"`) is dropped + `logger.warn` (:456-460); objects recurse; leaves/unknown keys pass through. Applied **only** to capability-provided project items in `#mergeProjectItems` :3255 — not to global/native files. |
| **Atomic write** | `utils/atomic-file.ts:73-95` `writeFileAtomically`: sibling temp `` `${path}.${pid}.${uuid}.tmp` ``, `open("wx",0600)`, write, `handle.sync()` (fsync), `chmod 0600`, single `rename` publish; temp removed on failure. Windows `EPERM/EEXIST/EBUSY`: backup-aside + rename + rollback + 2 s retry budget (:5-70). Settings save path uses it via `#writeYamlAtomically` `settings.ts:4496-4498`. |
| **Lock** | Save debounce **100 ms** (`#queueSave` :4500-4512), saves serialized by promise-chaining (`#chainSave` :4515-4526). Under `#withYamlWriteLock` :3027-3031 → `withFileLock` (`packages/utils/src/file-lock.ts`, lock file = `<path>.lock`, native `FileLock` lease with bounded retries). Inside the lock the file is **re-read**; a per-path *generation* (source+mtimeNs+ctimeNs+inode+size, :97-140) detects external edits — disjoint edits merge, stale same-key edits are skipped with a warning (:4545-4563+). Symlinked configs: write target resolved by a ~170-line physical symlink walk (:2860-3025) so links are preserved. |
| **Live-reload** | **Not `fs.watch`** — stat-polling via native `pollFile` at **500 ms** (`CONFIG_POLL_INTERVAL_MS`, :188-189), **200 ms debounce** (`CONFIG_WATCH_DEBOUNCE_MS`, :186). `startWatching` :1667-1670 only arms on the persisting process-global instance. Watched set (#configWatchPaths :1683-1694): both MAIN_CONFIG filenames in agentDir, project `.omp/config.yml`+`settings.json`, all discovered project sources, all `--config` files; missing files polled too (creation seen); each poll stats through symlinks (:1656-1664). |
| **Reload failure handling** | Watch reload = `keep-last-good` mode (:1729-1738). Per-layer adoption is transactional: `Promise.allSettled` read of global/project/overlay (:1890-1894); a failed layer keeps its previous value, others still refresh. Per-*value* last-good: unreadable new values (wrong type/newer enum) keep the live value (:1978-2000, `#keepReadableValues`); any `validate` throw rejects that whole layer (:2007-2018, `#acceptsLayers`). Strict reload (programmatic) instead throws (:1958, 2007). **Live reload never quarantines the file** (`docs/settings.md:117-119`). |
| **Invalid file at startup** | Hard fail + quarantine: syntactically invalid/non-mapping YAML under lock is renamed to `<path>.broken-<ts>-<pid>-<uuid>` then an error naming the backup is thrown — process does not start (`settings.ts:3054-3105`; `docs/settings.md:35`). Empty/`null` YAML = `{}` (:2836-2839). A bare `--config` overlay scalar/array/missing file is a hard error, never moved (`config/config-overlays.ts:21-43`, `docs/settings.md:36,368`). |
| **Legacy `settings.json` → `config.yml`** | Global only, and only when no main YAML exists (`docs/settings.md:18-21`; `MAIN_CONFIG_FILENAMES=["config.yml","config.yaml"]`, `packages/utils/src/dirs.ts:33`). `#migrateFromLegacy` :3342-3405: parse `settings.json` as JSONC → `#migrateRawSettings` → deep-merge; **then** `agent.db` stored settings deep-merged *over* it (:3363-3375, so DB wins); one atomic YAML write; `settings.json` renamed to `settings.json.bak` (:3388-3397); DB settings cleared. Non-object/unreadable legacy file ⇒ warn + skip (:3355-3362), never blocks. Project `.omp/settings.json` is **still read** (discovery providers; native `config.yml` merged over it per docs :20-21) and watched — never rewritten. |
| **`#migrateRawSettings`** | `settings.ts:3408`ff — an ever-growing imperative function (runs to ≳:4460): renames only if target absent (`queueMode→steeringMode` :3410-3414), string→nested (`theme`→`theme.{dark,light}` by luminance :3471-3482), bool→enum (`task.eager`, `features.unexpectedStopDetection` :3510-3545), deletes retired keys, and **every rule is duplicated for nested vs quoted-dotted forms** (`raw["a.b"]` alongside `raw.a.b`). Applied on *every* load (global, project, overlays, constructor overrides). |
| **Schema registry shape** | One `register(def)` call per setting, co-located with its domain, collected by side-effect imports in `all-settings.ts` (`registry.ts:878-893`: duplicate id throws). Definition (`registry.ts:94-205`): `id` (dotted path), `type` ∈ boolean/string/number/enum/array/record, `default`, optional `env` (name or `{name,parse?,fallback?}`), `credential`, `pathScoped`, `protocolDefault`, `prepaint`, `validate`, `validateRaw`, `normalize`, array `merge` strategy + closed `items` vocabulary, and `ui` hint metadata. |
| **Descriptions/hints/types** | `ui: UiBase{tab,group?,label,description,warning?,condition?}` + per-type extras — enum/string `options` (array or `"runtime"`), string `secret`, array `editor:"json"`/`ordered` (`registry.ts:30-65`; `settings-defs.ts:68-95`). Tabs/groups are closed vocabularies in `settings-defs.ts:1-58` (10 tabs). Two parallel shapes exist: registry definitions vs the panel projection `SettingDef` (boolean/enum/submenu/text/providerLimits/multiselect, `settings-defs.ts:130-190`) built via a `WeakMap`-cached conversion (:200-260). `condition` is a **string name** resolved by the UI layer, not a predicate in the definition. |
| **Validation behaviour** | Three tiers. (1) *Read path*: wrong-typed configured value ⇒ warn-once + schema default, never throws (`registry.ts:702-724`, warn state per-instance :885-908). (2) *Load/reload*: `#validateAll` :4888-4895 runs `validateRaw`+`validate` over the merged view — a throw **rejects the whole layer** (startup/strict) or keeps last-good (watch). Unknown array `items` entries: warn-once on load (:758-772). (3) *Write path* (`assertWritable` :734-756, `parse` :631-687): throws, with enum errors **listing valid values**; unknown `items` entries throw naming valid ones. **No did-you-mean for keys**: unknown setting in overrides/UI throws bare `Unknown setting "…"` (`settings.ts:324`, `settings-ui.ts:101`); `closestValue` (Levenshtein≤2, `config/closest-value.ts:36-74`) exists but is used for *model-config vocabularies*, not settings keys. Unknown keys in YAML files are silently retained in raw layers (only registered ids are validated, :4888-4895) — but `omp config get/set <key>` rejects them (`docs/settings.md:75-77`). |
| **Array/map merge** | Deep-merge objects keywise; scalars replace. Arrays: per-setting `merge:"replace"|"prepend"|"append"` (`registry.ts:170-193`), applied only for project/overlay-over-global (`arrays:"layer"` mode); `null` or `[]` in a higher layer resets to default/empty (`settings.ts:4928-4965`, `docs/settings.md:170-178`). Runtime overrides always replace wholesale (:4870 calls `#deepMerge` with default `arrays:"replace"`). Records merge keywise (e.g. `tools.approval`). Five settings accept *path-scoped* `{path,values}` entries resolved per-cwd (`docs/settings.md:372+`, `registry.ts:103-111`). |
| **Preset/profile semantics** | **Profile** = directory selection only, not a layer: `--profile work` → `~/.omp/profiles/work/agent`; `OMP_PROFILE` > `PI_PROFILE` fallback; explicit flag wins (`docs/settings.md:24-26`). **Model preset** = a sub-layer between project and overlay (`settings.ts:2545-2558,4855-4865`) holding only `modelRoles`+`defaultThinkingLevel`, resolved **whole by name, never deep-merged** (`config/model-presets.ts:3-20,42,79-85`; name rule `^[a-zA-Z][\w-]*$`). Session-bound: edits while on a preset divert into session edits instead of config writes (`settings.ts:1378-1384,2539-2558`) — Class-K-like latching, but only for model roles. |
| **Project trust** | **None.** “OMP performs no project-trust gating — project-level settings and extensions load” regardless (`extensibility/extensions/types.ts:1111-1112`). Mitigations instead: (a) `grantAuthority()`/`operatorValue()` — sensitive derivations read a project-free view (global+overlay+runtime only) (`settings.ts:1062-1084`, `registry.ts:446-456`); (b) `dropSettingsGroupShadows` (above); (c) `disabledProviders` filtering of project provider items (`settings.ts:3206-3240`); (d) project `bash.patterns` may tighten but never loosen operator rules (`docs/settings.md` approval section). Native project discovery does **not** walk ancestors — only `<cwd>/.omp/` (`docs/settings.md:30`). |
| **Where writes go** | All persistent writes go to the **global** file; overlay/child instances never persist (`settings.ts:890,1058-1101`). Sole exception: `modelRoleStorage: project` writes only `modelRoles` into project config (`docs/settings.md:103`). |

## omp2 (Rust) — different architecture, not a port

`omp2:` HEAD `2f92f3b…` has **no equivalent settings registry**. Configuration is a
convar command-stream (`config.cfg` scripts executed into `omp_con::Ctx`):

- Layer order: built-in binds < user `<configdir>/config.cfg` (`~/.o2/`, or
  `~/.o2/profiles/<p>/` under `--profile`/`OMP_PROFILE`) < exact-project
  `<project>/.omp/config.cfg`; `OMP_CONFIG_FILES` overlays feed the user layer
  (`crates/app/src/lib.rs:97-112,124-143`; `chat_cmd.rs:324`).
- Typed declarations carry `TypeSpec` + `VarFlags::{ARCHIVE,SESSION}` and
  `legacy.path` metadata consumed by migration (`crates/app/src/config_cmd.rs:11,442-450,519-534`).
- Migration `migrate_settings` (`config_cmd.rs:465-515`): legacy `config.toml` (user +
  `OMP_CONFIG_FILES`) → user `config.cfg`; `<project>/.omp/config.toml` → project
  `config.cfg` (**never global**); docs deep-merged later-wins (`merge_toml` :538-552);
  idempotent byte-identical re-runs; legacy `mcp.json` moved without overwrite.
- Loading is lenient by design: statements this build doesn’t understand are
  **skipped and dropped on next dump** (`lib.rs:131-143`, `config_cmd.rs:337-360` comment).
  Provenance = per-statement `Origin` (e.g. `Origin::Archive`), not a per-key layer enum.
- The one clean engine/host-style piece: `McpConfigStore`
  (`crates/envd/src/mcp/config_store.rs:24-96`) — directory lock + atomic replace +
  no-overwrite `migrate_from`, but it lives in `envd` with direct `std::fs`, i.e.
  host-side IO with no pure-type split above it. This matches the parent’s
  host-holds-IO invariant better than the TS `Settings` god-object, but the convar
  script currency (`config.cfg` as executable text) is the opposite of a flat
  `AppConfig` serde struct.

## Anti-patterns — explicitly NOT to port

1. **5,097-line `Settings` god object** mixing IO, watching, locking, migration,
   symlink archaeology, presets, worker mirrors and listener fan-out
   (`settings.ts:386-410,2860-3105,3408+`). Violates the engine-pure invariant outright.
2. **~742-key registry with per-domain modules + panel ordering machinery**
   (`all-settings.ts`, `TAB_GROUPS`, `PLACED_DOMAINS`). Target stays ~40-65 knobs.
3. **Two parallel schema shapes** (`registry.ts` definitions ↔ `settings-defs.ts`
   panel projection + WeakMap conversion). One flat serde struct + one hint table.
4. **`condition` as string names**, `Derived`/`combine` graphs, process-wide
   `effect`s, soft pins, protocol defaults (`registry.ts:94-130,446-500`) — invisible
   control flow around simple values.
5. **Env evaluated inside `get()`** (`registry.ts:586-603`) — hidden layer; in Rust,
   resolve env explicitly at host load and store the result in the struct.
6. **Session-preset write diversion** (`settings.ts:1378-1433`) — writes silently
   going somewhere else. Class-K latching must be explicit at session start, not
   installed as write-time interception.
7. **`#migrateRawSettings` accretion** (:3408+) — per-key imperative renames with
   nested/quoted-dotted duplication, run on every load. Prefer: one-shot legacy
   migration at the host boundary (as OMP’s `settings.json` path actually does),
   then delete the machinery.
8. **Startup quarantine-and-die** on invalid YAML (:3054-3105) — a hand-edited typo
   bricks launch. Keep the `.broken-*` backup idea *or* keep-last-good, not both-exit.
9. **Native poll dependency + generation tuples** (`pollFile`, :97-140) — fine on
   desktop, wrong tool for Termux/Android; a host-side `notify`/poll behind a trait
   is enough.
10. **Silent unknown-key retention** in raw layers (only `omp config` rejects) —
    for a flat config this becomes silent dead keys; prefer deny-unknown-fields with
    warnings naming the key (OMP has no did-you-mean to copy — `closest-value.ts`
    would have to be written fresh if wanted).
11. **Whole-layer rejection from one custom `validate`** (`#validateAll` :4888) —
    one bad validator discards every other good edit in that layer on reload.

## Worth porting (mechanisms only)

- 6-value provenance enum shape (`settings.ts:79`) — values only, no tracking payload.
- Layer order global < project < overlay < runtime, env resolved once at load.
- `dropSettingsGroupShadows` idea (:446-468), simplified: reject non-table values at
  group prefixes in project files.
- Atomic write recipe (`atomic-file.ts:73-95`): private temp + fsync + rename, `0600`.
- Lock-then-reread + generation stale-skip (:3027-3031, :4545+) — the merge-under-lock
  discipline, minus the symlink walk.
- Poll + 200 ms debounce + **per-layer and per-value keep-last-good** (:1729-1738,
  :1978-2018) — maps directly onto “watch lives in host, engine holds last-good struct”.
- Legacy migration outer shape (:3342-3405): read legacy → migrate → write new
  atomically → archive old as `.bak` → clear source; failure leaves legacy untouched.
- Warn-once invalid→default on reads vs throw-on-write split (`registry.ts:702-756`).
- Co-located hint metadata as plain data (`label/description/group/warning/secret/options`,
  `registry.ts:30-65`) — minus string conditions.
- Array merge strategy as a 3-variant enum (`registry.ts:170-193`) with `null`/`[]` = reset.

## CfgScoutCodex-2 (agent://CfgScoutCodex-2)

# Codex config architecture — evidence slice

**HEAD (rust-agent):** `d2594284` docs(plan): record ATT-27 phases 1-2 as Supplement 9.
**Local clone:** none. `~/tmp/omp2-blyzer` @ `c2ebfb06` is the oh-my-pi fork, not Codex; in-tree audit already records "No local clone" for openai/codex (`docs/status/deep-audit-att22-2026-12-30.md:120`). All source evidence below is raw GitHub @ full SHA `cfbdbdcc4a6308425c91e70d30fca332f1bdd530` (short: `cfbdbdcc`). Blob prefix: `https://github.com/openai/codex/blob/cfbdbdcc…/`

**License @ SHA: Apache-2.0 verified** — `LICENSE` at `cfbdbdcc` is full Apache-2.0 text, appendix "Copyright 2025 OpenAI" (https://raw.githubusercontent.com/openai/codex/cfbdbdcc4a6308425c91e70d30fca332f1bdd530/LICENSE). Clean donor.

## 1. Layer hierarchy construction

Single entry point `load_config_layers_state` (`codex-rs/config/src/loader/mod.rs:218`), documented layer order at `loader/mod.rs:198-215`. Precedence is numeric, not positional (`codex-rs/config/src/config_layer_source.rs:80-98`):

| Precedence | Source |
|---|---|
| -10 | PackagedDefaults (embedded `defaults.toml` or packaged file) |
| 0 | MDM managed preferences (macOS only) |
| 10 | System `/etc/codex/config.toml` |
| 15 | EnterpriseManaged (cloud bundle) |
| 20 | User `~/.codex/config.toml` |
| 21 | User + profile (`~/.codex/<name>.config.toml`, same enum variant, `profile: Some`) |
| 25 | Project `.codex/config.toml` (each ancestor dir root→cwd) |
| 30 | SessionFlags (`-c` overrides + UI) |
| 40 / 50 | LegacyManagedConfigToml file / MDM — **above CLI** |

Construction order in loader: packaged → system → cloud → base user → profile user → (merge-so-far to decide project root/trust, `loader/mod.rs:428-446`) → project layers → SessionFlags → thread layers inserted by precedence (`insert_layer_by_precedence`, `:676-684`) → legacy managed on top (`:537-575`). Docs state the simplified user-facing order (CLI > project > profile > user > cloud > system > defaults): https://developers.openai.com/codex/config-basic.md#configuration-precedence — note docs omit that managed/legacy-MDM outranks CLI in source.

Effective config = fold layers low→high with `merge_toml_values` (`codex-rs/config/src/state.rs:1014-1038` `effective_config()`); disabled layers excluded (`state.rs:1112`). There is also a **separate requirements stack** (`requirements.toml`: system `/etc/codex/requirements.toml`, cloud, legacy `managed_config.toml` reinterpreted, MDM — `loader/mod.rs:180-191`) that constrains rather than merges.

## 2. Shareable config vs local trust-state split — NOT implemented (#15433)

Issue https://github.com/openai/codex/issues/15433 asks to move `[projects."<abs path>"] trust_level="trusted"` out of `~/.codex/config.toml` into e.g. `trust_level.toml`. **At `cfbdbdcc` this is still unresolved**: trust is read from the merged config's `projects` table (`ProjectTrustConfigToml`, `loader/mod.rs:1209-1212`; `projects_trust` map in `ProjectTrustContext:1193-1205`) and **written back into user `config.toml`** on grant (`SetProjectTrustLevel` edit, `codex-rs/core/src/config/edit.rs:77-83,450-456,952-962`). #15433 was closed by its author as duplicate of #14601 (only comment is the duplicate-detection bot) — no separate trust file exists. So Codex today mixes shareable config + machine-local mutable trust state in one file, exactly the anti-pattern #15433 describes.

## 3. Profiles mechanism

**At `cfbdbdcc` profiles are separate files** (profile-v2), matching current docs (https://developers.openai.com/codex/config-advanced.md#profiles):

- `--profile <name>` → loads `${CODEX_HOME}/<name>.config.toml` as a **second User layer** at precedence 21 on top of base user config at 20, "so the profile only needs to contain overrides" (`loader/mod.rs:374-387,411-424`; `config_layer_source.rs:86-91`).
- Name validation: `ProfileV2Name`, ASCII alphanumeric + `_`/`-` only (`codex-rs/protocol/src/config_types.rs:130-162`).
- Legacy `[profiles.<name>]` table / `profile = "…"` selector in `config.toml` combined with `--profile` → **hard `InvalidData` error** instructing migration (`loader/mod.rs:390-410`). Legacy fields still exist on the typed struct for detection (`codex-rs/config/src/config_toml.rs:377-382`).
- Docs: profiles are top-level keys in the profile file, not nested; since 0.134.0 the `[profiles.x]` form is unsupported (config-advanced.md above).

## 4. Option<T> patch-layer semantics

Two different things exist; don't conflate them:

1. **Runtime layering is raw-TOML deep merge, not typed Option overlay.** `merge_toml_values` (`codex-rs/config/src/merge.rs:57-60,93-170`): tables merge recursively key-by-key; any non-table overlay (scalar/array) **replaces wholesale**; plus special cases (key-alias normalization `:57`, structured-feature bool↔table toggles, shell-env filter representation replacement, network-domain key normalization, credentials env-source dedup). The merged `TomlValue` is deserialized into `ConfigToml` once at the end. A profile therefore affects only keys it actually sets; unset base-user keys survive switching, and switching profile = re-running the whole load with a different file (base user file is never written).
2. **Legacy typed profile** `ConfigProfile` (`codex-rs/config/src/profile_toml.rs:18-73`) is an all-`Option<T>` struct of ~30 fields (model, approval_policy, sandbox_mode, reasoning_effort, features, tui, windows, …) with `#[schemars(deny_unknown_fields)]` — this is the "partial overlay" shape, but it's the deprecated in-file form, superseded by the raw-TOML file layer.

`ConfigToml` itself is likewise almost all `Option<T>` with doc-comments per field (`config_toml.rs:175-256`, e.g. `model: Option<String>` :179; exceptions are `#[serde(default)]` maps like `mcp_servers`, `profiles`, and `shell_environment_policy`).

Interaction summary: preset/profile sits **below** trusted project config and SessionFlags — a project file or `-c` silently shadows the preset; there is no "preset wins over user overrides stored in base config" protection beyond precedence 21 > 20.

## 5. Project trust gate: whole-layer, per-directory, then per-field denylist

Two-stage, and the stages differ:

- **Stage 1 — whole-layer gate (per `.codex/` directory, not per-field, not project-global).** Discovery walks cwd ancestors up to project root, reversed root→cwd (`loader/mod.rs:1992-2020`); each dir gets `decision_for_dir` (`:1235-1252`) checking dir keys → project-root keys → repo-root keys in the saved `projects` trust map. Untrusted/no-decision ⇒ layer is still loaded and kept in the stack but marked disabled with a reason (`project_layer_entry:1286-1301`, `disabled_reason_for_decision:1254-1272` — reason text gates "project-local config, hooks, and exec policies"). Disabled layers are filtered from `effective_config` (`state.rs:1112`). Mixed nesting is possible: a trusted parent `.codex/` applies while an untrusted child doesn't. Parse errors behave asymmetrically: trusted project config with bad TOML fails startup; untrusted bad TOML is swallowed into an empty disabled layer (`loader/mod.rs:2065-2085` approx, in `discover_project_layers`).
- **Stage 2 — per-field denylist even when trusted.** `sanitize_project_config` (`loader/mod.rs:1462+`) strips `PROJECT_LOCAL_CONFIG_DENYLIST` (`:165-180`: `openai_base_url`, `model_provider(s)`, `notify`, `profile(s)`, `otel`, realtime URLs, …) plus a growing tail of nested credential-broker/guardian/keymap removals (`:1480-1650`). Stripped keys produce a startup **warning**, not an error (`:2093-2096`).

Untrusted behavior per docs: project `.codex/` layers skipped entirely (config, hooks, rules); user/system layers still load (config-basic.md §Configuration precedence).

## 6. `-c key=value` overrides

- Capture: `CliConfigOverrides` clap ArgAction::Append, raw strings kept unparsed (`codex-rs/utils/cli/src/config_override.rs:27-46`).
- Parse (`config_override.rs:66-112`): split on **first** `=` only; key trimmed, empty key = error; value parsed as TOML via `_x_ = {raw}` sentinel wrap (`:190-197`); **on TOML parse failure, falls back to literal string** (quotes stripped). Docs: https://developers.openai.com/codex/config-advanced.md#one-off-overrides-from-the-cli
- Apply: dotted path split on `.` into nested tables, later `-c` wins (`codex-rs/config/src/overrides.rs:11-16,21-90` `build_cli_overrides_layer`/`apply_toml_override`), with a frozen legacy-key vocabulary check (`config_override.rs:44-58`).
- Precedence: SessionFlags = 30 (`config_layer_source.rs:94`) — above project, below legacy-managed (40/50).

## 7. Validation errors: warnings vs fail, unknown keys

- Default `strict_config = false` (`codex-rs/config/src/state.rs:45,53`).
- **Non-strict (default):** unknown keys don't fail — after merging, `ignored_config_warning` walks the effective config with `serde_ignored` and emits a startup warning per unknown field with its origin layer (`codex-rs/config/src/strict_config.rs:1,130-160,262+`). Invalid `tui.status_line_provider` similarly warns-and-falls-back in non-strict, errors in strict (`strict_config.rs:230-260` approx).
- **Strict:** unknown field ⇒ `ConfigError` "unknown configuration field `<path>`" with source span (`strict_config.rs:145-160`); applied per-file for user layer, project layers (trusted only, `loader/mod.rs:2083-2087`), and CLI overrides (`validate_cli_overrides_strictly`).
- **Always fail:** TOML syntax errors in user/system/packaged layers (`load_config_toml_for_required_layer` doc `:686-692`: "returns an error"); type errors when the merged value deserializes into `ConfigToml`; legacy-profile conflict (§3); shell-env policy shape errors (`state.rs:1143+`).
- Unknown `[features]` keys are specially detected even though features use a custom schema (`strict_config.rs:163-210`).

## 8. Schema / hints

Yes — generated, not handwritten. `ConfigToml` derives schemars `JsonSchema` with `#[schemars(deny_unknown_fields)]`; field doc-comments become JSON-Schema `description`s (`config_toml.rs:175-177`). `config_schema()` builds draft-07 via `into_root_schema_for::<ConfigToml>()`, `option_add_null_type=false` (`codex-rs/config/src/schema.rs:263-269`); `write_config_schema` at `:328`. Binary `codex-write-config-schema` (`codex-rs/config-schema/src/main.rs:8-22`) writes the checked-in `codex-rs/core/config.schema.json` (blob `2dcbc80c`, 308,775 bytes @ `cfbdbdcc`). Hosted copy verified live: https://developers.openai.com/codex/config-schema.json (`#/definitions/…`, `additionalProperties:false`) — consumed via `#:schema` directive in Even Better TOML. Custom injections: features and mcp_servers have hand-built schemas (`config_toml.rs:309,536`; `schema.rs:50-260`); deprecated fields use `#[schemars(skip)]` (`config_toml.rs:370,374`).

## 9. Migration / versioning

Essentially none. No config-version field on `ConfigToml` (only `version` hits are realtime sub-structs, `config_toml.rs:697,706`). Compatibility is handled ad hoc: key-alias normalization during merge (`merge.rs:57-60`, `key_aliases.rs`), legacy `managed_config.toml` reinterpreted as requirements (`loader/mod.rs:180-191`), legacy profiles hard-error with migration instructions (§3), deprecated fields silently ignored (`#[schemars(skip)]`). Layer metadata carries a `version: String` per layer (`config_layer_source.rs:100-115`) but that's provenance, not user-config schema versioning.

## What rust-agent should NOT copy

1. **Trust state inside shareable `config.toml`** — #15433's core complaint, still unfixed at `cfbdbdcc`. rust-agent: host-owned trust-state file from day one, never in the VCS-able config, never written by engine code.
2. **11-source layer stack** (packaged defaults file, MDM, cloud bundle, legacy-managed above CLI, thread layers). Violates the flat ~40-65-knob target and the pure-engine invariant; Codex's loader does its own `std::fs` via `ExecutorFileSystem` — rust-agent host must do IO/watch, engine only merges already-parsed values.
3. **Raw-TOML deep merge as the semantic core**, with alias normalization and a pile of special-case merge hacks (`merge.rs:93-170`). Unpredictable (arrays replace, tables merge, features have bool↔table toggle rules). rust-agent presets should be typed `Option<T>` patches applied field-wise in engine, with the TOML merge (if any) an explicit, tested helper — not the architecture.
4. **Dual profile systems** (file-based v2 + legacy `[profiles.x]` + hard-error migration). Pick one mechanism; don't ship a deprecation error path.
5. **`-c` TOML-or-string fallback** and the frozen legacy-key vocabulary + positional-array structs (`config_override.rs:44-58,115-150`). Silent type coercion (`model=o3` works) hides user errors; a flat app shouldn't accept arbitrary dotted-path injection into the whole config tree.
6. **Warn-only unknown keys by default** (`strict_config=false`), plus silently-empty untrusted project configs. For rust-agent: user config errors should fail loudly with field+layer; only repo-supplied layers get warn-and-skip.
7. **Whole-file trust gate + ever-growing denylist** (`sanitize_project_config` credential-broker tail). If rust-agent has no repo config at all (single-user mobile app), skip both stages entirely; if it does, use a small explicit allowlist, not a denylist that grows per-feature.
8. **Separate requirements.toml constraint stack** above all layers. Fold constraints into engine validation; a second policy file is overengineering at this scale.
9. **308KB generated schema from an everything-and-deprecated-fields struct.** Generate schema only from the curated knob set, if at all; don't mirror Codex's surface.

**Net donor value for rust-agent:** precedence numbering/provenance per layer (`config_layer_source.rs:80-98` — origin tracking is genuinely useful for a settings UI), per-directory trust decision lookup chain (`loader/mod.rs:1235-1252`), disabled-layer-kept-in-stack for diagnostics (`state.rs:1112` filter + reasons), and schemars-from-types for editor hints (`schema.rs:263-269`) — all as patterns, none as literal structure.

## CfgScoutClaudeOpenCode-2 (agent://CfgScoutClaudeOpenCode-2)

# Claude Code (public docs only) + OpenCode — config architecture evidence

**HEAD verified:** `d2594284` (rust-agent). No local OpenCode clone in `~/tmp` (only `aragent-opencode-context-mockup.{png,html}`); OpenCode evidence from `raw.githubusercontent.com/sst/opencode/418c99bd82be067ebaec3d25342bebd88345e23c` (2026‑12‑29, "fix(ai): validate ftyp box size…") + live docs at opencode.ai. Claude evidence: public docs only (`code.claude.com/docs/en/{settings,permissions,env-vars,managed-settings}`), no closed code consulted.

**Licenses:** OpenCode — **MIT verified at concrete SHA** `418c99bd82be…`: tree API shows `LICENSE` blob `6439474b…`; raw file is MIT, `Copyright (c) 2025 opencode` (https://raw.githubusercontent.com/sst/opencode/418c99bd82be067ebaec3d25342bebd88345e23c/LICENSE). Eligible donor (MIT ✓). Claude Code — proprietary; **public-docs-only donor** (patterns/spec, no code).

---

## Q2 — Layers / local state

| | Claude | OpenCode (at pin) |
|---|---|---|
| Layers (low→high) | user `~/.claude/settings.json` < shared project `.claude/settings.json` < project-local `.claude/settings.local.json` < CLI `--settings` (one session) < **managed** (file/MDM/server/HKCU). Env vars are *not* a layer — per-key pairing (e.g. `ANTHROPIC_MODEL` > `model` key; `ANTHROPIC_DEFAULT_MODEL` only when no file sets `model`). | global `~/.config/opencode/opencode.json(c)` < explicit file (`OPENCODE_CONFIG`/Options.file) < direct `opencode.json(c)` walked cwd→root (farthest→closest) < `.opencode/` dirs (whole-repo `.opencode` overrides *every* direct file) < inline content (`OPENCODE_CONFIG_CONTENT`) < **system/managed** (`/etc/opencode`, macOS plist, Win HKLM). Internally: `entries()` returns documents lowest→highest (`packages/core/src/config.ts`, Interface doc). |
| Local/personal state | `.claude/settings.local.json` (you-only, auto-gitignored via global excludes on first write; written by "don't ask again"); **plus machine state** `~/.claude.json` (account, MCP, per-project trust, `/config` global keys) — Claude writes it, users don't edit. | No project-local file. Personal project overlay: `~/.config/opencode/project/<projectID>/` layered above repo `.opencode` dirs (`discovery.ts:overlay()`). Client UI state separate: global-only `cli.json`. |
| Session-scoped | `--settings` JSON/file, flags (`--model`), env vars; cannot set Managed/Global keys via `--settings`. | Inline env JSON (engine `OPENCODE_CONFIG_CONTENT`, CLI `OPENCODE_CLI_CONFIG_CONTENT`); `/diff` choices last until TUI exit, never written. |

URL: https://code.claude.com/docs/en/settings#settings-precedence · https://opencode.ai/docs/config#locations · discovery order in `packages/core/src/config/discovery.ts:discover()` (candidates `.claude,.agents,.opencode,opencode.jsonc,opencode.json`, `toReversed()`).

## Q4 — Merge: objects vs arrays vs maps

**Claude:** scalars replace (highest level wins); **lists merge/concat** across levels (`permissions.allow` etc.); maps merge per-key (`env` per variable, `permissions` block). Explicit exceptions take whole value: `fallbackModel` (ordered chain), `modelPicker` (never merges; project/local ignored), `availableModels` under managed (whole list, no merge), `modelSettings` resolved per-model with `effortLevel`. Managed drop-ins (`managed-settings.d/*.json`, alphabetical): single=replaced by later, lists=union dedup, nested blocks=key-by-key, named maps (`extraKnownMarketplaces`,`managedMcpServers`)=same-name replaced whole. Permission *evaluation* is separate: deny > ask > allow regardless of source — a local allow never beats a project ask.
URLs: settings#lists-merge-instead-of-overriding · managed-settings#split-a-file-based-policy-across-teams · permissions#settings-precedence

**OpenCode (pin, v2):** **no whole-config deep merge.** Each file becomes a typed `Document` entry; consumers resolve per top-level key via `Config.latest(entries,key)` = whole value from highest document defining it (`packages/core/src/config.ts:latest`). Map-keys (`agents`, `providers`, `commands`, `mcp.servers`, `references`) are consumed by iterating *all* entries in order → per-entry merge by id. `experimental.*` flags resolved per-field (`flag/resolve.ts:latest(key)` — global survives a project `experimental` block). Arrays: whole-key replace via `latest` (instruction/plugin arrays appended only where a consumer iterates entries). **Contrast — documented CLI inline rule:** `OPENCODE_CLI_CONFIG_CONTENT` — "Nested objects are merged, while arrays and scalar values from the environment replace global values" (https://opencode.ai/docs/cli/config#inline-config) — i.e. replace-arrays is the *explicit* env-overlay semantics, not the engine default. (Pre-v2 OpenCode used `mergeConfigConcatArrays` — historical, not at pin.)
**→ rust-agent mapping:** Claude's "lists union, scalars replace, named maps replace-by-name, ordered chains whole" is the cleaner contract to copy; OpenCode's whole-key `latest()` is an anti-pattern for nested objects (project `compaction:{}` silently hides global `compaction.auto`) — avoid unless per-field resolution is added (their later `latestField` fix proves the pitfall).

## Q5 — Project trust / escalation bans

**Claude (strictest donor):**
- Committed `.claude/settings.json` `permissions.allow` + `additionalDirectories`, most `env`, `extraKnownMarketplaces` apply **only after workspace-trust dialog**; `deny`/`ask` apply immediately (restrict-only asymmetry). Trust keyed on git root (worktree→main checkout), stored `projects["<path>"].hasTrustDialogAccepted` in `~/.claude.json`; non-interactive `-p` never prompts (allow rules unused, warning to stderr) — escape hatch `--setting-sources user` / `--bare` / `disableAllHooks`.
- **Escalation bans:** repository file can never set keys whose Scope is `User|User,local|User or managed|Managed|Global config` (settings-reference Scope column); telemetry `env` vars likewise ignored from shared file. `modelPicker` ignored in project/local. Local file needs trust if git-tracked or `.claude` is a symlink.
- Post-trust, repo hooks/`apiKeyHelper` run code — docs warn to read `.claude/`+`.mcp.json` before trusting.
URL: https://code.claude.com/docs/en/permissions#project-allow-rules-and-workspace-trust · settings#troubleshoot…committed-key-doesnt-reach-teammates

**OpenCode (weakest donor):** **no trust gate documented or in discovery** — project `opencode.jsonc`/`.opencode` (agents, plugins, commands, instructions incl. URLs) load on open via ancestor walk. Guardrails are policy-layer only: managed `policies` can deny provider/MCP/plugin use; "Settings alone cannot stop users from adding providers, MCP servers, agents, or plugins" (config#locations); integrations: "a project file can never strip the Console document carrying org policy" (`config.ts:supplies()`), withheld integrations keep their policies. → For rust-agent: copy Claude's deny-immediately/allow-after-trust asymmetry + scope-ban table; OpenCode is the cautionary example.

## Q6 — Validation degradation (Error vs Warning)

**Claude:** two tiers. **Settings Error** = invalid JSON (strict — comments/trailing commas illegal) or schema-rejected value in user/project/local → interactive dialog (fix with Claude / exit / continue without file); `-p` skips file+stderr listing. **Settings Warning** = individual entries (malformed permission rule, unknown hook event) skipped, rest of file lives. **Managed invalid:** per-entry repair first; restrictive single-value keys **fail closed** to their restrictive value (`allowManagedPermissionRulesOnly`, `crossSessionInbound→refuse`, `availableModels→empty`, `allowedMcpServers→empty`); unparseable managed document → refuse to start; `permissions.deny/ask` unreadable → withhold `allow`+`additionalDirectories` (grants never apply without their restrictions). `~/.claude.json` unparseable → `-p` exits, interactive offers reset, broken copy backed up.
URLs: settings#fix-a-broken-settings-file · managed-settings#find-entries-claude-code-dropped / #keys-that-fail-closed

**OpenCode (pin):** JSONC tolerant (comments/trailing commas via `jsonc-parser`, `{allowTrailingComma:true}`). Per-document: malformed JSON or non-object root → document dropped, other layers unaffected (`config.ts:parseInfo` returns undefined; `normalize.ts` rejects only non-object root). Schema decode `onExcessProperty:"ignore"` — unknown keys silently ignored; invalid/migrated fields dropped with diagnostics (`kind: invalid|removed|conflict|unsupported`), warnings logged (`Effect.logWarning`), valid siblings kept. `{env:}`/`{file:}` missing → empty string + warning (`config/variable.ts:substituteTokens`), explicitly so "one stale secret reference cannot take down every Location". `cli.json`: unknown settings ignored, invalid sound override falls back to builtin.
**→ rust-agent mapping:** adopt Claude's Error/Warning vocabulary for UX, OpenCode's per-document blast radius (one bad layer never kills others) + fail-closed only for *restrictive* managed keys; never fail-open on allow-lists.

## Q7 — Hints / provenance / UI split

**Hints:** both ship published JSON Schema — Claude `"https://json.schemastore.org/claude-code-settings.json"` (warns schema may lag CLI; warning ≠ invalid), OpenCode `"https://opencode.ai/config.json"` (source of truth for fields) and `"https://opencode.ai/v2/cli.json"` (auto-added on create/migrate). In-engine: OpenCode `Document` entries carry `path` (provenance available to any `doctor`-style surface); Claude provenance via `/status` "Setting sources" line + `claude doctor` per-entry source/field + `/permissions` lists originating file per rule.
**`/config` compact menu vs full file (Claude):** menu = short personal subset (theme, editor, verbose…), writes user file (output style→local, global keys→`~/.claude.json`); `key=value` form; VS Code/desktop have no `/config` (file edit only). Full model = file-first; menu is a writer, not a second schema.
**Engine/client split (OpenCode):** `opencode.json(c)` = server/project (model, agents, mcp, policies…; `update` is global-only, project values ignored); `cli.json` = terminal-only (theme, scroll, tabs, diffs, attention), **global-only, no project-local**, hot-reloads in TUI, legacy `tui.json` migrate-once-then-ignore. Claude analog: `~/.claude.json` global-config keys vs settings files.
**Env expansion:** Claude settings files do **none** — `env` values copied as written, `~`/`$HOME` stay literal ("No shell processes them"), shell vars read at startup, `env`-block reapplied on save except startup-only features; removal doesn't unset live. OpenCode does substitution in JSON strings: `{env:VAR}` (unset→`""`) and `{file:path}` (relative to config dir/`~/`/absolute; missing→`""`+warning) — applied pre-parse with JSON-escape fallback (`variable.ts`).
URLs: env-vars#set-variables-in-settings-files · opencode config#variables · cli/config (whole page)

## Hot reload (supporting Q2/Q7)

Claude: file watcher reloads user/project/local/managed mid-session (incl. `permissions`, hooks, `apiKeyHelper`); session-start-only keys (`model`, `effortLevel`) excluded; `ConfigChange` hook on direct edits only; managed MDM/server poll on schedule (30 min / hourly). OpenCode: watcher subscribes per config input (`config.ts:reconcile`, debounced 100 ms default, `Event.Updated` bus only when deep-unequal), `POST /api/location/reload` rebuilds locations (sessions continue at next step boundary), `cli.json` valid edits reload live in TUI. Both confirm: watch in host, swap immutable snapshot in engine → matches rust-agent Class L (`Arc<RwLock<AppConfig>>`) + Class K latch-at-start for session-start-only keys.

## Risks / anti-patterns for the synthesis

1. Claude lists-union with deny>ask>allow evaluation is subtle — document evaluation order separately from merge order or users will expect local allow to beat project ask (it doesn't).
2. OpenCode whole-key `latest()` hides sibling sub-keys across layers — if rust-agent uses per-section replace, require per-field resolution for nested blocks (compaction/experimental class).
3. OpenCode no-trust project loading + protocol-level `instructions` URLs = repo-supplied code/content on open; Claude's trust+scope-ban table is the safer donor for Class-L live keys (anything a repo file sets that can execute must be gated).
4. Schema lag (Claude schemastore) — never hard-fail on unknown keys; OpenCode `onExcessProperty:ignore` + diagnostics-log is the right degradation floor.
5. `{file:}`/env token substitution (OpenCode) is host-side IO — keep out of `aragent-engine` (pure types/presets/validation only); substitute before engine sees the document.

## CfgScoutGeminiGoose-2 (agent://CfgScoutGeminiGoose-2)

# Gemini CLI + Goose — config point-patterns for flat AppConfig (pre-2.1)

**HEAD (rust-agent):** `d2594284` (`git://log?limit=5`, 2026-12-30).

**Local clones: absent.** `~/tmp/research-v3/repos/gemini-cli` (the path recorded in `docs/status/deep-audit-att22-scouts-raw-2026-12-30.md:114,184`) does not exist on disk; no goose clone under `~/tmp` or `~/`. All evidence below is from raw files at the pinned SHAs, fetched read-only:

| Donor | Pin | License verified at SHA |
|---|---|---|
| `google-gemini/gemini-cli` | `d27a9316881a8e3d9d63bdfc8576422b0cd0a9d1` | Apache-2.0 — `raw.githubusercontent.com/google-gemini/gemini-cli/d27a9316…/LICENSE` "Apache License Version 2.0" |
| `aaif-goose/goose` | `250d77def390b48065d22aa8841e1404361b69d8` | Apache-2.0 — same URL shape; Appendix "Copyright 2024 Block, Inc." |

Repo HEAD of rust-agent itself was not modified; no builds run.

## Pattern table

Verdicts are judged against the target shape: **~40–65 flat knobs, pure serde types + presets + validation + sanitization + hint metadata in `aragent-engine` (0 `std::fs`), file IO/watch in host, Class K (latched) vs Class L (live via `Arc<RwLock<AppConfig>>`) split.**

| # | Pattern | Source (file:line at pin) | Verdict for RA |
|---|---|---|---|
| 1 | **Per-knob metadata table as single source of truth**: each setting declares `type, label, category, requiresRestart, default, description, options, minimum, mergeStrategy, showInDialog`. Defaults are *derived* from the table (`getDefaultsFromSchema`), docs and JSON-schema are generated from it. | gemini `packages/cli/src/config/settingsSchema.ts:84-111` (interface), `:268-282` in `settings.ts` (defaults derivation); generator noted at `settingsSchema.ts:8-11` | **PORT — core pattern.** In engine: one static `hint` record per knob (`class: K\|L`, `requires_restart`, range/enum variants, doc string). Rust serde `Default` + that table must not diverge — generate one from the other or assert equality in a test. This replaces any hand-written per-field UI metadata. |
| 2 | **`requiresRestart` flag per knob** drives whether a change applies live or at next session. | gemini `settingsSchema.ts:89` (field), e.g. `enableFileWatcher … requiresRestart: true` | **PORT — this is exactly Class K vs L.** Store it as data in engine (`latched: bool` per knob), *not* as code branches scattered in host. Host watch-handler consults the table to decide swap-vs-defer. |
| 3 | **Non-fatal validation with salvage**: validate after env expansion; on failure push a `severity:'warning'` error, then `coerceValidSettings` re-validates a copy with failing subtrees removed so valid siblings still get type-coerced, and restores the bad subtrees verbatim. Never blocks startup. | gemini `settings.ts:990-1060` (`resolveSettings` + `coerceValidSettings`, warning push ~1035); `settings-validation.ts:301-310` (`validateSettings` = `safeParse`) | **PORT (adapted).** Engine `validate(&AppConfig) -> Vec<Warning>` returning per-field salvage: known-good fields keep coerced values, bad fields fall back to default and are reported. Host surfaces warnings, never refuses to boot on a typo. This is strictly better than `serde` hard-fail. |
| 4 | **Unknown keys are silently passed through, not warned.** Zod schemas are `.passthrough()` at every level; unknown keys survive into merged settings. Goose likewise: dynamic `Mapping` keys are preserved verbatim on rewrite. | gemini `settings-validation.ts:60,190,257-263` (`z.object(shape).passthrough()`); goose `crates/goose/src/config/base.rs:355-405` (`merge_config_values` inserts unknown overlay keys) | **ADAPT — do better than both.** Neither donor warns on unknown keys (a typo'd knob silently does nothing). RA: engine validation should *collect* unknown-key names as warnings (cheap: diff key set against hint table) while preserving them in the raw TOML map host-side. Do **not** use `#[serde(deny_unknown_fields)]` — that reintroduces fatal parse errors, contradicting pattern 3. |
| 5 | **Schema built from metadata, not hand-maintained.** Zod schema is generated recursively from `SettingDefinition` (incl. `ref`, enum options, `minimum`, string→number/bool preprocess coercion). A generated `schemas/settings.schema.json` gives editor autocomplete. | gemini `settings-validation.ts:20-70,140-265`; schema file generated per `5062fadf` commit | **PORT the mechanism, SKIP the artifact.** For 50 TOML knobs, generating/serving a JSON-Schema file is overkill; the engine hint table (pattern 1) already serves UI + validation. Revisit only if external editors must validate `config.toml`. |
| 6 | **String→typed coercion in validation layer** (`"true"`→bool, `"8080"`→number) via preprocess, so hand-edited files with quoted scalars still work. | gemini `settings-validation.ts:120-145` (`buildPrimitiveSchema` preprocess) | **PORT.** TOML is typed, but env/file overrides arriving as strings (host env-var layer) need exactly this. Pure function in engine: `coerce(raw: &str, target) -> Result`. |
| 7 | **Layered merge, last-wins, with per-path merge strategy** (`replace/concat/union/shallow_merge` declared in schema, looked up by key path during merge). Precedence: schema defaults < system-defaults < user < workspace < system-as-override; **untrusted workspace layer is dropped entirely** (`safeWorkspace = isTrusted ? workspace : {}`). | gemini `settings.ts:285-310` (`mergeSettings`), `:55-75` (`getMergeStrategyForPath`), scope enum `:130-145` | **ADAPT DOWN.** RA needs at most: built-in defaults < `config.toml` < host env overrides (secrets). The 5-layer stack + per-path merge strategies + trust gating is overkill for a single-user Android app. **Keep one idea:** untrusted-input layer must never be able to set Class-K/security knobs — if a workspace-local config ever appears, gate it the same way. |
| 8 | **Secrets by reference in plain config; expansion happens late, at resolve time, after `.env` load, before validation.** `$VAR`, `${VAR}`, `${VAR:-default}`; missing var with no default → placeholder preserved literally (not emptied, not error). | gemini `packages/cli/src/utils/envVarResolver.ts:28-66`; applied in `settings.ts` `resolveSettings` (~1015) | **PORT with one tightening.** Syntax `${VAR:-default}` + preserve-if-missing is the right ergonomics for a flat TOML. Tightening: preserving a literal `$VAR` into a *typed* field then relies on salvage (pattern 3) — RA should treat "unresolved placeholder in non-string field" as warn+default, and in string fields keep literal (matches donor). Expansion itself is pure (map in → map out) → engine-safe; host supplies the env map. |
| 9 | **Untrusted `.env` hardening**: auth-var whitelist, shell-injection sanitization (`[^a-zA-Z0-9\-_./]` stripped), runtime/proxy/TLS vars excluded from workspace `.env`, existing process env never overwritten by file. | gemini `settings.ts:95-110` (whitelist + `sanitizeEnvVar`), `:930-990` (`loadEnvironment` filtering) | **PORT the sanitizer + never-overwrite rule; SKIP the whitelist machinery** (no multi-tenant trust boundary in RA host yet). If RA ever loads a repo-local `.env`, this whole block becomes mandatory, not optional. |
| 10 | **Goose: dynamic key-value config, no schema.** `get_param<T>(key)` deserializes on demand; precedence env (uppercased key) > merged files. Corrupt layer → `warn!` + skip layer, other layers still load; corrupt *write* file → warn + start fresh. Unknown keys preserved forever. | goose `base.rs:84-115` (precedence doc), `:840-880` (`get_param`), `:535-565` (`load` warn-skip), `:510-535` (`load_write_config`) | **Anti-pattern to avoid as a whole; PORT two fragments.** (a) *Per-layer fault isolation* (one bad file/field doesn't kill config) — same spirit as pattern 3. (b) *Env-var-as-string coercion* `parse_env_value` (`base.rs:795-825`, JSON→bool→int→float→string). Reject the dynamic-stringly core: 50 typed knobs in engine serde types are strictly better and still allow per-field salvage via pattern 3. |
| 11 | **Goose secrets: separate store, precedence env > keyring > private file fallback.** Keyring is one JSON blob under service `goose`; file fallback via `write_private_file` (0600). Provider API keys in `config.yaml` are *explicitly ignored* with a documented warning. Cache + `generation` counter invalidated on write. | goose `base.rs:970-1010` (`get_secret`), `:1030-1055` (storage fallback), `:750-760` (`save_values`: temp+`persist`+`generation.fetch_add(1)`); docs `documentation/docs/guides/config-files.md` §Security Considerations | **PORT the separation principle, SKIP keyring.** RA/Android: secrets stay out of `config.toml` entirely; config holds only env-var *names* (pattern 13). A keyring dependency in engine violates purity; if Android Keystore is ever used it belongs in host behind the same `get_secret(name)` seam. The atomic temp-file+rename write (host-side) is worth copying verbatim in host code. |
| 12 | **Goose migrations: idempotent function list, no version number.** `run_migrations` (write path, persists result) vs `run_read_migrations` (read path, non-destructive subset only — provider migration excluded because it deletes keys readers may still query). Concrete: flat `GOOSE_PROVIDER/GOOSE_MODEL/*_configured` → structured `providers:` map. | goose `crates/goose/src/config/migrations.rs:12-24,148-230`; call sites `base.rs:525-535` (write), `:560` (read) | **PORT the shape, defer the machinery.** For RA 2.1: a plain ordered list of pure `fn(&mut RawConfig)` transforms in engine, applied on load; write-back/migration persistence is host's job. The read-vs-write migration split is the subtle valuable bit — migrating on read must never delete keys the running session still reads (same reason Class L swaps must be atomic). A `version = 1` TOML field is cheap insurance but neither donor uses one; add it only when the first breaking rename lands, not before. |
| 13 | **Goose env substitution restricted to declared vars.** `expand_env_vars(template, env_vars)`: only `${VAR}` names listed in the var's config (with `secret`, `required`, `default` flags) are substituted; required-missing is a hard error; resolution goes through `get_secret`/`get_param` so secret vars can come from keyring. | goose `crates/goose/src/config/declarative_providers.rs:22-50` | **PORT.** This is the disciplined version of pattern 8: expansion allowlist declared per-knob in the hint table (`env_ref: Option<&str>, secret: bool, required: bool`). Prevents a stray `$HOME` in a model name from being silently expanded. |
| 14 | **Extension config isolation — names, not values.** Goose extensions declare `env_keys: [...]` (names to pass through) and separately `envs: {}` (inline literals); headers use `${VAR}` resolved via the secret store (pattern 13). Gemini: per-extension settings declared in manifest with `sensitive: bool`; sensitive → OS keychain (scoped by extension id + workspace), non-sensitive → per-extension `.env` file; user scope merged under workspace scope. | goose `config-files.md` §Extensions Configuration (`env_keys`/`envs` shapes); gemini `packages/cli/src/config/extensions/extensionSettings.ts:26-49,118-140,195-228` | **PORT the principle only; SKIP both implementations for 2.1.** RA has no extension system in scope — schemes above are for a plugin runtime. The one transferable rule: *anything passed to a subprocess/extension is an allowlist of env names resolved at spawn, never inherited process env.* If/when extensions land, copy Gemini's `sensitive` flag split (keychain vs file) rather than Goose's single store. |
| 15 | **Named provider profiles = non-destructive switching.** `providers:` map preserves each provider's `{enabled, model, configured}`; switching active provider writes only `active_provider` + that entry, never clobbering others. Malformed entries are skipped with `warn!`, not fatal. Env `GOOSE_PROVIDER/GOOSE_MODEL` still overrides per-process. | goose `crates/goose/src/config/providers.rs:11-36,63-72,104-114` | **PORT if RA has >1 provider; otherwise SKIP.** This is the only real "preset/profile" mechanism in either donor (Gemini has none — themes/model-configs are just enum/default values). For a flat config: `[provider]` single block now; if multi-provider arrives, a `providers.<name>` map + `active_provider` string is the proven shape — do not invent a profile-stack/merge engine. |
| 16 | **Live-reload = recompute + emit, not file watching in the config crate.** Gemini `LoadedSettings.setValue` mutates the scoped file, recomputes merged snapshot, emits `SettingsChanged`. Goose has no watcher at all: `load()` re-reads files on every `get_param`, and `save_values` bumps a `generation` counter. Gemini also caches loads for 10 s. | gemini `settings.ts:480-560` (`setValue`), cache `:850-870`; goose `base.rs:750-760` (generation), `get_param` re-load `:855` | **PORT.** Matches RA invariants exactly: engine exposes pure `merge/validate/diff(old,new) -> (new, warnings, changed_latched_knobs)`; host owns the watcher and the `Arc<RwLock>` swap; Class K diffs are reported as "applies next session". Goose's re-read-on-every-get is the cautionary tale — no per-read IO in engine. |
| 17 | **Legacy value normalization, tiny and local.** `normalizeLegacyTheme`: `'VS'→DefaultLight`, `'VS2015'→DefaultDark`, applied per-file at load. (Gemini's old V1→V2 flat-to-nested migration was deleted in `356f76e` — the donor itself concluded permanent migration scaffolding wasn't worth keeping.) | gemini `settings.ts:995-1015` (`normalizeLegacyTheme`), called at `:395,430` | **PORT the micro-pattern.** RA: renamed enum variants / merged knobs get a one-line normalize step in engine at load, deleted once the old value is unreachable. Resist building a general migration framework (pattern 12's list suffices). |
| 18 | **Comment/format-preserving writes** (Gemini rewrites `settings.json` preserving comments via `strip-json-comments` + custom writer; Goose rewrites whole YAML via temp+rename, losing comments). | gemini `settings.ts:40-45` (imports of `commentJson` utils); goose `base.rs:745-760` | **SKIP for TOML 2.1.** TOML has no comments worth preserving programmatically at this scale; whole-file atomic rewrite from the typed struct (Goose-style, minus comment loss) is acceptable *if* host writes back at all. Prefer: host writes only on explicit user change through UI, never echoes parsed config back on boot (avoids destroying hand-edited comments/unknown keys — cf. pattern 4). |

## Bottom line for the parent synthesis

**Port (engine, pure):** metadata/hint table with `requires_restart`→Class K/L and defaults derived from it (1, 2); non-fatal validation with per-field salvage + unknown-key warnings-as-data (3, 4); string coercion (6); `${VAR:-default}` expansion with declared-var allowlist and preserve-if-missing (8, 13); env sanitizer + never-overwrite-process-env (9); idempotent migration list with read/write split (12); micro-normalizers for legacy enum values (17); pure `diff` for latched-vs-live on reload (16).

**Port (host only):** atomic temp+rename writes (11); keyring/Keystore behind a `get_secret(name)` seam if ever needed (11, 14); watcher → validate → swap (16).

**Skip / overkill at 50 knobs:** 5-layer settings stack with per-path merge strategies and trust gating (7); generated JSON-Schema artifact (5); Goose's dynamic stringly-typed config core (10); extension settings infrastructures from both donors (14); multi-provider profile map until a second provider exists (15); version-numbered migration framework (12); comment-preserving rewrite (18).

**Explicitly not found in either donor** (so RA must decide itself, not borrow): unknown-key *warnings* (both silently pass through — pattern 4); a config `version` field (both use code migrations only — pattern 12).

## CfgScoutLocal (agent://CfgScoutLocal)

# rust-agent config surface + format evidence (read-only)

**HEAD:** `d2594284` docs(plan): record ATT-27 phases 1-2 as Supplement 9. B2 inventory in `docs/status/research-att26-scouts-raw-2026-12-30.md:102-126` was written at older HEAD `307d1864` — line refs below re-verified at current HEAD (minor drift noted). No `AppConfig` type and no `config.toml` exist in tree (glob `**/config.toml` = 0; only future-path mention `PLAN.md:1410`).

## 1. Current config surfaces

### Structs

| Surface | Location | Fields / defaults | Serde? |
|---|---|---|---|
| `EngineConfig` | `crates/aragent-engine/src/engine.rs:154-199` | `max_steps=50`, `stream_retries=2`, `max_output_bytes=262144`, `max_text_bytes=1048576`, `default_workspace="default"`, `system_prompt=include_str!(../prompts/system.md)`, `append_system_prompt=None`, `context_files=true`, `compaction_threshold_percent=85` (`compaction.rs:25`), `compaction_keep_recent_tokens=20000` (`compaction.rs:28`), `fast_model=None`, `edit_mode=Replace`, `enforce_seen_lines=false`, `snapshot_cap_bytes=8MiB` (`ports.rs:55`), `max_concurrent_read_only_tools=4` (`engine.rs:262`, clamp 1..=8), `subagents: SubagentConfig` — defaults at `engine.rs:201-223` | **No** — only `#[derive(Debug, Clone)]` (`engine.rs:153`) |
| `SubagentConfig` | `engine.rs:74-153` | `max_spawn_depth` (tools const), `soft_steps` (explorer const), `hard_step_multiplier=1.5`, `max_concurrent`, `semaphore_policy=Reject`, `roles{explorer,reviewer(soft=Some(reviewer const))}`, `soft_cap=None` (runtime-resolved per child) | No (`Debug, Clone, PartialEq`) |
| `PolicyConfig` | `crates/aragent-engine/src/policy.rs:584-587` | `default: PolicyAction = Allow` (YOLO, `:589-598`), `overrides: HashMap<String,PolicyAction>`; `action_for` :605-623 (override wins, known→default, unknown→Deny) | **Yes** — `Serialize, Deserialize, #[serde(default)]` (:582-583) |
| `ToolPolicy` (live handle) | `policy.rs:631-660` | `RwLock<PolicyConfig>` + `Arc<RwLock<HashSet>>` allow-always cache; `set_override`/`remove_override`/`replace_config`/`apply_mode` (:669-703); Clone snapshots config but **shares** cache (:640-647) | — |
| `RouterConfig` | `crates/aragent-android/src/router.rs:27-33` | `base_url: String` (pub), `allow_remote_api_url: bool=false` (pub), `api_key: String` (**private**, redacted in Debug :35-43); validating ctors `new`/`with_loopback_optional_key`/`with_remote_api_url` (:46-85) | No |

### Construction sites (all `::default()` + mutation; no file read anywhere)

- **CLI** `crates/aragent-cli/src/main.rs:144-165`: `EngineConfig::default()` then `max_steps=args.max_steps` (clap default **100**, :44 — differs from engine 50), `fast_model`, `semaphore_policy=Queue`, subagent depth/steps/multiplier from flags (:37-96). `RouterConfig::with_loopback_optional_key|with_remote_api_url` (:140-143) from `--api-url` (default `http://127.0.0.1:8299`) + `--api-key`/`ARAGENT_API_KEY`. `PolicyConfig::default()` wrapped in `BashAwarePolicy(ToolPolicy)` (:190). No config file: `config_root` is `$HOME/.aragent` (fallback `<workspace>/.aragent`) used only for `sessions/`, memory DB, skills scan (:117-120,174-176).
- **Android** `crates/aragent-android/src/bridge.rs:1388-1391`: `EngineConfig::default()` + `HostRamProfile{HIGH,LOW}` overrides (`snapshot_cap_bytes`, `max_concurrent_read_only_tools`, `semaphore_policy`) (:1273-1300); `RouterConfig::new` loopback-only (:1455); `PolicyConfig::default()` (:1457). JNI `Bridge::new(sessions_dir, workspace_dir, router_url, router_api_key, total_mem_mb)`.
- **Host** `AppHost.config: EngineConfig` by value (`app_host.rs:124`; B2 cited :129 at old HEAD), taken in `new`/`new_with_extra` (:145,:179); subagent semaphore built **once** from config at construction (:181-185) — live subagent changes need semaphore swap.
- **Session open**: `SessionActor::new(..., self.config.clone(), ...)` (`app_host.rs:1373-1395`, second site :1983 for subagent children) → actor owns its copy (`session_actor.rs:246`). `SnapshotStore` sized once from `config.snapshot_cap_bytes` at actor construction (`session_actor.rs:~324`).

### How changes reach sessions today

- `EngineConfig`: **next session only** — actor copy is immutable; no setter on `AppHost` or actor. Host-side reads of the host copy: spawner clone (`app_host.rs:303`), `default_workspace` (:452-461), system-prompt token estimate (:1274), roster `edit_mode` for breakdown (:1282).
- `PolicyConfig` matrix: **live today** — `Arc<dyn Policy>` shared into actor; `policy.set` RPC → `ToolPolicy::apply_mode/set_override` under RwLock. Android persists permission mode **only after engine ack** (`AndroidAgentRuntime.kt:597-613`).
- `RouterConfig`: immutable inside `RouterModelGateway` (`router.rs:241`) — Bridge restart only.
- Kotlin prefs: permission → live via `policy.set`; thinking level → per-turn `turn.prompt` (`reasoning_effort`); theme → UI-only.

## 2. File-format evidence (TOML vs JSONC vs YAML)

### Dependency facts (Cargo.toml / Cargo.lock at HEAD)

- Workspace `Cargo.toml:291` `serde_json = "1.0"` (`preserve_order`, `raw_value`); `:297` `toml = "1.1"` declared. Lock: `serde_json 1.0.157` (`Cargo.lock:4717`), `toml 1.1.4+spec-1.1.0` with deps `indexmap, serde_core, serde_spanned, toml_datetime, toml_parser, toml_writer, winnow 1.0.4` (`Cargo.lock:5140-5153`).
- Sole lockfile dependent of `toml` is **`pi-shell`** (`Cargo.lock:4134-4156`) — i.e. the TOML parser stack is already compiled into workspace binaries that link pi-shell, but **not** into `aragent-engine`/`aragent-android` today: `crates/aragent-engine/Cargo.toml:11-14` depends only on `serde` + `serde_json` (same for android/cli). Adding `toml` to engine pulls `toml_parser/toml_datetime/serde_spanned/winnow` into the engine/android `.so` — new code there, but zero new crates.io packages workspace-wide.
- **`toml_edit`: absent from Cargo.lock** (0 hits). **`serde_yaml`/`serde_yml`: absent** (0 hits).

### Comments / round-trip editing

- **TOML + `toml_edit`**: docs.rs — "parse and modify toml documents, while preserving comments, spaces and relative order of items" ([docs.rs/toml_edit](https://docs.rs/toml_edit/latest/toml_edit/)); the serde `toml` crate itself points format-preserving editors there ([docs.rs/toml](https://docs.rs/toml/latest)) — i.e. plain `toml::from_str`→serialize **loses comments**. Caveats documented: does not preserve lack-of-trailing-newline, dotted-key order. License **MIT OR Apache-2.0** verified at concrete SHA: `crates/toml_edit/LICENSE-MIT` + `LICENSE-APACHE` at `a7a9611ec4dc9f063890a5a8d47682d7259e140c` in toml-rs/toml.
- **JSONC**: `serde_json` rejects comments natively; `json_comments 0.2.2` stripped-comments adapter (Apache-2.0, LICENSE at [docs.rs/crate/json_comments](https://docs.rs/crate/json_comments/latest/source/LICENSE)) enables parse, but comments are **discarded** before parsing — any programmatic rewrite via `serde_json::Value` (already dep, `preserve_order` keeps key order only) destroys hint comments. No comment-preserving JSON editor in current deps. Two viable shapes: parse-only JSONC with regenerate-on-save (comments lost on first programmatic edit), or keep comments only in a generated template never rewritten.
- **YAML**: hand-edit friendliest, but `serde_yaml 0.9.34` is deprecated/unmaintained — upstream archived, maintainer "not planning to publish further versions" (2024-03-25, [dtolnay/serde-yaml releases](https://github.com/dtolnay/serde-yaml/releases/tag/0.9.34)); underlying `unsafe-libyaml` flagged unmaintained RUSTSEC-2024-0449. Maintained forks exist (`yaml_serde`, `serde_yaml_ng`) but each is a **new** dependency + license/maintenance audit. Round-trip comment loss same as JSONC; indentation/anchor/tab footguns are worst of the three for Termux hand-editing and strict validation.

### Readability / fit

- TOML: flat `key = value` + `[section]` headers map 1:1 onto a flat ~40-65-knob `AppConfig`; `#` comments native; types strict (ints/bools/strings/arrays); no indentation sensitivity — safest for hand-editing in Termux and for a generated hint file that users edit in place.
- `.so` reasoning: TOML parse in engine = parser stack already in lock via pi-shell (above); `toml_edit` need only live in the **host-side writer** (CLI/bridge do file IO there anyway), keeping engine to pure parse+validate per the 0-`std::fs` invariant. JSONC parse = `json_comments` is 8.1 KB / ~266 LOC, negligible either way.

**Evidence lean (parent decides):** TOML for the file, `toml` (already locked) for engine-side parse/validation, `toml_edit` confined to host-side programmatic edits so generated hint comments survive. JSONC only if rewrite-on-save comment loss is acceptable; YAML weakest on dependency risk.

## 3. `AgentPreferences.kt` migration surface

**Mechanism:** Preferences **DataStore** (not raw SharedPreferences) — two stores `agent_last_session` / `agent_router_keys` (`AgentPreferences.kt:246-247`), delegates with `ReplaceFileCorruptionHandler{empty}` + one-time `SharedPreferencesMigration` from legacy SP files of the same names (:26-43). **UI process only** — `:server`/`:router` processes must never construct it (:15-21). All reads fall back to default + `DiagLog.w` on `IOException`.

Keys (all in `agent_last_session` store, companion `:249-253`):

| Key | Type | Default / normalization | Migration relevance |
|---|---|---|---|
| `theme_mode` | String | `"dark"`; only `"light"` passes, else dark (:130-136) | → `ui.theme` candidate |
| `permission_mode` | String | `"yolo"`; whitelist `{yolo,accept,prompt,readonly}` (:167-172,256-257); persisted **only after engine `policy.set` ack** (`AndroidAgentRuntime.kt:597-613`) | → policy preset/mode candidate; preserve ack-before-persist semantics |
| `custom_thinking_level` | String? | `null` when unset; `normalizeCustomThinkingLevel`, empty→removed (:204-215) | → default thinking level candidate |
| `last_session_id` | String? | `null`/blank→removed (:54) | session-ephemeral — arguably stays out of config.toml |
| `verbose_until_epoch_ms` | Long | `0`; `<=0`→removed (:92) | ephemeral deadline — stays out |

`agent_router_keys` store holds **encrypted credential blobs only** (`RouterCredentials`) — secrets, explicitly not a config-migration target.

## 4. Class K/L plumbing reality

### Latch sites

- `LatchedBands` (`context_build.rs:48-53`, hashes in `new` :57-62): built **once on first turn** in `turn_context_blocks` (`session_actor.rs:1719-1750`); a cancelled first turn leaves it `None` (:1733-1737). Stored `Option<Arc<LatchedBands>>` (:249). `refresh_volatile` per turn = model line only (`context_build.rs:73-77`, applied :1751-1752); `refresh_dynamic` only at compaction/rewind (`context_build.rs:66-69`, `refresh_latched_dynamic` `session_actor.rs:~1768-1785`).
- `RosterLatch` (`domain.rs:228-235`): built in `build_model_request` (`turn_loop.rs:905-920`), rebuilt **only when model changes**; uses `config.edit_mode` at :908 — a live `edit_mode` change is silently ignored until model switch (must invalidate latch or latch the field).
- `SnapshotStore` capacity from `config.snapshot_cap_bytes` at actor open — structural, not live-resizable.

### What `Arc<RwLock<AppConfig>>` would touch (per-turn/step/call read sites)

Actor-owned `config` reads today — each becomes a lock-read snapshot (precedent: `ToolPolicy.config()` `policy.rs:655-660`, `model_windows: Arc<RwLock<...>>`):

- Per turn: `max_steps` (`session_actor.rs:1796,1805`), `subagents.soft_cap` (:1797), `max_text_bytes` (:517 prompt validation, :849), compaction params via `&self.config` at step boundary (`turn_loop.rs:1654`).
- Per step: `stream_retries` (`session_actor.rs:1881`, consumed in `consume_attempt`), roster `edit_mode` (`turn_loop.rs:908`, latch-gated), `max_concurrent_read_only_tools` (`turn_loop.rs:1814` per tool batch).
- First-turn-only (= Class K freeze point): `&self.config` into `build_bands` (`session_actor.rs:1739`) — feeds Frozen/Stable (system/append prompt, `context_files`, workspace block).
- Host-side: `default_workspace` (`app_host.rs:452-461`), spawner config clone (:303), semaphore built once (:181-185).

Minimum shape consistent with B2 (`research-att26...md:110-126`): keep a **latched K snapshot cloned at actor open** next to `LatchedBands`/`RosterLatch`, and share `Arc<RwLock<AppConfig>>` for L fields read at the sites above; `ToolPolicy`'s existing RwLock handle is the in-tree pattern to copy.
