# План работ — индекс

**База: [Plan.txt](Plan.txt)** — неизменённый текст владельца (§§0–6, 145 строк).
Этот файл прежних планов не содержит: он только индексирует отдельные файлы
планов. При конфликтах побеждает более поздний по получению план; база не
редактируется.

Отдельные планы в порядке получения (приоритет по возрастанию):

1. [ATT-30](plans/att-30.md) — уточнённый исполнительный план Фаз 1–5,
   поправки 0A, новейшие UI-правила.
2. [ATT-39](plans/att-39.md) — стабилизационный проход перед Фазой 3
   (Блок 0, P0–P2, Verification Gate).
3. [ATT-40](plans/att-40.md) — закрытие остатков и Фазы 3–5 (канонический
   исполнительный вариант; поглощает ATT-37).
4. [ATT-41](plans/att-41.md) — полировочный проход UI/UX, 4 волны
   (тот же текст, что ATT-32/35/38 — дубли снесены).
5. [Self-Hosting](plans/selfhost-execbackend.md) — рельсы Self-Hosting,
   ExecutionBackend, bg/proc/wait, IrcBus/Worker (прислан без ATT-id).

Статус исполнения и реестр завершённых этапов:
[docs/status/plan-execution-state.md](docs/status/plan-execution-state.md);
интерфейсные нормы: [docs/status/pr-d-interface-rules.md](docs/status/pr-d-interface-rules.md).
