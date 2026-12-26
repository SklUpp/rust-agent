---
title: "Режимы edit и типизированные форматы для модели: проект и корректировки схем"
kind: status
status: active
date: 2026-12-26
updated: 2026-12-26
domain: core
---

# Режимы `edit`: проект и корректировки model-facing форматов

Документ проектирует **все возможные режимы редактирования** для нашего
агента и исправления уже существующих **типизированных форматов, которые
передаются модели**. Реализация — по фазам; в этом документе явно
разделены **Факт** (что уже есть в коде) и **Цель/проект** (что
предстоит сделать).

## 1. Границы решения

- **Не делать роутинг режимов по модели и не делать автоматический
  fallback** в коде. Выбор режима — явная настройка (`edit.mode`),
  задел для будущих settings; движок не угадывает модель и не
  подменяет режим молча.
- Роутинг под модели/семейства (`Claude → replace`,
  `Codex/GPT → apply_patch`, и т.д.) — только **справочная таблица** в
  §7, не исполняемая логика.
- Сохранять closed-schema/strict-подход (`deny_unknown_fields`,
  `Tool::validate`), без «тихого» выбрасывания неизвестных ключей.
  Алиасы форматов — только явно перечисленные в §3.
- Не добавлять новые tool-имена для каждого режима: один `edit` с
  формой аргументов/режимом; `apply_patch` остаётся отдельным именем
  для Codex-совместимости (общий движок). `ast_edit` и `write` — не
  режимы `edit`, см. §4.
- Пути — строго relative в пределах workspace (`AbsPath::Reject`);
  работа с абсолютными путями вне workspace — отдельное будущее
  решение, не здесь.

## 2. Факт: что уже передаётся модели сейчас

| Tool | Текущая схема (факт) | Примечание |
|---|---|---|
| `edit` | `{path, old, new, edits?: [{old, new}]}`, `additionalProperties:false`; ровно одна из форм single/batch | `old`/`new` — Rust-имена; batch до 100, sequential stop-on-first; details `{path, diff, firstChangedLine?, entries, appliedCount, failedIndex?}` |
| `apply_patch` | `{patch: string}`, strict closed schema | Отдельный tool; envelope `*** Begin Patch` / Add/Update/Delete/Move; единственный model-facing параметр `patch`; details с `files`/`perFileResults`/`applied`/`failed` |
| `write` | `{path, content}` | Whole-file атомарная запись; `xd://resolve|reject` serving для staged `ast_edit` |
| `ast_edit` | `{ops:[{pat,out}], paths:[...]}`; служебный `op` только через `write xd://resolve` | Staged preview, не изменяет файл до resolve; `op` не должен рекламироваться модели |
| `read` | `{path, offset?, limit?}` + inline селекторы (`path:N-M`, `;`-список) | Для hashline пока не отдаёт `[path#TAG]` и не пишет snapshot |

`edit` сейчас не имеет алиасов `old_string`/`new_string`/`replace_all`;
`apply_patch` использует имя параметра `patch`, а не `input` как
OMP/Codex-режим; режимов `patch`/`hashline`/`sloppy` нет; `Workspace`
не хранит snapshot-теги; `apply_patch` и `edit` имеют разные shape
details.

## 3. Корректировка существующих model-facing форматов

### 3.1 `edit` — канонический replace

Целевой канонический формат должен совпадать с тем, что модели обучены
генерировать (Anthropic `str_replace` / Claude Code):

```json
{
  "path": "src/Foo.kt",
  "old_string": "old text",
  "new_string": "new text",
  "replace_all": false
}
```

- `old_string`/`new_string` — канонические имена; `replace_all`
  optional bool (default false).
- Для совместимости с существующими Rust-вызовами валидатор принимает
  `old`/`new` как алиасы: если оба имени заданы с разными значениями —
  ошибка; одинаковые — OK. В рекламируемой схеме (для модели) показывать
  только канонические имена `old_string`/`new_string`; `old`/`new` —
  legacy-алиас, не основной prompt.
- Одиночный replace требует **ровно одно** вхождение; при 0/>1 —
  подробная ошибка (ближайший матч / превью кандидатов), без silent
  fuzzy в v1.
