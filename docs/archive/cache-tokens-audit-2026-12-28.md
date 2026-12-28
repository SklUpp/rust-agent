---
title: "Cache-token chain audit: CPA → host → engine → Kotlin → footer vs OMP (2026-12-28)"
kind: archive
status: superseded
date: 2026-12-28
updated: 2026-12-29
superseded_by: "docs/status/unified-continuation-plan.md"
archived_reason: "аудит кэш-токенов закрыт паритетом usage-row (B23)"
domain: cross-platform
---

# Аудит кэш-токенов: цепочка CPA → host → engine → Kotlin → футер, сверка с OMP

> Read-only аудит скаута `CacheAudit`, два прохода. Scope: HEAD `c2497468+`
> (rust-agent), `~/omp-ts-latest`, `router-android/.cpa-src`. Правок не вносилось.

## Цепочка (фактические поля и якоря)

**CPA → host.** Хост запрашивает `/v1/chat/completions` с `stream_options.include_usage`
(`crates/aragent-android/src/router.rs:1297-1306`). Все CPA→OpenAI трансляторы отдают
**inclusive** `prompt_tokens` (подмножества внутри), никогда Anthropic-exclusive форму:
Claude — `prompt = input+creation+read`, `cached_tokens=read`, оба write-поля всегда
(`.cpa-src/.../claude_openai_response.go:60-99,386-416`); Codex — inclusive, details только
если upstream прислал (`codex_openai_response.go:229-240,1673-1686`); Gemini — inclusive,
read только если >0, write никогда (`gemini_openai_response.go:658-668`); OpenAI-совместимые
(DeepSeek) — чанк verbatim (`openai_openai_response.go:22-44`). Топ-левел `router-android`
usage не трогает. Исходник `cpa-opencode-go` (v0.4.3, `.so` на сборке) в репозитории отсутствует —
его usage-форма не аудируется из дерева (device-pending).

**Host parser.** `parse_usage` (`crates/aragent-android/src/router/sse/usage.rs:105-310`):
first-positive цепочки по всем написаниями полей (incl. DeepSeek hit/miss), нормализация в
disjoint `(input, cache_read, cache_write)`: inclusive → `input = prompt − read − write`
(saturating), DeepSeek-стиль → `input = prompt − read`, write=None; формы A–G задокументированы
в коде (`usage.rs:231-255`). Отсутствующее поле → `None`, явный `0` → `Some(0)`. Слияние чанков
стрима — per-field Some-overwrite (`sse/accumulator.rs:136-172`).

**Engine.** `ModelUsage` все поля `Option`, snake_case (`domain.rs:1423-1468`), едет в
`AssistantMessageData.usage` и живом `AgentEvent::AssistantMessage`; `TurnFinished` usage не несёт
(`domain.rs:1670-1680`) — итоги хода есть только в snapshot-fold. Неудавшиеся попытки складываются
в `pending_usage` и фолдятся **один раз** в следующее успешное сообщение (`turn_loop.rs:576-788`,
`take()` — без даблкаунта). `ContextUsage.used = input+read+write` (`domain.rs:1484-1491`).

**Kotlin.** DTO `@SerialName` точно совпадает с wire (`ProtocolDtos.kt:105-125`), `ignoreUnknownKeys`.
Live-аккумуляция один раз на событие (`AgentChatViewModel.kt:2222,2311`), snapshot load заменяет
статы целиком (`:801-826`) — без replay-даблкаунта. Футер хода: локальная сумма по сообщениям
(`TimelineProjector.kt:908-913`), backend предпочитается только когда >0 (`:942-948`), во время
активного хода backend=null (`:805`).

**Рендер.** Фолдинг `messagePromptTokens = tokensIn + cacheWrite` (null только если оба null,
`ChatTimelineComponents.kt:754-759`) — **точно как OMP `billedInput`** (ниже). Сегмент `cache` в
футере хода — только при `cacheRead > 0` (`ChatTurnFooter.kt:80-83,277-285`), `formatTokens` —
`<1000` raw, иначе `%.1fk/M/B` (`core/ui/Formatters.kt:6-11`).

## Семантика OMP (свежий `~/omp-ts-latest`)

