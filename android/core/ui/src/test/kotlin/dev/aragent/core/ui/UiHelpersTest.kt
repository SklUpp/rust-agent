package dev.aragent.core.ui

import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.em
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

class UiHelpersTest {

    @Test
    fun formatContextPercentNeverShowsRawZeroForPositiveUsage() {
        // Wave 2: one shared label; positive usage rounding to 0 -> <1%.
        assertEquals("<1%", formatContextPercent(contextPercent = 0, contextUsedTokens = 1L))
        assertEquals("<1%", formatContextPercent(contextPercent = 0, contextUsedTokens = 9_000L))
        assertEquals("0%", formatContextPercent(contextPercent = 0, contextUsedTokens = 0L))
        assertEquals("42%", formatContextPercent(contextPercent = 42, contextUsedTokens = 12_345L))
        assertEquals("42%", formatContextPercent(contextPercent = 42, contextUsedTokens = 0L))
        assertEquals("0%", formatContextPercent(contextPercent = -3, contextUsedTokens = 0L))
        assertEquals("7%", formatContextPercent(contextPercent = 7, contextUsedTokens = 5L))
    }

    @Test
    fun formatDurationLocalizesSubSecondValues() {
        assertEquals("141 мс", formatDuration(141, russianLocale = true))
        assertEquals("141ms", formatDuration(141, russianLocale = false))
        assertEquals("0 мс", formatDuration(0, russianLocale = true))
        assertEquals("1.5s", formatDuration(1500, russianLocale = true))
        assertEquals("1m30s", formatDuration(90_000, russianLocale = false))
    }

    @Test
    fun popupBackdropScrimDarkensAmoledCanvasHarderThanLight() {
        val amoled = popupBackdropScrim(
            background = androidx.compose.ui.graphics.Color.Black,
            scrim = androidx.compose.ui.graphics.Color(0xFF201A17),
        )
        assertEquals(androidx.compose.ui.graphics.Color.Black, amoled.copy(alpha = 1f))
        assertEquals(0.72f, amoled.alpha, 0.0001f)
        val light = popupBackdropScrim(
            background = androidx.compose.ui.graphics.Color(0xFFFFF8F0),
            scrim = androidx.compose.ui.graphics.Color(0xFF201A17),
        )
        assertEquals(0.45f, light.alpha, 0.0001f)
    }

    @Test
    fun parseMarkdownBlocksExtractsFencesHeadingsAndBullets() {
        val input = """
            # Title
            Hello **world** with `code`.
            - First item
            ```python
            def hi():
                return 1
            ```
        """.trimIndent()
        val blocks = parseMarkdownBlocks(input)
        assertEquals(4, blocks.size)
        assertEquals(MarkdownBlock.Heading(1, "Title"), blocks[0])
        assertEquals(MarkdownBlock.Paragraph("Hello **world** with `code`."), blocks[1])
        assertEquals(MarkdownBlock.Bullet("•", "First item"), blocks[2])
        assertEquals(MarkdownBlock.CodeFence("python", "def hi():\n    return 1"), blocks[3])
    }

    @Test
    fun tableColumnWidthsAdaptToLongestCellWithClamps() {
        // Wave 3: widths follow content (8dp/char, 72..240dp clamp) so
        // date/number cells keep one unwrapped line.
        val table = MarkdownBlock.Table(
            header = listOf("Date", "Value"),
            rows = listOf(listOf("2026-12-31", "1,234,567"), listOf("x", "y")),
        )
        assertEquals(listOf(80.dp, 72.dp), tableColumnWidths(table))
        val wide = MarkdownBlock.Table(
            header = listOf("h"),
            rows = listOf(listOf("x".repeat(100))),
        )
        assertEquals(listOf(240.dp), tableColumnWidths(wide))
        val narrow = MarkdownBlock.Table(header = listOf("a"), rows = emptyList())
        assertEquals(listOf(72.dp), tableColumnWidths(narrow))
    }