- Batch-форма `edits: [{old,new}]` сейчас модель-видимая. Её не надо
  смешивать с `patch` JSON (см. §3.4): для канонического replace
  рекомендуется **не рекламировать** batch в prompt, оставив приём как
  legacy/внутренний; при переходе на `mode` выбрать отдельную форму
  (`mode=replace_batch`) или сохранить приём с явным описанием. Это
  исправляет конфликт имени `edits` и снижает риск, что Claude-модели
  начнут изобретать ключи во вложенных массивах.

### 3.2 `apply_patch` — Codex/V4A (решение отложено; см. §10)

- **Статус (2026-12-26):** обсуждение вариантов состоялось, выбор
  отложен пользователем. Текущий код принимает только `{patch: string}`
  (`tools/apply_patch.rs:422-463`), `input` отклоняется как неизвестный
  ключ; схема ниже — проект, не факт.
- Схему исправить на OMP/Codex-совместимую: `{ "input": "<envelope>" }`
  как каноническое имя; `patch` оставить входным алиасом (решение о
  бессрочности/удалении — D6 в §8/§10; оба одновременно — ошибка).
- Envelope: `*** Begin Patch` / `*** End Patch`, секции
  `*** Add File:`, `*** Delete File:`, `*** Update File:` (+ `*** Move to:`),
  hunks `@@` со строками ` `/`-`/`+`, `*** End of File`.
- Сохранить strict-парсер и текущие защиты: Add/Move не перезаписывают
  существующий файл; Update/Move читают целиком (отказ на truncation cap);
  CRLF/BOM нормализуются при матчинге и восстанавливаются при записи;
  курсор hunks не позволяет матчить текст до предыдущего hunks.
- Details выровнять с унифицированным shape (§5): `perFileResults`,
  `files`, `applied`, `failed`, `diff`, `firstChangedLine`.

### 3.3 `write` (whole-file)

- Схема остаётся `{path, content}`; это отдельный tool, не режим
  `edit`. Для будущих пресетов/настроек можно учитывать размер файла
  (не в этом проекте).
- Не смешивать с `edit`: для моделей, обученных на write, это
  единственный «whole-file» путь.

### 3.4 `edit` mode `patch` (JSON hunks)

Формат OMP `patch`:

```json
{
  "path": "src/Foo.kt",
  "edits": [
    {"op": "update", "diff": "@@ ..."}
  ]
}
```

- `edits[]` здесь имеет **другую форму**, чем текущий batch
  `{old,new}`; диспатч по ключам записи (`op`/`rename`/`diff` против
  `old`/`new`) должен быть строгим, с ошибкой при смешении форм.
- `op` ∈ `create|delete|update`; `rename` — non-overwriting move;
  `diff` — unified hunks **без обязательного счёта строк**; матчинг с
  fuzzy-лестницей (`exact → trim → …`) и превью неоднозначностей.
- В модель-рекламе не требовать `@@ -a,b +c,d`: просить контекстные
  hunks, счётчики игнорировать/пересчитывать.

### 3.5 `edit` mode `hashline`

См. §6. Схема `{ "input": "<hashline payload>" }`; payload — секции
`[PATH#TAG]` с ops `PUT`/`CUT`/`REM`/`MV` и gap-вставками.

### 3.6 `edit` mode `sloppy`

Схема `{ "input": "<sloppy payload>" }`; толерантный диалект для
известных слабых к hashline моделей. В v1 не реализуется; зарезервировать
enum и error «mode not available» при выборе в настройках.

### 3.7 `ast_edit`

- Оставить отдельным tool, не смешивать с `edit`; `op` (resolve/reject)
  — только внутренний служебный путь через `write xd://resolve|reject`,
  не рекламировать в schema модели.
- Унифицировать details по §5: `files[]` с path/diff/op, `staged`,
  `proposed`-состояние (UI заливает warning-тинтом, без подписи
  «Proposed»).
- `continue-vs-stop` при ошибке в batch — открытое решение (сейчас
  staged-resolve может продолжать независимые файлы; OMP multi-file
  останавливается на первой ошибке). Не менять без отдельного выбора.

