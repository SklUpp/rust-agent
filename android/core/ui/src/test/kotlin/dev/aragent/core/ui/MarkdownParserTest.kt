package dev.aragent.core.ui

import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

class MarkdownParserTest {

    @Test
    fun fourBacktickFenceKeepsInnerTripleBackticksAsContent() {
        val markdown = "````markdown\n```kotlin\ncode\n```\n````"
        val blocks = parseMarkdownBlocks(markdown)
        assertEquals(1, blocks.size)
        val fence = blocks.single() as MarkdownBlock.CodeFence
        assertEquals("markdown", fence.language)
        assertEquals("```kotlin\ncode\n```", fence.code)
    }

    @Test
    fun tildeFenceParsesLikeBacktickFence() {
        val markdown = "before\n\n~~~kotlin\nval x = 1\n~~~"
        val blocks = parseMarkdownBlocks(markdown)
        assertEquals(2, blocks.size)
        val fence = blocks[1] as MarkdownBlock.CodeFence
        assertEquals("kotlin", fence.language)
        assertEquals("val x = 1", fence.code)
    }

    @Test
    fun closingFenceMustMatchOpeningChar() {
        // A backtick line inside a tilde fence is content, not a closer.
        val markdown = "~~~\n```\nstill code\n~~~"
        val blocks = parseMarkdownBlocks(markdown)
        assertEquals(1, blocks.size)
        val fence = blocks.single() as MarkdownBlock.CodeFence
        assertEquals("```\nstill code", fence.code)
        assertTrue(fence.language.isEmpty())
    }

    @Test
    fun infoStringFenceDoesNotCloseOuterBacktickFence() {
        // ````markdown inside a ``` fence is content, not a closer: a
        // closing fence must have a blank info string.
        val markdown = "```\n````markdown\ncode\n```"
        val blocks = parseMarkdownBlocks(markdown)
        assertEquals(1, blocks.size)
        val fence = blocks.single() as MarkdownBlock.CodeFence
        assertEquals("````markdown\ncode", fence.code)
        assertTrue(fence.language.isEmpty())
    }

    @Test
    fun infoStringFenceDoesNotCloseOuterTildeFence() {
        val markdown = "~~~\n~~~kotlin\ncode\n~~~"
        val blocks = parseMarkdownBlocks(markdown)
        assertEquals(1, blocks.size)
        val fence = blocks.single() as MarkdownBlock.CodeFence
        assertEquals("~~~kotlin\ncode", fence.code)
        assertTrue(fence.language.isEmpty())
    }

    @Test
    fun longerClosingFenceStillCloses() {
        val markdown = "```kotlin\nx\n````"
        val blocks = parseMarkdownBlocks(markdown)
        val fence = blocks.single() as MarkdownBlock.CodeFence
        assertEquals("kotlin", fence.language)
        assertEquals("x", fence.code)
    }
}
