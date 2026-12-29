---
title: "Паттерны кода и UI (конвенции)"
kind: status
status: active
date: 2026-12-23
updated: 2026-12-27
domain: core
---

# Паттерны кода и UI

Канон по проекту (закреплён 2026-12-23 после пакета UI-долгов, токенов и унификации стиля). Отступление — осознанное и комментированное в коде; молчаливый дрейф запрещён. Факты реализации по-прежнему подтверждают только код и тесты.

## UI: токены и типографика

- Доступ к spacing/dimens — только `LocalAragentSpacingTokens.current` / `LocalAragentDimensTokens.current` (`Tokens.kt`, провайдеры в `AragentTheme`). Объекты `AragentSpacingTokens` / `AragentDimensTokens` — plain-легаси-геттеры default-токенов, compat-алиасы (не @Deprecated) только для модулей вне agent-app/chat-ui; новый код их не использует, сигнатуры публичных composable и эти алиасы не менять (легаси-экраны могут визуально дрейфовать при неизменной компиляции).
- Шкала размеров — `AragentTheme.kt#Typography` + `AragentMono`; ad-hoc `fontSize=` в компонентах запрещён. `copy()` допустим только для веса (заголовки карточек — SemiBold); lineHeight локально не урезать.
- Значение без токена не округлять молча: завести токен в `Tokens.kt` или оставить литерал осознанно (разовые max-width/height, пороги жестов).
- Радиусы — `MaterialTheme.shapes` (`AragentShapes` в `AragentTheme.kt`: extraSmall = 6dp, small = medium = 14dp, large = 20dp, extraLarge = 28dp); hex-цвета только в `AragentTheme.kt`; `.copy(alpha=…)` на токен-цветах только через `AragentAlpha`.
- Форматтеры — единственный дом `Formatters.kt`: `formatTokens`, `formatDuration`, `formatPercent`, `formatCost(cost, withSymbol)`, `formatRate`, `formatChatTime`, `formatSessionTime`, `formatSessionSize`, `formatRelativeAge`. Приватные дубли форматтеров запрещены. Символ валюты добавляет ресурс строки у футера (`withSymbol=false` там); канон — с символом.
- Карточки: клик по всей карточке; раскрытие карточки инструмента — локальный `rememberSaveable(tool.id)` в `ChatToolCards.kt`; список действий `TurnDigest` хранит `openChildIds` (`rememberSaveable` + `listSaver`) и синхронизирует дочерние карточки через `LocalToolExpansionReporter` (`GroupExpansion` удалён в Wave 1); `stateSaver =` (не `saver =`); вложенный скролл — `ThresholdScrollGate`: гейт кормит только `NestedScrollSource.UserInput`, reset на обеих fling-границах.
- Kotlin regex: число групп паттерна обязано совпадать с `destructured`/`groupValues` (несоответствие = краш `No group 4` в рантайме, прецедент grep-парсера). `Saver.save` в runtime-saveable 1.13 — member-extension без suspend: вызов только с implicit dispatch receiver (`saver.run { with(scope) { save(v) } }`); `save` возвращает nullable, `restore` ждёт non-null — unwrap обязательна.

## Backend (Rust)

- Единственный тип ошибки новых крейтов — `ApiError` (`domain.rs`); хелперы `new/cancelled/internal/invalid_request/conflict`, голый `new(ErrorCode, …)` — только для кодов без хелпера. `Result<_, String>` во внутренних слоях запрещён (прецедент `todo.rs` переведён на domain::Result).
- `unwrap` в прод-коде запрещён; `expect` — только доказанный инвариант с сообщением. Workspace clippy `unwrap_used` / `expect_used` = warn; в тестах allow через `cfg_attr(test, …)` в `lib.rs`.
- Poison-lock канон: `PoisonError::into_inner`. Исключение по дизайну: journal writer при poisoned lock возвращает `ApiError::internal` (fail-fast ради durable-консистентности) — в recover не «чинить» без отдельного решения.
- Логирование: `Cargo.lock` обновлён 2026-12-22 (`5d0488f`) — прежний триггер пересмотра сработал, но `log`-фасад осознанно отложен повторно (2026-12-23): `eprintln!` допустим только в `compaction.rs` и `jni.rs#respond_void` с комментарием; `println!` в библиотеках запрещён. Новый триггер — правка, трогающая логирование по иной причине, или явное решение. Dep `thiserror`: 0 использований в `aragent-engine` (удаление решено 2026-12-25 вместе с lock-prune), в `aragent-android` используется (`eval_kernel/types.rs` derive для EvalError) — прежняя формулировка «0 в обоих» была неточна.
- Async-стили (задокументировано в `ports.rs`): порты — `#[async_trait]`; `Tool` / `ToolInvoker` — boxed futures ради object-safety (`Arc<dyn Tool>`).
- Router UI-конфиг: `RouterConfigs` в `:core:router-ui` — единственный
  билдер envelope-JSON обоих приложений; порт — обязательный параметр
  (агент 8299, легаси 8199), `openCodeKey`/`fallbackDNS` эмитируются
  условно (null = ключа нет), байт-идентичность по приложениям
  закреплена тестами. Старых `RouterConfig.kt` в обоих приложениях
  больше нет.

## Usage-семантика токенов