    @Test
    fun parseMarkdownLinkAtExtractsLabelAndHttpUrl() {
        val single = "[Rust docs](https://doc.rust-lang.org/std/)"
        val link = parseMarkdownLinkAt(single, 0)
        assertEquals(MarkdownLink("Rust docs", "https://doc.rust-lang.org/std/", single.length), link)
        val nested = parseMarkdownLinkAt("see [a [b]](http://example.com) end", 4)
        assertEquals("a [b]", nested?.label)
        assertEquals("http://example.com", nested?.url)
        assertEquals(31, nested?.nextIndex)
        // Malformed or non-link brackets yield null.
        assertEquals(null, parseMarkdownLinkAt("plain text", 0))
        assertEquals(null, parseMarkdownLinkAt("[](https://example.com)", 0))
        assertEquals(null, parseMarkdownLinkAt("[label] (https://example.com)", 0))
        assertEquals(null, parseMarkdownLinkAt("[label](not a url)", 0))
        assertEquals(null, parseMarkdownLinkAt("[label](url", 0))
        assertEquals(null, parseMarkdownLinkAt("[label\n](url)", 0))
    }

    @Test
    fun clickableMarkdownUrlAllowsOnlyAbsoluteHttpSchemes() {
        assertTrue(isClickableMarkdownUrl("http://example.com"))
        assertTrue(isClickableMarkdownUrl("https://example.com/path?q=1"))
        assertTrue(isClickableMarkdownUrl("HTTPS://EXAMPLE.COM"))
        assertTrue(!isClickableMarkdownUrl("javascript:alert(1)"))
        assertTrue(!isClickableMarkdownUrl("ftp://example.com"))
        assertTrue(!isClickableMarkdownUrl("/relative/path"))
        assertTrue(!isClickableMarkdownUrl("http://"))
        assertTrue(!isClickableMarkdownUrl("https://"))
    }

    @Test
    fun inlineMarkdownRendersHttpLinkOnlyAndKeepsOtherSchemesPlain() {
        val linkColor = androidx.compose.ui.graphics.Color(0xFF8AB4F8)
        val rendered = renderInlineMarkdown(
            "see [docs](https://example.com/a) and [bad](javascript:alert(1))",
            androidx.compose.ui.graphics.Color.Unspecified,
            androidx.compose.ui.graphics.Color.Unspecified,
            linkColor = linkColor,
        )
        assertEquals("see docs and bad", rendered.text)
        val links = rendered.getLinkAnnotations(0, rendered.length)
        assertEquals(1, links.size)
        val link = links.single()
        assertEquals("docs", rendered.text.substring(link.start, link.end))
        assertEquals("https://example.com/a", (link.item as androidx.compose.ui.text.LinkAnnotation.Url).url)
        val linkStyle = (link.item as androidx.compose.ui.text.LinkAnnotation.Url)
            .styles?.style
        assertEquals(linkColor, linkStyle?.color)
        assertEquals(
            androidx.compose.ui.text.style.TextDecoration.Underline,
            linkStyle?.textDecoration,
        )
        // Plain non-http scheme carries no annotation at all.
        val unspecified = androidx.compose.ui.graphics.Color.Unspecified
        val plain = renderInlineMarkdown("only [bad](javascript:alert(1))", unspecified, unspecified)
        assertEquals("only bad", plain.text)
        assertTrue(plain.getLinkAnnotations(0, plain.length).isEmpty())
        // Inline code and tables keep their own rendering paths.
        val code = renderInlineMarkdown("`[x](https://example.com)`", unspecified, unspecified)
        assertTrue(code.getLinkAnnotations(0, code.length).isEmpty())
    }

    @Test
    fun inlineMarkdownParsesCodeInsideBold() {
        val rendered = renderInlineMarkdown(
            "Use **`bash`** and `glob` now",
            androidx.compose.ui.graphics.Color.Unspecified,
            androidx.compose.ui.graphics.Color.Unspecified,
        )
        // Pill padding inside each code span: one U+2009 narrow space
        // on each side, next to the source spaces around code tokens.
        assertEquals("Use \u2009bash\u2009 and \u2009glob\u2009 now", rendered.text)
        assertTrue(
            rendered.spanStyles.any {
                it.item.fontFamily == AragentMono.label.fontFamily &&
                    it.item.fontSize == 0.88f.em
            },
        )
    }