Канонические бакеты `Usage {input, output, cacheRead, cacheWrite, totalTokens}`,
`input` = non-cached input (`packages/catalog/src/types.ts:238-249`).
(a) Нормализованный `input` всегда disjoint: Anthropic — verbatim exclusive
(`packages/ai/src/providers/anthropic.ts:960-967`); OpenAI — `input = max(0, prompt−cached−write)`
(`openai-shared.ts:613-616`); Google — минус read с клампом read≤prompt (`google-shared.ts:564-580`).
(b) `cacheWrite` **всегда** фолдится в отображаемый input: `billedInput = input + cacheWrite`
(`packages/coding-agent/src/modes/view-model/overlays/usage-row.ts:36-38`), отдельного сегмента нет.
(c) Per-request строка: cache скрыт при `cacheRead == 0`
(`…/ui/overlays/panels/usage-row.tsx:70-72`); turn-сумма cache **не показывает никогда** —
«Cache reads re-read the context each request, so they stay out» (`TurnUsageSummary`, usage-row.ts).
(d) Turn tally аккумулирует billedInput/output/cost до non-toolUse стопа, cacheRead не аккумулирует.
(e) Гарды: `max(0,…)` везде; `firstPositiveNumber` — явный 0 в раннем написании не затеняет
позитив в позднем (`openai-completions.ts:572-577`); DeepSeek-детект требует top-level hit **и** miss
(`openai-completions.ts:2747`, `openai-shared.ts:607-616`).

## Расхождения (severity · класс · точка фикса)

- **D1 (medium, display)** — per-message `LegacyMessageFooter` показывает `cache 0` и плейсхолдер
  `cache –` при null (`ChatTimelineComponents.kt:778-785`, смонтирован `:238,451`), против правила
  футера хода и OMP (скрывать при 0). Самый вероятный видимый симптом «кэш сломан».
  Фикс: гейт `cacheRead?.takeIf { it > 0L }`, плейсхолдер убрать.
- **D2 (low–medium, design)** — футер хода показывает суммированный cache-сегмент
  (`ChatTurnFooter.kt:277-285,101-103`); OMP turn-summary cache не показывает по дизайну.
  Арифметика верна (Σ per-request). Решение за продуктом (см. отчёт пользователю).
- **D3 (low–medium, stale-sum)** — `TimelineProjector.kt:942-948` предпочитает backend >0
  по каждому полю независимо; ход, открытый на момент snapshot-fetch и завершившийся позже,
  покажет частичный snapshot-итог вместо полной локальной суммы. Фикс: `max(backend, local)`
  по числовым полям или убрать предпочтение backend.
- **D4 (low, accounting bucket only)** — Rust DeepSeek-детект шире OMP (принимает hit только из
  `prompt_tokens_details.cached_tokens`); OMP требует top-level hit+miss. Дисплей нейтрален
  (↑ одинаковый), расходится только сессионный бакет `cache_write_tokens`. Точка: `usage.rs` deepseek_style.
- **D5 (low, cosmetic)** — `Some(0)` из синтезированных нулей CPA Claude протекает в сессионные
  статы как 0 вместо absent; на дисплей влияет только через D1.
- **D6 (low, cosmetic)** — стрелки ↑/↓ вместо OMP ⤵/⤴; `formatTokens`: `999_950 → "1000.0k"`
  без промоушена в M (`Formatters.kt:9`); поведение OMP formatNumber не верифицировано.
- **D7 (legacy only)** — `:app`/`:feature:chat` парсер usage читает camelCase ключи и не понимает
  engine snake_case → usage null в legacy-сборке (`-PincludeLegacy=true`); дефолтный `:agent-app` корректен.
- **D8 (верифицировано, бага нет)** — даблкаунта нет нигде: disjoint-субтракция, pending через `take()`,
  snapshot заменяет (не инкрементит) статы. Нюанс атрибуции: pending-usage ложится на следующее
  сообщение (per-message футер включает прошлые пустые попытки; итог хода не страдает).

## Device-pending

1. Live-перехват SSE от CPA по семьям (Claude/Codex/Gemini/DeepSeek-passthrough и особенно
   opencode-go plugin модель): реально ли приходят `cached_tokens`/`cache_write_tokens` на проводе;
   отсутствующие upstream поля невосстановимы ниже по цепочке по построению.
2. Какая сборка запущена у пользователя (предполагается дефолтная `:agent-app`).
3. Видимость `LegacyMessageFooter` в пользовательской конфигурации (`!compact` гейт `:238,451`).
4. Триггер D3 (перезагрузка сессии посреди хода) на практике.

**Итог:** учёт CPA→host→engine→DTO верен по OMP-семантике; видимое «неверно» — D1 (+D2 по дизайну).
Рекомендация аудита: сначала D1, затем решение по D2, затем hardening D3.
