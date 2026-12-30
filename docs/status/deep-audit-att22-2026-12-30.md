---
title: "Глубокий аудит rust-agent после ATT-22 (HEAD 0dcfd3f1 + фикс-батч): ядро/UI vs доноры, blind spots, переоценка отложенного"
kind: status
status: active
date: 2026-12-30
updated: 2026-12-30
domain: cross-platform
---

# Глубокий аудит `~/rust-agent` после ATT-22 (2026-12-30)

Read-only аудит по брифу из 5 направлений: 6 скаутов (покрытие
Supplement 5, снимок HEAD+доноры, A ядро/хост/CLI, B UI/UX, C blind
spots, D отложенное/отвергнутое) + родительская выборочная проверка
ключевых утверждений по коду (раздел 8) + свежие независимые ревью
всех слайсов ATT-22 (13 ревьюеров, фикс-батч после них). Тяжёлых
сборок не запускалось; утверждения скаутов без пометки «проверено
родителем» — по их `file:line`.

## 1. Снимок HEAD

- Аудит: `0dcfd3f1` (2026-12-30). После аудита приземлён фикс-батч
  свежих ревью: `e7a19af4` (rewind P1 compile + AllowAlways
  clear-after-join), `1c56acf3` (jump-pill band), `580772d0`
  (digest callCount), `00baa20d`/`c00431c5` (TailFollow), `ca1b1fb3`
  (blank copy), `c04637ee` (import/alpha/docs), `1342df6b` (mod-3
  gate round 2), `4b14ab11` (test named-args + baseline prune).
- Здоровье: ядро — инварианты держатся (portability, токены, KV-банды,
  fold-паритет по архитектуре); Android-хост — bridge/JNI надёжны,
  но есть P1-долги ресурсов (раздел 4); UI — волны 1–4 + 5.1–5.3
  ATT-22 реально в коде с тестами (PlanScout), статус-доки отстают;
  CLI — минимален, свои баги есть (B7).
- Доноры локально: `~/tmp/omp2-src` (`2f92f3b5`, MIT),
  `~/tmp/omp2-blyzer` (`c2ebfb06`, MIT), `~/omp-ts-latest`
  (`a5437f9f`, MIT) — рабочие деревья. research-v3 клоны
  (opencode/cline/aider/gemini-cli/continue/Roo-Code/plandex) —
  только `.git`, без рабочего дерева: UI/код-факты по ним
  недоступны, лицензии локально не верифицируются. codex/goose —
  локальных клонов нет (только API-пины в research-v3). brush —
  vendored в дереве (MIT).

## 2. Ядро / хост / безопасность / CLI vs доноры

| ID | Зона | Сейчас (file:line) | У донора | Эффект / риски | Вердикт |
|---|---|---|---|---|---|
| D1 | max_steps родителя | `turn_loop.rs:785-791` — мгновенный `finish_failed_pending`, wrap-up только субагентам (`:823-842`) | omp2 `loop.rs:235-262` — один разрешённый wrap-up запрос с notice | Родительский ход на 50/100 шагах умирает без сальважа; KV-нейтрально при эфемерной реализации (паттерн субагента) | **Take Now** |
| D2 | eval literal-wrap | `aragent-android/policy.rs:1373-1377` — eval/exec/compile промптят только при динамическом аргументе; литерал проходит без Prompt (проверено родителем) | Донора нет (TS eval — другая поверхность) | Деструктив в `eval("…")` обходит Prompt-тир под YOLO | **Fix Now**: промпт на любой такой callee или рекурсивный скан литерала |
| D3 | edit mode-check после approval | `tools/edit.rs:204-212` prepare без mode → approval → проверка `:470` | — | Ask тратится на гарантированно падающий вызов; частота низкая (схема ростера режет `input`) | Take Now (пробросить mode в prepare) |
| D4 | `:outline` skip атрибутов | `pi-ast/outline.rs:59-67` — skip только однострочных `@`/`#[` | — | Multi-line Rust-атрибуты ломают сигнатуры/диапазоны (уже известный P3, всплыл снова) | **Fix Now**: bracket-aware skip + тест |
| H1 | thinking субагентов | `app_host.rs:1816` hardcode `None` | Донор не подтверждён | Дети молча на дефолте провайдера | Measure First (уточнить намерение) |
| H2 | salvage usage | `app_host.rs:1704-1725` неполный путь без compaction/synthetic | — | Возможный недоучёт трат родителя | Measure First (ScriptedModel тест) |
| H3 | empty-stop счётчик | `turn_loop.rs:1361-1382` steer после 3-го strike не сбрасывает счётчик | Классификация совпадает с донором | Редкий преждевременный терминал | Take Now (1 строка + тест) или Skip |