    @Test
    fun inlineMarkdownCodePillUsesRelativeMonoSizeAndRangeAnnotation() {
        val codeBg = androidx.compose.ui.graphics.Color(0xFF445566)
        val codeFg = androidx.compose.ui.graphics.Color(0xFFEEEEEE)
        val rendered = renderInlineMarkdown(
            "run `glob` and `path/to/file.kt` here",
            codeBg,
            codeFg,
        )
        assertEquals("run \u2009glob\u2009 and \u2009path/to/file.kt\u2009 here", rendered.text)
        val codeSpans = rendered.spanStyles.filter {
            it.item.fontFamily == AragentMono.label.fontFamily
        }
        assertEquals(2, codeSpans.size)
        codeSpans.forEach { span ->
            assertEquals(0.88f.em, span.item.fontSize)
            assertEquals(codeFg, span.item.color)
            // Pill fill is drawn behind the glyphs, never via SpanStyle.
            assertEquals(androidx.compose.ui.graphics.Color.Unspecified, span.item.background)
        }
        val ranges = rendered.getStringAnnotations(
            INLINE_CODE_ANNOTATION_TAG,
            0,
            rendered.length,
        )
        assertEquals(2, ranges.size)
        assertEquals("\u2009glob\u2009", rendered.text.substring(ranges[0].start, ranges[0].end))
        assertEquals(
            "\u2009path/to/file.kt\u2009",
            rendered.text.substring(ranges[1].start, ranges[1].end),
        )
        assertEquals(codeSpans[0].start, ranges[0].start)
        assertEquals(codeSpans[0].end, ranges[0].end)
        assertEquals(codeSpans[1].start, ranges[1].start)
        assertEquals(codeSpans[1].end, ranges[1].end)
    }

    @Test
    fun splitRangeByVisualLinesSplitsAcrossWrappedLines() {
        val slices = splitRangeByVisualLines(
            start = 2,
            endExclusive = 12,
            lineStarts = listOf(0, 5, 10),
            lineEndsExclusive = listOf(5, 10, 15),
        )
        assertEquals(
            listOf(
                VisualLineSlice(0, 2, 5),
                VisualLineSlice(1, 5, 10),
                VisualLineSlice(2, 10, 12),
            ),
            slices,
        )
    }

    @Test
    fun splitRangeByVisualLinesSkipsEmptyAndDisjointLines() {
        assertTrue(splitRangeByVisualLines(4, 4, listOf(0), listOf(10)).isEmpty())
        val slices = splitRangeByVisualLines(
            start = 7,
            endExclusive = 9,
            lineStarts = listOf(0, 5, 8),
            lineEndsExclusive = listOf(5, 8, 12),
        )
        assertEquals(listOf(VisualLineSlice(1, 7, 8), VisualLineSlice(2, 8, 9)), slices)
    }

    @Test
    fun filePathCodeHintDetectsPathsButNotLanguageAliases() {
        assertTrue(isFilePathCodeHint("src/main/App.kt"))
        assertTrue(isFilePathCodeHint(".../dir/file.py"))
        assertTrue(isFilePathCodeHint("file.py"))
        assertTrue(!isFilePathCodeHint("python"))
        assertTrue(!isFilePathCodeHint("c++"))
        assertTrue(!isFilePathCodeHint("objective-c"))
    }

    @Test
    fun inlineMarkdownCodeSpanWinsOverBoldAndItalicDelimiters() {
        val unspecified = androidx.compose.ui.graphics.Color.Unspecified
        val rendered = renderInlineMarkdown(
            "**3. `glob` — `**/*`**",
            unspecified,
            unspecified,
        )
        assertEquals("3. \u2009glob\u2009 — \u2009**/*\u2009", rendered.text)
        val bold = rendered.spanStyles.single {
            it.item.fontWeight == androidx.compose.ui.text.font.FontWeight.SemiBold
        }
        assertEquals(0, bold.start)
        assertEquals(rendered.length, bold.end)
        assertEquals(
            2,
            rendered.spanStyles.count {
                it.item.fontFamily == AragentMono.label.fontFamily &&
                    it.item.fontSize == 0.88f.em
            },
        )
        // Unspecified code background passes through untouched (no
        // alpha copy applied to the sentinel) in test/theme-less renders.
        assertTrue(
            rendered.spanStyles
                .filter { it.item.fontFamily == AragentMono.label.fontFamily }
                .all { it.item.background == unspecified },
        )
    }