- Хранилище — disjoint counter `ModelUsage`: input, output, cacheRead, cacheWrite; reasoning — подмножество output, никогда не прибавляется. Канон парсинга — `sse/usage.rs#parse_usage` (формы A–G, таблица в комментарии кода). Легаси `normalize_usage` (удалённая Phase 1 донорская `crates/pi-agent`; история — тег `archive/pre-legacy-cleanup`) заморожен и расходится намеренно: формы E (Responses-inclusive), F/F-details (exclusive prompt) и B2 detail-hit там не нормализуются; тесты `provider_usage.rs` зеркалят только до-существующие кейсы (zero-detail/zero-top write, алиас `cache_read_tokens`). Открытый вопрос B1 закрыт формой F по CPA-трансляторам (см. usage.rs).
- Определённый (включая 0) write-счётчик на любом уровне блокирует DeepSeek miss-fallback; цепочка выбора — первый положительный, иначе первый определённый.
- Аккумулятор стрима merge-ит usage по полям, не replace (Anthropic message_start + message_delta).
- Отображение: футер и карточка сообщения — `↘ = in + W` (OMP usage-row); session info — `total = in+out+R+W` (OMP session-stats); context% — `in+R+W` последнего одиночного ответа.
- Открытый вопрос B1: `prompt_tokens` трактуется как inclusive на всех виденных вирках; exclusive-ветка — только по захвату сырого CPA-фрейма с устройства (точное условие в комментарии `usage.rs#parse_usage`).

## UI: лента, дайджест и навигация (feedback-проход 2026-12-23)

- Завершённый turn: карточки тулов живут внутри раскрывающегося `TurnDigest` над финальным ответом; running-turn — живые карточки. Категории: studied/changed/ran/code(eval)/other/errors-fixed. Строки категорий (кроме errors-fixed) гейтятся по НЕпустоте списка тулов категории, не по счётчикам успеха (benign-skipped остаются достижимыми); errors-fixed — по `digest.errorsFixed > 0`; detail-хелперы при нулевых счётчиках возвращают пустую строку. Eval failure matching — по полным `args`, не по свёрнутому языку, иначе разные скрипты одного языка ложно матчатся как «fixed».
- Оверлейные панели — `Popup`/`DropdownMenu`, не layout-дети: панель не должна растягивать контейнер (статистика сессии не растит top bar). Кнопка меню прячет IME перед открытием drawer.
- Пути в карточках — относительно workspace через `LocalWorkspaceRoot` (`ToolPresentation.kt`): провайдер вокруг ленты, `withoutWorkspaceRoot` — единственная точка стриппинга.
- Статус-бар однострочный: иконка · модель (клик = пикер) · workspace/id сессии · активность · ctx% только если известен (без `ctx —`); при округлённом `0%` и ненулевом usage показывается `ctx <1%` (`contextUsageUnderOnePercent`, `e15c346c`). Live-строка хода — последняя запись ленты при running. Send при streaming доступен (steer-очередь VM) рядом с отдельной Stop. Футер хода: `cache` только при `cacheRead > 0`, длительность рядом со временем (`22:34 | 1.7s`).
- Акценты карточек по смыслу: running = primary, правки = success, чтение/поиск = нейтральный, failed = error, benign = onSurfaceVariant. Тела bash/eval — горизонтальный скролл без переноса; хедеры карточек и thinking — min 48dp. *(Фрагмент про акценты и горизонтальный скролл тел bash/eval superseded блоком «Унификация контейнеров чата (2026-12-26)» ниже.)*
- Markdown inline — рекурсивно (`appendInlineSegment`): код внутри bold/italic обязан парситься; инлайн-код и маркеры списков — спокойные токены (`onSurfaceVariant`), не акцент.
- Review-before-push: любой push — только после APPROVE ревьюера на точном SHA (last-reviewed SHA отслеживается явно); CI-green ревью не заменяет. Поставка: единственный release APK (`agent-apk`), crypto только в `*_python`-суффиксе, `librouter.so` стрипится Go `-s -w`.
- Parked (решения пользователя нет, не выдавать за принятое): approval tiers, `/v1/search` в Go-роутере, `followUpMode`, skills wiring, cost price table, CAS blob-store вложений, ручной `/compact`, смена UI framework (остаёмся на Jetpack Compose).

## Дизайн-паттерны чата (2026-12-24, supersede)

- Норматив оформления чата — `docs/status/chat-containers-unification.md` и `docs/status/pr-d-hybrid-monochrome-mockup.html` (новый план приоритетнее прототипа; старый `design-patterns.md` — архив вне git). Superseded предыдущих пунктов этой секции: дайджест «над финальным ответом» (теперь сегментация по тексту агента, live-заголовок инструментом), `running = primary` (теперь жёлтый — только работа/анимация), live-строка хода над вводом (удалена; индикаторы в блоках + статус-бар), «Send рядом с отдельной Stop» (одна переключающаяся кнопка), спокойная подсветка совпадений (grep — жёлтая). Остальные правила выше (токены типографика/форматтеры, backend, usage-семантика, reductor/saver, review-before-push) действуют.

## Унификация контейнеров чата (2026-12-26, supersede)

- Норматив и инвентарь — `docs/status/chat-containers-unification.md`;
  краткие правила оформления — `docs/status/chat-containers-unification.md` §1.
  В части контейнеров тул-блоков, статусов, thinking-preview и тел
  bash/eval прежние формулировки выше superseded: «Тела bash/eval —
  горизонтальный скролл без переноса» отменено (wrap + вертикальный
  скролл в тул-контейнерах, горизонтальный скролл — только у
  специальных блоков ответов агента), «Акценты карточек по смыслу:
  running = primary…» действует только вне §18 (pending — dim,
  failed/interrupted/benign-skip — прямой красный рельс + красный
  title/icon в flat-модели, без stop/status-текста в карточке; прежний
  «красный контур» superseded; см. polish-блок §1/D-UI-11 в
  `chat-containers-unification.md`). Остальные правила этого файла
  (токены/типографика/форматтеры, backend, usage-семантика,
  reductor/saver, review-before-push) действуют без изменений; история
  выше не переписывается.
