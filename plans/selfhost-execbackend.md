# Self-Hosting рельсы + ExecutionBackend + bg/proc + IrcBus/Worker (план без ATT-id)

База: [Plan.txt](../Plan.txt) — неизменённый текст владельца (§§0–6). Приоритет
по получению: ATT-30 → ATT-32 → ATT-33 → ATT-34 → ATT-35 → ATT-36 → ATT-37 →
ATT-38 → ATT-39 → ATT-40 → этот план (прислан без ATT-id, записан до ATT-40). Смежные исследования в репозитории (не этот план):
`docs/status/unified-continuation-plan.md`, `docs/contracts/cross-os-exec-pipeline.md`,
`docs/archive/scout-qa-block3.md`.

---

РОЛЬ: Старший Rust-инженер репозитория `~/rust-agent`.
ЦЕЛЬ: Реализовать строго 4 блока: (1) рельсы безопасности + прямой HTTPS + `aragent-cli` для Self-Hosting, (2) `ExecutionBackend` (шов под `fastproot`) поверх `pi-shell`, (3) `bg`-джобы + `proc://` + `wait`, (4) `IrcBus` (`agent://`) + фоновый `Worker` в `git worktree`.

ЖЁСТКИЕ ОГРАНИЧЕНИЯ:
1. СТРОГО БЕЗ UI и БЕЗ TTY/PTY: не трогать `android/**` и не добавлять PTY-эмуляторы.
2. НЕ добавлять ничего сверх перечисленных 4 блоков (без `ModelSlots`, `ToolRepair`, `SoftPrune`, `FileStamp`, `TurnBudget`, `evalgate`, `StopGate`, `Sidecar`, `ZIP`, `displays[]`).
3. `aragent-engine` остаётся 100% переносимым (0 OS/FS/HTTP/SQLite/gix/pi-shell/rmcp/omp-* deps, 0 prod `std::fs`).
4. Криптография строго `rustls-no-provider` + `ring`.
5. Перед правкой каждого пункта прочитай фактические строки целевых файлов на текущем `HEAD` (`d19c4469`+), чтобы не дублировать уже существующий код.
6. 1 подпункт = 1 атомарный коммит + тесты + двойное саморевью. После каждого этапа (1 → 2 → 3 → 4) — отчёт и остановка на гейте.

---

### ЭТАП 1 — Рельсы Self-Hosting, прямой HTTPS и `crates/aragent-cli`
- **1.1 Безопасность (`policy.rs`, `web_fetch.rs`):**
  - В `policy.rs`: обязательный `Ask` (даже в `yolo`) на `.aragent/hooks/**`, `.github/workflows/**`, `deny.toml`, `about.toml`, а также на `git push --force`/`--force-with-lease` в `main`/`master` и `git reset --hard`.
  - В `web_fetch.rs` (вокруг `allow_local` на `:55`): при `!allow_local` блокировать loopback/RFC1918/link-local IP после DNS-резолва и на каждом HTTP-редиректе.
- **1.2 Прямой HTTPS в `router.rs`:**
  - Добавить в `RouterConfig` политику эндпоинта `LoopbackOnly` (дефолт для Android APK) | `AllowHttps` (для CLI, поверх уже готового `router/tls.rs`).
- **1.3 `crates/aragent-cli` (не в APK) + `AGENTS.md`/`PLAN.md`:**
  - Минимальный CLI поверх `AppHost` и переносимых хост-адаптеров: `--workspace <dir>` (канонический корень с `O_NOFOLLOW`/containment), `--model`, `--api-url`, `--api-key-env <VAR>`, `--max-steps 100`, `--permission-mode`, `--prompt`/stdin, `SIGINT` → `turn.cancel`.
  - Обновить `AGENTS.md` (работа только в ветке/worktree, `Reviewer` перед коммитом) и `PLAN.md` (отложенные `FastProotBackend`, `aragent-daemon`, `aragent-mcp` без `default-features` + `reqwest-tls-no-provider`, `hooks.json`+QJS без `rewrite_args`, UI/TTY).

---