    @Test
    fun inlineMarkdownParsesNestedDoubleBacktickCodeSpans() {
        val unspecified = androidx.compose.ui.graphics.Color.Unspecified
        val rendered = renderInlineMarkdown(
            "see ``code ` tick`` and **bold**",
            unspecified,
            unspecified,
        )
        assertEquals("see \u2009code ` tick\u2009 and bold", rendered.text)
        val code = rendered.spanStyles.single {
            it.item.fontFamily == AragentMono.label.fontFamily &&
                it.item.fontSize == 0.88f.em
        }
        assertEquals("\u2009code ` tick\u2009", rendered.text.substring(code.start, code.end))
    }

    @Test
    fun inlineMarkdownKeepsUnterminatedBacktickLiteral() {
        val unspecified = androidx.compose.ui.graphics.Color.Unspecified
        val rendered = renderInlineMarkdown(
            "start `unterminated **bold**",
            unspecified,
            unspecified,
        )
        assertEquals("start `unterminated bold", rendered.text)
        assertTrue(
            rendered.spanStyles.none {
                it.item.fontFamily == AragentMono.label.fontFamily &&
                    it.item.fontSize == 0.88f.em
            },
        )
        assertTrue(
            rendered.spanStyles.any {
                it.item.fontWeight == androidx.compose.ui.text.font.FontWeight.SemiBold
            },
        )
    }

    @Test
    fun inlineMarkdownLinkLabelSkipsCodeSpanBrackets() {
        val unspecified = androidx.compose.ui.graphics.Color.Unspecified
        val rendered = renderInlineMarkdown(
            "see [a `] b` c](https://example.com/x)",
            unspecified,
            unspecified,
        )
        assertEquals("see a \u2009] b\u2009 c", rendered.text)
        val links = rendered.getLinkAnnotations(0, rendered.length)
        assertEquals(1, links.size)
        val link = links.single()
        assertEquals("a \u2009] b\u2009 c", rendered.text.substring(link.start, link.end))
        assertEquals(
            "https://example.com/x",
            (link.item as androidx.compose.ui.text.LinkAnnotation.Url).url,
        )
    }

    @Test
    fun inlineMarkdownRendersStrikethroughAndUnderscoreEmphasis() {
        val unspecified = androidx.compose.ui.graphics.Color.Unspecified
        val rendered = renderInlineMarkdown(
            "~~old~~ __new__ _em_ snake_case_name",
            unspecified,
            unspecified,
        )
        assertEquals("old new em snake_case_name", rendered.text)
        assertTrue(
            rendered.spanStyles.any {
                it.item.textDecoration == androidx.compose.ui.text.style.TextDecoration.LineThrough
            },
        )
        assertEquals(
            1,
            rendered.spanStyles.count {
                it.item.fontWeight == androidx.compose.ui.text.font.FontWeight.SemiBold
            },
        )
        assertEquals(
            1,
            rendered.spanStyles.count {
                it.item.fontStyle == androidx.compose.ui.text.font.FontStyle.Italic
            },
        )
    }

    @Test
    fun inlineMarkdownKeepsUnmatchedEmphasisMarkersLiteral() {
        val unspecified = androidx.compose.ui.graphics.Color.Unspecified
        val rendered = renderInlineMarkdown(
            "**unclosed and *still",
            unspecified,
            unspecified,
        )
        assertEquals("**unclosed and *still", rendered.text)
        assertTrue(rendered.spanStyles.isEmpty())
    }

    @Test
    fun inlineMarkdownModThreeRuleKeepsBoldOverCrossingItalic() {
        val unspecified = androidx.compose.ui.graphics.Color.Unspecified
        val rendered = renderInlineMarkdown("**a *b** c*", unspecified, unspecified)
        assertEquals("a *b c*", rendered.text)
        val bold = rendered.spanStyles.single {
            it.item.fontWeight == androidx.compose.ui.text.font.FontWeight.SemiBold
        }
        assertEquals("a *b", rendered.text.substring(bold.start, bold.end))
        assertTrue(
            rendered.spanStyles.none {
                it.item.fontStyle == androidx.compose.ui.text.font.FontStyle.Italic
            },
        )

        val partial = renderInlineMarkdown("**x*", unspecified, unspecified)
        assertEquals("**x*", partial.text)
        assertTrue(partial.spanStyles.isEmpty())
    }