## 4. Все режимы и фазы реализации

| Режим | Форма входа | Статус | Фаза |
|---|---|---|---|
| `replace` | `{path, old_string, new_string, replace_all?}` (+ алиасы `old/new`) | есть прототип `edit`; нужны имена/алиасы | A |
| `replace_batch` | `{path, edits:[{old,new}]}` | есть как legacy; не рекламировать в replace prompt | A (совместимость) |
| `apply_patch` | `{input}` (envelope V4A) | есть отдельный tool `{patch}`; решение об алиасе `input` отложено (§10) | A (deferred) |
| `patch` (JSON hunks) | `{path, edits:[{op?, rename?, diff?}]}` | нет | C |
| `hashline` | `{input}` (`[PATH#TAG]`, PUT/CUT/gap/REM/MV) | нет | B |
| `sloppy` | `{input}` | нет | D |
| `write` (whole-file) | `{path, content}` | есть отдельный tool | — |
| `ast_edit` | `{ops, paths}` staged | есть отдельный tool | — |

### Фаза A — schema corrections + settings seam

1. Ввести `EditMode` enum (`Replace`, `Patch`, `Hashline`, `ApplyPatch`,
   `Sloppy`) и `EditSettings`:
   `mode: EditMode` (default `Replace`), `fuzzy_match: bool` (false),
   `fuzzy_threshold: f32` (0.95), `enforce_seen_lines: bool` (false).
   Прокинуть из `EngineConfig`/`ToolContext` как задел для будущих
   settings; **без** auto-routing и **без** fallback.
2. `edit` schema/validation: канонические `old_string`/`new_string`,
   `replace_all`, алиасы `old`/`new`; batch оставить отдельным явным
   случаем; не менять текущий strict `deny_unknown_fields`.
3. `apply_patch`: `input` канонический, `patch` алиас; вынести общий
   envelope-executor для `apply_patch` tool и будущей ветки `edit{input}`.
4. Унифицировать typed `ToolExecution.details` (`path`, `diff`,
   `firstChangedLine`, `perFileResults`, `op`, `move`, `oldText`,
   `newText`, `applied`, `failed`, `cancelled`) в общий helper;
   не ломать UI-потребители, добавить тесты shape.
5. Документировать контракт `Workspace::edit_text` (exact-one, BOM/CRLF)
   в `ports.rs`; fuzzy — только в фазе C.

### Фаза B — hashline v1

См. §6. Обязательно вместе с read-side тегами/snapshot store; без этого
hashline не включать.

### Фаза C — patch JSON + fuzzy replace

- `replace` fuzzy-ladder в engine (exact → trim/unicode/prefix/substring →
  fuzzy, порог 0.95, dominant ≥0.97 и gap ≥0.08), точные ошибки с
  превью; `replace_all`; алиасы.
- JSON `patch` mode с матчингом без line-counts и hunk-вариантами;
  строгий диспатч `op/diff/rename` vs `old/new`.
- fuzzy-применение `apply_patch` — только после отдельного решения.

### Фаза D — sloppy и дополнительные режимы

- `sloppy` как явный режим/настройка; никакого автоматического fallback.
- JSON Patch/escaped JSON payload и Cursor describe-then-apply — не
  реализуются (см. §7); оставить только в документации как отклонённые.

## 5. Единый typed output/details

Цель — один shape для модели и UI (расширяет текущий `diff.rs`):

```text
EditDetails {
  path?: string,
  op?: "add" | "update" | "delete" | "move" | "replace" | "patch" | "hashline",
  diff?: string,
  firstChangedLine?: int,
  move?: string,
  oldText?: string,
  newText?: string,
  applied?: string[],
  failed?: string[],
  perFileResults?: Array<{
    path, diff, firstChangedLine?, op, isError, errorText?
  }>,
  staged?: bool,
  cancelled?: bool
}
```

- `edit` single/batch, `apply_patch`, `ast_edit`, будущие `patch`/`hashline`
  заполняют этот shape (поля optional, старые потребители UI читают
  подмножество).