Чистые зоны (подтверждено скаутами + выборочно родителем): portable-
ядро (std::fs только в тестах), токенный инвариант, retry veto после
первой дельты, ContextOverflow в обоих хопах + реактивная компактизация,
empty-stop классификация = донор, length-truncated вызовы не
исполняются, steer mid-batch, LoopGuard/exact_cycle caps, KV-банды
без mid-history мутаций, fold-паритет архитектурой, SSRF-пины,
единый redact на экспорте/логах.

## 3. UI/UX (Android + CLI) vs доноры

Fix Now:
- **B1** Дисконнект оставляет running-тулы спиннинговыми навсегда:
  `finishStreaming` чистит только сообщения; reopen показывает
  Cancelled-плейсхолдеры. Live≠reopen.
- **B2** Кнопка закрытия (X) очереди approval на самом деле
  `respondApproval(DENY)` головы (`AgentSheets.kt:482-490`,
  `AskCoordinator.kt:233` — проверено родителем): тап «свернуть»
  молча отклоняет gated-вызов. Сворачивание уже есть свайпом.
- **B3** Конкурентные ask перезаписывают друг друга: approvals
  стоят в очереди, а `onAskRequested` заменяет `state.ask` целиком
  (`AskCoordinator.kt:140-170` — проверено родителем). Второй ask
  (параллельные субагенты) уничтожает первую карточку.
- **B4** Отменённые/прерванные тулы рендерятся Failed: benign-skip
  падает в `Failed` вид, а дайджест их из счётчиков исключает —
  противоречивые сигналы (reopen Cancelled — ровно эта форма).

Take Now (мобильный ROI, 392dp):
- **B5** IME Enter всегда шлёт, даже в развёрнутом композере —
  нет пути для newline; в стриминге Enter случайно стеерит.
- **B6** Поле причины Deny рендерится всегда (~56dp карточки
  approval); раскрывать после тапа Deny, паритет CLI `r <reason>`.
- **B7** TodoFloatingBar тап-цель 30dp < 48dp токена.
- **B8** Gap-строки диффа — мёртвый текст «···», хендлер раскрытия
  не подключён при существующем state; раскрытие только FullView.

Measure First: B9 preview-скан O(n) на каждую дельту в
`projectFeed` (мемоизация split); B10 live SessionStats инкременты
(самоисцеляются снимком); B11 CLI: один непарсибельный токен в
multi-select ask отменяет все вопросы (`main.rs:730-745`);
B12 live cancelled-ask: после `TurnFinished(Cancelled)` карточка ask
остаётся с `cancelled=true`, при reopen её нет (ScoutB a5).

Не переносить с desktop/TUI: keyboard-first approval shortcuts,
`$`-стоимость в футерах (осознанно убрана), блокирующий stdin
approval, hover/multi-pane дифф-хром. Approval Deny/Allow текстом —
осознанное исключение из icon-only (деструктив яснее кнопкой с
подписью; зафиксировано как расхождение с абсолютной формулировкой
правила в доках — см. PlanScout §icon-only).

## 4. Blind spots (реестр C, приоритет)

P1:
- **C1 checkpoint-ы pi-vcs без GC**: каждый ход пишет tree+blobs+
  loose ref `refs/aragent/checkpoints/<sid>/<seq>`
  (`session_actor.rs:732-744`, `pi-vcs mutate.rs:408-413`);
  GitPort умеет только create/restore (`ports.rs:1804-1806` —
  проверено родителем), delete/prune/pack нет; session.delete
  чекпоинты не трогает. Монотонный рост `.git` пользовательских репо.
- **C2 Hooks/TTSR — мёртвый код**: pipeline полностью wired, но
  ни один продакшн-вызыватель не ставит хуки (`set_hooks`/
  `HookPipeline::new` только в тестах — проверено родителем);
  `.aragent/hooks/**` protected, но лоадера нет.
- **C3 Artifact store**: бюджет 256 MiB reject-not-evict
  (`artifacts.rs:186-188`), осиротевшие после краша каталоги
  никогда не чистятся (cleanup только через session.delete).

P2 (выжимка): blob-CAS GC только при delete сессий; memory DB без
purge/VACUUM + мёртвая `memory_embeddings` DDL + write-amp на recall;
`.aragent-tmp` без квоты/свипа; неатомарная запись checkpoint ref
(`mutate.rs:2011-2022` plain fs::write); DDG-парсер строковым
матчингом без retry; генераторы контрактов regex-хрупкие;
detekt-baseline ~1190 подавлений как магнит долга; секреты в ≥3
копиях (parity только тестами).

P3: pi-ast android-грамматики узкие (12+Java/Kotlin, задокументировано);
parse-cache без прод-вызывателей; `stored_bytes()` O(store) на put;
fork vs open разная деградация на битом журнале; `[H]` memory recall
потолок (FTS5 bm25 без embeddings, `recent_index` капы 64 строки/4 KiB);
`next_ids` в artifact store чистится только на dispose.