    @Test
    fun inlineMarkdownModThreeKeepsPairingWhenOlderOpenerWaitsBelow() {
        val unspecified = androidx.compose.ui.graphics.Color.Unspecified
        val italic = renderInlineMarkdown("*a *b**", unspecified, unspecified)
        assertEquals("a b", italic.text)
        assertTrue(
            italic.spanStyles.any {
                it.item.fontStyle == androidx.compose.ui.text.font.FontStyle.Italic &&
                    italic.text.substring(it.start, it.end) == "a b"
            },
        )

        val bold = renderInlineMarkdown("**a **b****", unspecified, unspecified)
        assertEquals("a b", bold.text)
        assertTrue(
            bold.spanStyles.any {
                it.item.fontWeight == androidx.compose.ui.text.font.FontWeight.SemiBold &&
                    bold.text.substring(it.start, it.end) == "a b"
            },
        )
    }

    @Test
    fun inlineMarkdownKeepsSpaceFlankedEmphasisLiteral() {
        val unspecified = androidx.compose.ui.graphics.Color.Unspecified
        val spaced = renderInlineMarkdown("** foo **", unspecified, unspecified)
        assertEquals("** foo **", spaced.text)
        assertTrue(spaced.spanStyles.isEmpty())

        val trailing = renderInlineMarkdown("*a *", unspecified, unspecified)
        assertEquals("*a *", trailing.text)
        assertTrue(trailing.spanStyles.isEmpty())
    }

    @Test
    fun inlineMarkdownPinsStrikethroughRangeAndMalformedLinkLiteral() {
        val unspecified = androidx.compose.ui.graphics.Color.Unspecified
        val struck = renderInlineMarkdown("~~old~~", unspecified, unspecified)
        val strike = struck.spanStyles.single {
            it.item.textDecoration == androidx.compose.ui.text.style.TextDecoration.LineThrough
        }
        assertEquals("old", struck.text.substring(strike.start, strike.end))

        val malformed = renderInlineMarkdown("[label](not a url)", unspecified, unspecified)
        assertEquals("[label](not a url)", malformed.text)
        assertTrue(malformed.getLinkAnnotations(0, malformed.length).isEmpty())
    }

    @Test
    fun summarizeErrorExtractsHttp429AndModel() {
        val raw = """pi-agent run failed: Model provider error: HTTP status 429: {"error":{"code":429,"message":"You exceeded your current quota.\nMore details","model":"gemini-3.5-flash-lite"}}"""
        val parsed = summarizeError(raw)
        assertEquals("Rate limit exceeded (HTTP 429)", parsed.title)
        assertTrue(parsed.summary.contains("You exceeded your current quota."))
        assertTrue(parsed.summary.contains("gemini-3.5-flash-lite"))
        assertTrue(parsed.hasDetails)
    }

    @Test
    fun parseMarkdownBlocksParsesGfmTableWithAlignmentAndNormalisedRows() {
        val input = """
            | Name | Score | Note |
            | --- | :---: | ---: |
            | alpha | 1 |
            | beta | 2 | ok | dropped |
        """.trimIndent()
        val blocks = parseMarkdownBlocks(input)
        assertEquals(1, blocks.size)
        assertEquals(
            MarkdownBlock.Table(
                header = listOf("Name", "Score", "Note"),
                rows = listOf(
                    listOf("alpha", "1", ""),
                    listOf("beta", "2", "ok"),
                ),
            ),
            blocks[0],
        )
    }

    @Test
    fun parseMarkdownBlocksParsesTableWithoutOuterPipesAndEscapedPipes() {
        val input = """
            expr | value
            --- | ---
            a \| b | 1
        """.trimIndent()
        assertEquals(
            listOf(
                MarkdownBlock.Table(
                    header = listOf("expr", "value"),
                    rows = listOf(listOf("a | b", "1")),
                ),
            ),
            parseMarkdownBlocks(input),
        )
    }