- `perFileResults` обязателен для multi-file `edit`/`apply_patch`;
  для `ast_edit` — `files[]` + `staged`.
- Ошибки: `ok=false`, `content` с applied/NOT-applied подсказками,
  `error.code` (не `benign` для timeout/failed); отмена — отдельный
  `cancelled` + частичный output.

## 6. Hashline v1: спецификация

- **Tag:** `[PATH#XXXX]`, `XXXX = format!("{:04X}", xxh32(normalize(text)) & 0xFFFF)`;
  `normalize` = strip BOM, trim trailing `[ \t\r]` на строке; terminal
  newline не строка. `xxhash-rust` добавить в `aragent-engine` только
  после подтверждения D1 (иначе FNV-вариант, но теги разойдутся с OMP).
- **Ops v1:** `PUT N.=M:` (+ `+` строки), `PUT <N:`/`>N:`/`>$:`,
  `CUT N.=M`, `REM`, `MV DEST`. Отложено: `N*`/`>N*` (нет tree-sitter
  resolver в engine), `@name` registers/clipboard, recovery-remap и
  boundary-repair.
- **Проверка:** tag обязателен; live tag == tag → apply к live; иначе
  v1 — строгий reject с сообщением expected/actual и re-read (без
  remap). Seen-lines — только если `enforce_seen_lines=true`.
- **Применение:** prepare-all секций в памяти → commit последовательно;
  ошибка в середине: применённые остаются, отчёт applied/NOT-applied;
  no-op секция — ошибка. `REM + другие ops` — ошибка.
- **Read-side:** Фаза A — успешный `read` пишет snapshot
  `(path, tag, fullText, seenLines)`; Фаза B — добавляет строку
  `[path#TAG]` в read (по одной на multi-target) и сохраняет
  `{line}|{text}`; mutating tools пишут post-snapshot. Snapshot store на
  `ToolContext` (как `ast_state`): 256 путей × 4 версии × 64 MiB,
  mutex не удерживать через `.await`.
- **Обратная связь:** успешный edit отдаёт `[path#NEWTAG]` + numbered
  diff; модель может делать цепочку без re-read.

## 7. Роутинг под модели/семейства (документация, НЕ код)

Не реализовывать автоматический выбор; таблица — ориентир для будущих
пользовательских presets/settings и замеров телеметрии:

| Семейство/модель | Рекомендуемый режим | Основание |
|---|---|---|
| Claude / Claude Code | `replace` (плоская схема `old_string`/`new_string`) | Anthropic first-class `str_replace`, Claude Code prior; новые Claude регрессируют на чужих вложенных `edits[]` |
| GPT/Codex (GPT-4.1+, GPT-5) | `apply_patch` (V4A) | OpenAI заявляет «extensively trained» на V4A; первый вызов чистый |
| Gemini Flash, GLM, MiniMax, Grok | `hashline` | OMP-замеры: hashline > replace у этих семейств на части задач |
| DeepSeek | `patch` или `replace` | `patch`/hashline имеют противоречивые данные; unknown → replace |
| Qwen | `replace` | replace стабилен на всех замерах |
| Kimi, MiMo, DeepSeek V4 Flash, Step 3.7 Flash | `sloppy` (в OMP — fallback) | OMP исключает их из hashline; но у нас **нет** auto-fallback — только явный выбор |
| Неизвестная модель | `replace` | Самый безопасный формат; нет «провала» на необученных форматах |

Источники: OpenAI GPT-4.1 guide (V4A training), Anthropic text editor
docs, AaronCQL «The Harness Problem Is Also A Training Problem»
(2026-06-09), Stencil «The Harness Problem» (2026-02-12),
future-seems-so-good «The harness is in the weights» (2026-09-25),
ACL 2026 «To Diff or Not to Diff?», Aider edit-formats docs (2023).
Числа бенчмарков — ориентиры, не заменяют собственные замеры
first-call success/token cost; их не хардкодить в routing.

## 8. Решения и открытые пункты

Подтверждено пользователем:

- **D-EDIT-1:** роутинг режимов и fallback не реализовывать; выбор
  режима — настройка для будущих settings (позже прокинуть `edit.mode`).