Гипотезы [H]: workspace-эвикшн диспоузит только eval-ядра; env-мутации
eval-сессии персистят между ячейками; bridge-overflow resync за idle-
fence может откладываться бесконечно на непрерывном стриме;
нет onConfigurationChanged-обработки (риск низкий: loopback).

Чистые зоны: bridge queue/resync бюджеты, HostRamProfile::LOW,
JNI catch_unwind + panic hook, journal torn-tail recovery,
eval kernel lifecycle (kill_on_drop/setsid/watchdog), walker
дедлайны/отмена/капы, panic=unwind/16KB ELF/rustls+ring в манифестах.

## 5. Переоценка отложенного и отвергнутого (D)

Модули (все по-прежнему отложены, верно): SettingsCatalog/AutoProfile
(нет settings-поверхности), aragent-host (триггер «2-й потребитель»
формально мет, ROI≈0, риск рефактора высок), aragent-daemon (нет
второго клиента), aragent-mcp (rmcp вендорнут, нужен owner-go +
host-решение; линк в .so — цена), aragent-ssh (нет боли; предпочесть
внешний ssh-процесс), aragent-codegraph (почти Permanent Reject как
crate: внешний MCP + pi-ast map/outline уже закрывают), Hash-Todo
(нужен E.3 опыт), PR 4.7b сужен (Worker/detached без доказательств
боли, высший safety-risk).

Идеи: 12 из 16 ранее отвергнутых уже реализованы на HEAD (input_limit
split, EmptyCompletion, exact_cycle, omission warn-only, unified
secrets+export redact, scoped Always, manual compact, 3-way rewind,
collapsed bash, MarkdownBuffer-эквивалент RichContent token-tree,
fuzzy path score чистым путём без MPL-nucleо, outline через map_code,
LAN-block в web_fetch). Вечные Reject: per-turn mid-history prune
(KV-сброс), blocking omission-вариант, write-time journal redaction,
LAN allow-исключения, буквальный MarkdownBuffer. Остались открыты
только: justification в policy-правилах (нужен wire-шаг enum→struct +
доказательства боли Deny) и depth=1 на low-RAM (дёшево, ~5 LOC, но
нужны замеры OOM/ANR от depth-2).

## 6. Дорожная карта

Немедленно (P1/P2 баги):
1. B2 approval-X = deny головы: переименовать/перепривязать на
   collapse (свайп уже есть) — UX-ловушка с деструктивным эффектом.
2. B3 очередь ask по образцу approval-очереди.
3. B1 settle running-тулов в disconnect-пути (live=reopen).
4. B4 Cancelled kind в таксономии статусов (или benign-skip в
   neutral-вид) — снимает противоречие дайджест/карточка.
5. D2 eval prompt на литерал; D4 outline bracket-skip.
6. C1 GC чекпоинтов: delete/prune refs старше N / при delete сессии
   + pack-refs периодически (иначе user .git растёт без предела).

Следующая волна (ROI):
7. D1 wrap-up запрос при max_steps (паттерн субагента, KV-нейтрально).
8. B5/B6/B7/B8 мобильные правки (IME newline, deny-reason по тапу,
   48dp TodoFloatingBar, тап-раскрытие gap-строк).
9. C3 artifact evict-not-reject + свип сирот при старте; C2 решить:
   либо лоадер хуков из `.aragent/hooks`, либо честно удалить pipeline.
10. D3 edit mode в prepare; H3 empty-stop reset.

После замеров: H1 thinking-наследование (уточнить намерение), H2
salvage usage тест, B9 O(n) split мемоизация, B12 cancelled-ask
live/reopen reconcile, depth=1 low-RAM,
C-гипотезы (eval env-изоляция, overflow-resync bound).

Осознанно не делать: desktop-паттерны из раздела 3(c); per-turn prune;
LAN allow; MPL/GPL порты; aragent-host/mcp/daemon без названных
триггеров; settings-поверхность без owner-go.

## 7. Пробелы проверки и решения для владельца

Не проверено: доноры research-v3 без рабочего дерева (opencode и
прочие — только пины); codex/goose локально отсутствуют; runtime-
поведение (bridge resync под нагрузкой, eval env-персистентность,
device smoke 90Hz/PSS/SAF/Binder из 5.6 — не выполнен);
`evict_to_budget` вызыватель blob-CAS не верифицирован в проходе C.

Решения владельца (не решаются из кода):
1. ApprovalCard Deny/Allow текстом vs icon-only: абсолютное правило
   «все кнопки — иконки» против деструктивной ясности. Зафиксировать
   исключение в доках или переделать approval в иконки с
   contentDescription.
2. Hooks/TTSR: лоадер из `.aragent/hooks` (фича) или удаление
   pipeline (мёртвый код ~сколько-то сотен строк)? Сейчас обещание
   `.aragent/hooks/**` protected paths без исполнения вводит в
   заблуждение.