### ЭТАП 2 — `ExecutionBackend` (шов под `fastproot`) поверх `pi-shell`
- В хост-слое над `pi-shell/src/shell.rs:1489` (`ProcessGroupPolicy::NewProcessGroup`) выделить `ExecutionBackend`:
  - `HostNative` (текущее поведение `pi-shell`);
  - структура-задел `FastProot` (`libfastproot.so`, `rootfs_dir`, бинды только `workspace → /workspace`, `/dev`, `/proc`, `/sys`, `tmp → /tmp` — никогда `sessions/` и `router/`).
- Прогнать через `ExecutionBackend` запуск `BashTool` без изменения контракта `aragent-engine`.

---

### ЭТАП 3 — `BG`-джобы (`AsyncJobManager`), `proc://` и `WaitTool`
- **3.1 Хост-раннер `bg`-процессов (`BgProcessPort`):**
  - Спавн через `ExecutionBackend` с `pgid == child_pid`.
  - Полный неусечённый stdout+stderr → `FsArtifactStore`; кольцевой tail-буфер `32 KiB` в RAM.
  - Завершение строго по `child.wait()` (не по EOF пайпа).
  - Teardown (при отмене и в `Drop`): `kill(-pgid, SIGHUP)` → 500 мс → `kill(-pgid, SIGKILL)` + `child.wait()`.
- **3.2 `AsyncJobManager` и `proc://` (`aragent-engine/src/jobs.rs`, `internal_url.rs`, `tools/bash.rs`):**
  - Реестр джобов (`JobId`, `owner_id`, `Running | Settled | Cancelled`, `settled_queue` + `Notify`, общий семафор 2 на Android / 4–8 на Linux).
  - Флаг `async: bool` в `BashTool`.
  - `ProcUrlHandler`: `read("proc://")` (список джобов владельца), `read("proc://<id>")` (статус + `tail` без поглощения `Settled`), `write("proc://<id>/kill", "")` (идемпотентно, класс отмены, доступный в read-only для своего джоба).
- **3.3 `WaitTool` и settlement (`tools/wait.rs`, `session_actor.rs`):**
  - `WaitTool`: подписка `wake.notified()` ДО проверки `settled_queue`, один `tokio::select!` на `settlement | steer | cancel | timeout`.
  - `SessionActor`: доставка `Settled` на границе шага или пробуждение простаивающей top-level сессии; для субагента — длинный таймаут `wait` (~240 с, без 5-секундных циклов).
  - Тесты: `-pgid` убивает внуков, открытый fd внука не подвешивает джоб, сырой вывод в `FsArtifactStore`, идемпотентный `proc://<id>/kill`, нет потерянного пробуждения в `wait`.

---

### ЭТАП 4 — `IrcBus` (`agent://`) и фоновый `Worker` в `git worktree`
- **4.1 `IrcBus` и `agent://` (`aragent-engine/src/irc.rs`, `internal_url.rs`, `tools/wait.rs`):**
  - In-memory `Arc<IrcBus>` (`Mailbox { queue, unread_cursor, wake }` + проверка общего `RootSessionId`).
  - `Parent → Child` доставляется как `steer`; `Child → Parent` / `Peer` — на границе хода + будит `WaitTool`.
  - `AgentUrlHandler`: `read("agent://")`, `read("agent://<id>")`, `write("agent://<id>", msg)`.
  - Не добавлять инструкции `agent://`/IRC в промпт, пока в сессии нет активных субагентов.
- **4.2 Фоновый `Worker` в `git worktree` (`tools/task.rs`, `git.rs`, `ports.rs`):**
  - Подключить `background: true` и `role: "worker"` в `TaskTool` поверх `AsyncJobManager` и существующих worktree-хуков (`git.rs`/`ports.rs`).
  - При конфликте мержа — сохранять rescue-ветку + дифф-артефакт (никогда не терять коммиты); при отмене — salvage-конверт + уборка worktree + rollup `ModelUsage`.
  - Тесты: `Parent → Child` steer, доставка сообщений через `unread_cursor` до `wait`, скрытие IRC в одиночной сессии, rescue-ветка при конфликте `Worker`.

ПРОВЕРКА: `rustfmt --check`, `gen-protocol-dto.py --check`, `enumerate-contracts.py --check`, `check-docs.py`, `git diff --check` (+ `cargo test/clippy --locked` на Linux-хосте). Начинай с **Этапа 1**.