- **D-EDIT-2:** все возможные режимы и корректировку существующих
  model-facing схем задокументировать сейчас; реализация — фазами.
- **D-EDIT-3:** `apply_patch` и `edit` сохраняют оба tool-имени; общий
  envelope-движок; `ast_edit` и `write` отдельно.
- **D-EDIT-4:** strict typed schemas и пути relative-only.
- **D-EDIT-5:** UI не отрисовывает `apply_patch` отдельной строкой или
  карточкой — в чате это `Edit` multi-file (по reference-прототипу
  `docs/Chat Containers Interactive Prototype.html`, собственной строки
  `ApplyPatch:` там нет). Как режим edit `apply_patch` скрыт от глаз и
  виден только в настройках (`edit.mode`); бэкенд сохраняет отдельное
  tool-имя (D-EDIT-3).

Нужны решения перед реализацией:

- **D1 tag:** OMP-точный `xxh32` low-16 (добавить `xxhash-rust` в
  `aragent-engine`) vs zero-dep FNV.
- **D2 read annotation:** `[path#TAG]` в content vs details-only/opt-in.
- **D3 schema selection:** как переключать schema по `edit.mode` при
  статическом `Tool::schema()` — контекстная фабрика в session или
  отдельная tool-регистрация? (без auto-routing).
- **D4 default:** `Replace` как default при отсутствии настройки
  (рекомендуется) или `Hashline` как в OMP.
- **D5 `patch` JSON:** делать в фазе C или отложить (сейчас `edits[]`
  занят legacy-batch).
- **D6 `apply_patch` alias — ОТЛОЖЕНО (2026-12-26):** варианты и якоря
  зафиксированы в §10; код пока `{patch}`, `input` не принимается.
  Предварительная рекомендация обсуждения (не решение): `{input}`
  канонический + `patch` постоянный алиас, с проверкой общего диспетчера
  `validate_tool_arguments` и компактным описанием envelope.
- **D7 `ast_edit` continue-vs-stop:** оставить текущее продолжение
  независимых файлов или OMP stop-on-first.

## 9. Приёмка реализации (когда начнётся)

- Канонический replace и алиасы покрыты тестами parse/validate/execute.
- `apply_patch` `{input}` + envelope-тесты Add/Update/Delete/Move,
  CRLF/BOM, truncation guard, cursor invariant.
- `hashline`: tag vectors, parser negative/positive, original-coordinate
  applier, stale-tag reject, read→edit→edit chaining, snapshot bounds.
- `patch`/fuzzy: occurrence previews, threshold/dominant tests, no
  silent misapply.
- Settings seam: явный `edit.mode`, отсутствие auto-routing/fallback,
  ошибка «mode unavailable» для нереализованных режимов.
- Потребители `edit`/`apply_patch`/`ast_edit`/UI обновлены на единый
  details shape; закрытые schemas и accepted-key ошибки сохранены.

## 10. Отложенное решение по `apply_patch`: `{input}` vs `{patch}` (2026-12-26)

Статус: **решение не принято, отложено пользователем**. Ниже только
варианты, факты-якоря и результаты обсуждения; ничего не выдаётся за
выбранное или реализованное.

### Факты текущего кода и OMP

- Наш tool: `crates/aragent-engine/src/tools/apply_patch.rs:422-431` —
  closed schema с единственным `properties.patch.string` и
  `required:["patch"]`; `description()` (`:418-420`) не описывает
  envelope; `validate()` (`:455-463`) вызывает `ensure_only_keys(&["patch"])`
  и `required_str(args, "patch")`; `execute()` читает `patch` (`:474`);
  `summarize()` читает `patch` (`:433-453`). Тесты и старые журналы
  используют ключ `patch` (`:671-676`, `tools/mod.rs` golden).
- Общий путь диспетчера: `engine.rs:2029-2047` `validate_tool_arguments`
  вызывает `Tool::validate` из `shared_registry()` (`tools/mod.rs:44-61`,
  всего 14 tools). Любой новый алиас обязан проходить этот путь, а не
  только прямой вызов `ApplyPatchTool::validate`.