3. Checkpoint GC политика: хранить все чекпоинты (rewind в любую
   точку) vs капить по числу/возрасту с потерей глубокого rewind.
4. 5.4 All-files sheet: мокап готов (`all-files-sheet-mockup.html`),
   вход — сайдбар или шапка чата; после ок — реализация по макету.
5. E.3 + device smoke (5.6): заблокированы квотой эндпоинта
   (HTTP 402) и отсутствием устройства; нужны провайдер/квота.

## 8. Родительская проверка утверждений скаутов

Выборочно перепроверено по коду (2026-12-30, HEAD на момент аудита
`0dcfd3f1`):
- D2 eval literal-wrap — подтверждено (`policy.rs:1373-1377`).
- D1 max_steps без wrap-up — подтверждено (`turn_loop.rs:785-791`).
- C1 GitPort без delete — подтверждено (trait: create/restore/write_tree).
- C2_hooks без продакшн-вызывателей — подтверждено (grep вне тестов пуст).
- B2 dismiss=DENY — подтверждено (`AskCoordinator.kt:233`).
- B3 ask overwrite — подтверждено (`state.update { copy(ask = UiAsk(...)) }`).
- PlanScout «2.2 variant A drawBehind» — **ОШИБКА скаута**: в коде
  variant B (SpanStyle bg alpha 0.5, `RichContent.kt` appendInlineCodePill
  комментарий это прямо фиксирует); вердикту по существу не вредит.
- Расхождение доков: `PLAN.md` Supplement 5 и
  `plan-execution-state.md` говорят «волна 5 не начата», хотя
  5.1 (`4550751c`), 5.2 (`bc50949d`), 5.3 (`7c47a6ad`) в HEAD —
  обновить обеими сторонами при коммите docs-sync волны 5.
- Свежие ревью ATT-22 (13 шт.) дополнительно нашли и закрыли:
  AllowAlways clear-гонки (F12), jump-pill band (F13), mod-3 gate
  round 2 (F21), digest callCount + slot cross (F31), TailFollow
  shrink-clamp (F32), blank Copy (F33), rewind compile P1 (F52).

## 9. Покрытие скаутов (проверка полноты)

Аудит собран из шести скаутов; ниже — где каждый представлен.
Сжатие осознанное: сырые таблицы скаутов не воспроизводятся,
но находки с IDs и ключевые условия возврата сохранены.

- **PlanScout** (покрытие Supplement 5): per-slice done/missing —
  разделы 1, 7 (5.4/5.6), 8 (doc drift, variant B correction).
  Дополнительно из PlanScout: icon-only partial включает текстовые
  кнопки Ask sheet и Stop-иконку 4.1 вместо буквальной текстовой
  пилюли; 1.4 cold-models реализован Kotlin-side (Go-патч без теста,
  PSS без in-repo замера); 5.1 «FlowRow» по факту two-tier `Row`;
  5.5 на audit HEAD: single-line outline skip уже был, salvage
  usage / fd lazy / artifacts scan в
  `restore_inactive_rewind_checkpoint` оставались без кодовых
  якорей (в этом аудите salvage — H2, outline multi-line — D4;
  fd/artifacts-scan остаются PlanScout P3).
- **ScoutBase** (HEAD + доноры): раздел 1 (снапшот, доступность
  доноров). Детальные SHA/license по research-v3, инвентарь
  предыдущих аудитов и module map сжаты до классов доступности
  доноров и рисков по модулям в разделах 2/4.
- **ScoutA** (ядро/хост/CLI): D1–D4, H1–H3 — раздел 2; checked-clean
  зоны — абзац «Чистые зоны» раздела 2; непроверенные donor-зоны —
  раздел 7.
- **ScoutB** (UI/UX): a1–a4 → B1–B4; b1–b5 → B5–B9 (diff gaps —
  B8, O(n) preview — B9); a6 → B10; a7 → B11; a5 → B12.
  Do-not-port из (c) — разделы 3/6; checked-clean UI-инварианты
  сжаты в разделы 1–3.
- **ScoutC** (blind spots): P1 → C1–C3, P2/P3 — раздел 4;
  гипотезы `[H]` — раздел 4; checked-clean — раздел 4;
  `evict_to_budget` caller не верифицирован — раздел 7.
- **ScoutD** (отложенное/отвергнутое): deferred modules — абзац 1
  раздела 5; rejected ideas — абзац 2 раздела 5, включая open
  justification (wire-change) и depth=1 low-RAM (нужен замер).
- Родительская проверка (раздел 8) выборочная, не исчерпывающая:
  перепроверены D1, D2, C1, C2, B2, B3 и ошибка PlanScout по 2.2;
  остальные утверждения скаутов приняты по их `file:line`.
