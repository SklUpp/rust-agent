---
title: "PR-D asset sourcing: Inter, JetBrains Mono, Material Icon Theme (URLs, pins, mapping)"
kind: status
status: active
date: 2026-12-28
updated: 2026-12-28
domain: android
---

# PR-D: источники ассетов (шрифты, иконки файлов)

Собрано скаутом `PrDAssetsScout` (read-only, 2 прохода по API/репозиториям) на `d22910ce`.
Мастер-план: `master-plan-pr-l-pr-d-2026-12-28.md` §III.

## Inter — rsms/inter

- Последний стабильный: тег **`v4.1`** (2024-11-16). Релизный ассет один:
  `Inter-4.1.zip`, 33 707 794 B; upstream SHA-256 не публикует.
  Zip SHA-256 по Homebrew cask `font-inter` v4.1:
  `9883fdd4a49d4fb66bd8177ba6625ef9a64aa45899767dde3d36aa425756b11e`
  (перепроверить при экстракции: `https://github.com/rsms/inter/releases/download/v4.1/Inter-4.1.zip`).
- Static TTF внутри zip: `extras/ttf/Inter-Regular.ttf`,
  `extras/ttf/Inter-Italic.ttf` (НЕ `Inter-RegularItalic`),
  `extras/ttf/Inter-SemiBold.ttf` (+ Medium/Bold и др.).
  Не брать: `InterVariable*.ttf` (variable), `extras/ttf/InterDisplay-*`
  (display optical), `extras/otf/*` без решения, `web/`.
- Лицензия OFL-1.1: `LICENSE.txt` на теге `v4.1` (4 380 B) — вендорить рядом.
- Per-TTF SHA-256 upstream нет — считать локально при экстракции.

## JetBrains Mono — JetBrains/JetBrainsMono `v2.304`

- Релиз `JetBrainsMono-2.304.zip`, 5 622 857 B, без опубликованного SHA-256:
  `https://github.com/JetBrains/JetBrainsMono/releases/download/v2.304/JetBrainsMono-2.304.zip`.
- Static TTF также пофайлово в репо на теге `fonts/ttf/` (raw-URL):
  `JetBrainsMono-Regular.ttf` (273 900 B, blob SHA-1 `dff66cc5…`),
  `JetBrainsMono-Medium.ttf` (273 860 B, blob SHA-1 `97671156…`).
  Вендорить поштучно из репо на теге (пин по blob SHA-1) или из zip.
- Лицензия OFL-1.1: `OFL.txt` на теге `v2.304` (4 399 B) — вендорить.
- Вариант NL (no ligatures) — отдельное решение; по умолчанию обычные.

## Material Icon Theme — material-extensions/vscode-material-icon-theme `v5.41.0`

- Репо `PKief/vscode-material-icon-theme` редиректит в
  `material-extensions/vscode-material-icon-theme`; тег `v5.41.0` есть,
  vsix-ассет не нужен. Лицензия MIT (`LICENSE`, 1 085 B, © Material
  Extensions) — текст вендорить в D83.
- SVG живут в `icons/*.svg` на теге (911 файлов):
  `https://raw.githubusercontent.com/material-extensions/vscode-material-icon-theme/v5.41.0/icons/<name>.svg`.
- Маппинг расширение→иконка (авторитетно: `src/core/icons/fileIcons.ts`):
  kt/kts→`kotlin` (:1234), java→`java` (:613), rs→`rust` (:1228),
  py→`python` (:655), ts→`typescript` (:437), js→`javascript` (:307),
  go→`go` (:649; go.mod→`go-mod`), json→`json` (:58), xml→`xml` (:141),
  md→`markdown` (:34), gradle→`gradle` (:774), toml→`toml` (:205, есть
  `toml_light`), yaml/yml→`yaml` (:125), html→`html` (:13), css→`css` (:53),
  sh→`console` (:696), c→`c` (:617), h→`h`, cpp→`cpp` (:621), hpp→`hpp` (:641),
  swift→`swift` (:924), rb→`ruby` (:876), php→`php` (:2837),
  sql→`database` (:509), png/jpg→`image` (:208), svg→`svg` (:2382),
  zip/tar/gz→`zip` (:557), папка по умолчанию→`folder-base.svg`
  (`folderIcons.ts:10`; `icons/folder.svg` нет — build-resolution),
  неизвестный файл→имя `file` без `icons/file.svg` (404; кандидат
  `document.svg` — подтвердить при экстракции из сгенерированной темы).
- Формат SVG: почти везде fill-only `<path fill="#hex">`, без stroke/
  currentColor в выборке; исключение — `kotlin.svg` с linearGradient
  (`url(#a)`): в VectorDrawable градиент не встроится, в кодовом
  ImageVector — `Brush.linearGradient` на путь. viewBox плавает
  (16/24/32/`0 -960 960 960` у json) — нормализовать на viewport 24.

## Формат иконок в этом репозитории

- В `android/core/ui/src/main/res/` только `values*/strings.xml`;
  drawable XML во всём `android/` один legacy (`core/native`).
- Доминирующий паттерн — кодовые Compose `ImageVector` в
  `core/ui/AragentIcons.kt` (helpers `aragentIcon` fill `SolidColor(Black)`
  и `aragentStrokeIcon`, viewport 24).
- Для `FileIcons.kt` зеркалить AragentIcons: новый helper с per-path
  цветом (универсальный SolidColor(Black) не подходит многоцветным
  иконкам тем), kotlin-градиент — Brush. Это отклонение от буквального
  «VectorDrawable XML» в мастер-плане §III.3 в пользу паттерна репо.

## Решения по умолчанию для PR-D (обратимые, фиксируются здесь)

1. Inter: hinted statics `extras/ttf` (Regular/Italic/SemiBold), без сабсеттинга.
2. JetBrains Mono: Regular+Medium, обычные (не NL), поштучно с тега `v2.304`.
3. Иконки: подмножество ~100 (не все 911), только тёмный набор (без `*_light`).
4. Kotlin-градиент: Brush в кодовом ImageVector (не flatten).
5. Неизвестный файл: `document.svg` как fallback (подтвердить при экстракции);
   папка по умолчанию: `folder-base.svg`.
6. Лицензии OFL-1.1 ×2 и MIT полными текстами — в D83 + `grep -q` проверки.