- UI уже tolerantly читает `input` → `patch` → `diff`
  (`android/core/chat-ui/.../ToolPresentation.kt:1984 (и 1079)`), поэтому переименование
  ключа не ломает отображение старых записей.
- OMP TS: `apply_patch` — режим внутреннего `EditTool` с wire-именем
  `apply_patch` (`~/omp-work/packages/coding-agent/src/edit/index.ts:491-498`);
  JSON-схема режима — `{input: string}` (`edit/modes/apply-patch.ts:16-18`);
  для custom-tools есть Lark-грамматика (`edit/modes/apply-patch.lark`) и
  длинный prompt (`prompts/tools/apply-patch.md`). Наша архитектура по
  D-EDIT-3 держит отдельные tool-имена `edit` и `apply_patch`.

### Варианты

| Вариант | Что делаем | Плюсы | Минусы |
|---|---|---|---|
| **A** | Оставить `{patch}` каноническим, ничего не менять | Нулевой риск; strict accepted-keys без исключений; старые журналы/тесты без правок | Расхождение с OMP/Codex-обученными моделями; в схеме нет синтаксиса envelope; D6 остаётся открытым |
| **B** | `{input}` канонический по схеме модели; `patch` — постоянный или переходный алиас в `validate`/`execute`/`summarize`; ровно один ключ, оба — ошибка; компактное описание envelope (8–12 строк) в `input.description`; тесты через общий `validate_tool_arguments` | Совпадает с OMP/Codex wire-форматом; качество первого вызова растёт за счёт описания envelope; старые журналы работают; правки локальны (1–2 Rust-файла + тесты) | Меняется model-facing schema/prompt; нужны тесты canonical/alias/оба/ни одного/unknown/oversize и проход через диспетчер; остаётся отличие от OMP (отдельное имя tool, принятое D-EDIT-3) |
| **C** | Полный OMP-путь: слить `apply_patch` в `edit` как режим с `EditMode`/customWireName/Lark | Максимальная совместимость с OMP prompt/грамматикой | Большой рефакторинг, конфликтует с D-EDIT-3 (оба имени) и текущим реестром; сейчас не рекомендуется |

### Оговорки к варианту B (из обсуждения, обязательны при выборе B)

- Проверить, где именно срабатывает strict-валидация: если общий
  `validate_tool_arguments` валидирует JSON по `Tool::schema()` с
  `additionalProperties:false` до `ApplyPatchTool::validate`, legacy
  `{patch}` может отвалиться на входе. Тест должен проходить через общий
  путь `validate_tool_arguments`/`shared_registry`, а не только через
  метод тула.
- Не копировать длинный `prompts/tools/apply-patch.md` OMP в схему:
  описание envelope должно быть компактным шаблоном (маркеры `*** Begin
  Patch`, `Add/Update/Delete/Move`, `@@`, `*** End Patch`), чтобы не
  раздувать tool catalog в системном контексте.
- Решение по D6 зафиксировать сразу при выборе: если нет версионирования
  формата старых журналов, `patch`-алиас поддерживать постоянно, а не
  «удалить после миграции»; поддержка в validate/execute/summarize дёшева
  и сохраняет совместимость логов.
- Синтаксис envelope (Add/Update/Delete/Move, хунки, `*** End of File`)
  уже описан в §3.2 как цель; при B он переносится в короткое
  `input.description` и тесты.

### Якоря для реализации (когда решат)

- `crates/aragent-engine/src/tools/apply_patch.rs:418-478` — schema,
  validate, execute, summarize; вынести общий helper разрешения
  `input|patch`.
- `crates/aragent-engine/src/engine.rs:2029-2047` — общий путь
  валидации; тест на оба ключа через диспетчер.
- `crates/aragent-engine/src/tools/mod.rs:80-200` — closed-schema и
  summarize goldens (минимальные аргументы, unknown-key сообщение).
- `android/core/chat-ui/.../ToolPresentation.kt:1984 (и 1079)` — UI уже читает
  `input` → `patch` → `diff`.
- Тесты `apply_patch.rs:671-836` и `tools/mod.rs:180-200` — обновить
  canonical/alias случаи без удаления legacy-покрытия.