    @Test
    fun parseMarkdownBlocksKeepsPipeLinesWithoutSeparatorAsParagraph() {
        val shortSeparator = "| a | b |\n| -- | -- |"
        assertEquals(
            listOf(MarkdownBlock.Paragraph(shortSeparator)),
            parseMarkdownBlocks(shortSeparator),
        )
        val noSeparator = "| not | a | table |\nfollowing text"
        assertEquals(
            listOf(MarkdownBlock.Paragraph(noSeparator)),
            parseMarkdownBlocks(noSeparator),
        )
    }

    @Test
    fun parseMarkdownBlocksEndsTableAtNonPipeLine() {
        val input = """
            | h | i |
            | --- | --- |
            | 1 | 2 |
            after
        """.trimIndent()
        val blocks = parseMarkdownBlocks(input)
        assertEquals(2, blocks.size)
        assertEquals(
            MarkdownBlock.Table(
                header = listOf("h", "i"),
                rows = listOf(listOf("1", "2")),
            ),
            blocks[0],
        )
        assertEquals(MarkdownBlock.Paragraph("after"), blocks[1])
    }

    @Test
    fun parseMarkdownBlocksParsesBlockquotes() {
        val input = """
            > first line
            > second **bold**
            >
            > after gap
            Following text
        """.trimIndent()
        val blocks = parseMarkdownBlocks(input)
        assertEquals(2, blocks.size)
        assertEquals(
            MarkdownBlock.Blockquote("first line\nsecond **bold**\n\nafter gap"),
            blocks[0],
        )
        assertEquals(MarkdownBlock.Paragraph("Following text"), blocks[1])
    }

    @Test
    fun parseMarkdownBlocksParsesDividerVariantsBetweenParagraphs() {
        val input = """
            before
            ---
            ***
            _ _ _
            after
        """.trimIndent()
        assertEquals(
            listOf(
                MarkdownBlock.Paragraph("before"),
                MarkdownBlock.Divider,
                MarkdownBlock.Divider,
                MarkdownBlock.Divider,
                MarkdownBlock.Paragraph("after"),
            ),
            parseMarkdownBlocks(input),
        )
    }

    @Test
    fun parseMarkdownBlocksRejectsTableWithMismatchedSeparatorColumns() {
        val input = "a | b | c\n--- | ---\n1 | 2"
        assertEquals(
            listOf(MarkdownBlock.Paragraph(input)),
            parseMarkdownBlocks(input),
        )
    }

    @Test
    fun parseMarkdownBlocksStopsTableBeforeOtherMarkdownBlocks() {
        val table = "| h |\n| --- |\n| x |"
        val expectedTable = MarkdownBlock.Table(
            header = listOf("h"),
            rows = listOf(listOf("x")),
        )
        assertEquals(
            listOf(expectedTable, MarkdownBlock.Bullet("•", "item | pipe")),
            parseMarkdownBlocks("$table\n- item | pipe"),
        )
        assertEquals(
            listOf(expectedTable, MarkdownBlock.Blockquote("quote | pipe")),
            parseMarkdownBlocks("$table\n> quote | pipe"),
        )
        assertEquals(
            listOf(expectedTable, MarkdownBlock.Heading(2, "head | pipe")),
            parseMarkdownBlocks("$table\n## head | pipe"),
        )
        assertEquals(
            listOf(expectedTable, MarkdownBlock.CodeFence("| pipe", "")),
            parseMarkdownBlocks("$table\n``` | pipe"),
        )
    }

    @Test
    fun parseMarkdownBlocksHandlesBackslashParityInTableCells() {
        val input = """
            h1 | h2
            --- | ---
            x \\| y
            x \| y | z
            x \\\| y
        """.trimIndent()
        assertEquals(
            listOf(
                MarkdownBlock.Table(
                    header = listOf("h1", "h2"),
                    rows = listOf(
                        listOf("x \\\\", "y"),
                        listOf("x | y", "z"),
                        listOf("x \\\\| y", ""),
                    ),
                ),
            ),
            parseMarkdownBlocks(input),
        )
    }

    @Test
    fun parseMarkdownBlocksPreservesBackslashesInTableCodeSpans() {
        val input = """
            | path | note |
            | --- | --- |
            | `C:\\temp` | keep |
        """.trimIndent()
        val expectedCell = """`C:\\temp`"""
        assertEquals(
            listOf(
                MarkdownBlock.Table(
                    header = listOf("path", "note"),
                    rows = listOf(listOf(expectedCell, "keep")),
                ),
            ),
            parseMarkdownBlocks(input),
        )
    }

    @Test
    fun tablePlainTextJoinsHeaderAndEveryRow() {
        val table = MarkdownBlock.Table(
            header = listOf("Name", "Score"),
            rows = listOf(listOf("alpha", "1"), listOf("", "ok")),
        )
        assertEquals("Name | Score\nalpha | 1\n  | ok", tablePlainText(table))
    }

    @Test
    fun formatCompactCountUsesTokenScale() {
        assertEquals("0", formatCompactCount(0))
        assertEquals("999", formatCompactCount(999))
        assertEquals("52.9k", formatCompactCount(52_900))
        assertEquals("1.5M", formatCompactCount(1_500_000))
        assertEquals("0", formatCompactCount(-5))
    }

    @Test
    fun formatSessionSizeUsesBinaryUnitsAndBounds() {
        assertEquals("0 B", formatSessionSize(0))
        assertEquals("1023 B", formatSessionSize(1023))
        assertEquals(
            String.format(java.util.Locale.getDefault(), "%.1f KB", 1.0),
            formatSessionSize(1024),
        )
        assertEquals(
            String.format(java.util.Locale.getDefault(), "%.1f KB", 24.0),
            formatSessionSize(24 * 1024),
        )
        assertEquals(
            String.format(java.util.Locale.getDefault(), "%.1f MB", 1.0),
            formatSessionSize(1024L * 1024),
        )
        assertEquals(
            String.format(java.util.Locale.getDefault(), "%.1f GB", 1.0),
            formatSessionSize(1024L * 1024 * 1024),
        )
        assertEquals(
            String.format(java.util.Locale.getDefault(), "%.1f GB", 1024.0),
            formatSessionSize(1024L * 1024 * 1024 * 1024),
        )
        assertEquals(null, formatSessionSize(null))
        assertEquals(null, formatSessionSize(-1))
    }

    @Test
    fun relativeAgeBucketSelectsUnitAndQuantityAtBoundaries() {
        val now = 1_700_000_000_000L
        val minute = 60_000L
        val hour = 60 * minute
        val day = 24 * hour
        assertEquals(null, relativeAgeBucket(null, now))
        assertEquals(null, relativeAgeBucket(0L, now))
        assertEquals(null, relativeAgeBucket(-1L, now))
        // Future timestamps clamp to now; under a minute stays now.
        assertEquals(RelativeAgeBucket(RelativeAgeUnit.Now), relativeAgeBucket(now, now))
        assertEquals(RelativeAgeBucket(RelativeAgeUnit.Now), relativeAgeBucket(now + 5_000L, now))
        assertEquals(RelativeAgeBucket(RelativeAgeUnit.Now), relativeAgeBucket(now - minute + 1, now))
        // Minute -> hour -> day -> week boundaries pass the exact count.
        assertEquals(RelativeAgeBucket(RelativeAgeUnit.Minutes, 1), relativeAgeBucket(now - minute, now))
        assertEquals(RelativeAgeBucket(RelativeAgeUnit.Minutes, 59), relativeAgeBucket(now - 59 * minute, now))
        assertEquals(RelativeAgeBucket(RelativeAgeUnit.Hours, 1), relativeAgeBucket(now - hour, now))
        assertEquals(RelativeAgeBucket(RelativeAgeUnit.Hours, 23), relativeAgeBucket(now - 23 * hour, now))
        assertEquals(RelativeAgeBucket(RelativeAgeUnit.Days, 1), relativeAgeBucket(now - day, now))
        assertEquals(RelativeAgeBucket(RelativeAgeUnit.Days, 6), relativeAgeBucket(now - 6 * day, now))
        assertEquals(RelativeAgeBucket(RelativeAgeUnit.Weeks, 1), relativeAgeBucket(now - 7 * day, now))
        assertEquals(RelativeAgeBucket(RelativeAgeUnit.Weeks, 9), relativeAgeBucket(now - 69 * day, now))
        // Ten weeks and older fall through to the absolute timestamp path.
        assertEquals(
            RelativeAgeBucket(RelativeAgeUnit.OlderDays, 70),
            relativeAgeBucket(now - 70 * day, now),
        )
    }
}
