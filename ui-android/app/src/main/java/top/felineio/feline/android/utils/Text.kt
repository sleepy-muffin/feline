package top.felineio.feline.android.utils

import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.withStyle
import androidx.compose.ui.unit.TextUnit

internal fun italicizeOutsideQuotes(text: String): String {
    val result = StringBuilder()
    val segment = StringBuilder()
    var quoted = false
    var quote = '\u0000'
    fun flush() {
        val value = segment.toString()
        if (quoted || value.isBlank()) {
            result.append(value)
        } else {
            appendItalicLines(result, value)
        }
        segment.clear()
    }
    text.forEach { char ->
        if (char == '"' || char == '“' || char == '”') {
            flush()
            result.append(char)
            if (!quoted) {
                quoted = true
                quote = if (char == '“') '”' else char
            } else if (char == quote || char == '”' && quote == '”') quoted = false
        } else segment.append(char)
    }
    flush()
    return result.toString()
}

/*
 * Inline emphasis never crosses a newline (see findClosingMarker), so a multi-line stretch of
 * narration cannot be wrapped in a single pair of markers. Wrap each non-blank line on its own,
 * keeping its indentation, trailing whitespace and the newlines between lines intact.
 */
private fun appendItalicLines(result: StringBuilder, value: String) {
    var index = 0
    while (index < value.length) {
        val lineEnd = value.indexOf('\n', index).let { if (it < 0) value.length else it }
        val line = value.substring(index, lineEnd)
        if (line.isBlank()) {
            result.append(line)
        } else {
            val lead = line.takeWhile { it.isWhitespace() }
            val trail = line.takeLastWhile { it.isWhitespace() }
            val core = stripOrphanStars(line.trim())
            when {
                core.isEmpty() -> result.append(line)
                // Already italic: a line bounded by markers is left as is, never wrapped a second
                // time.
                core.length >= 2 && core.startsWith("*") && core.endsWith("*") ->
                        result.append(lead).append(core).append(trail)
                else -> result.append(lead).append('*').append(core).append('*').append(trail)
            }
        }
        if (lineEnd < value.length) {
            result.append('\n')
            index = lineEnd + 1
        } else {
            index = value.length
        }
    }
}

/**
 * Removes asterisks that never close an emphasis pair. Stars are paired left to right; if an odd
 * one is left open at the end of the line it is dropped, so a stale `*` cannot leak italics or
 * survive as a visible marker. Matched pairs are kept untouched.
 */
private fun stripOrphanStars(value: String): String {
    var openIndex = -1
    value.forEachIndexed { i, c -> if (c == '*') openIndex = if (openIndex < 0) i else -1 }
    if (openIndex < 0) return value
    val out = StringBuilder(value.length - 1)
    value.forEachIndexed { i, c -> if (i != openIndex) out.append(c) }
    return out.toString()
}

internal fun nowEpochSeconds(): Long = System.currentTimeMillis() / 1000L

internal fun formatInterval(seconds: Long): String {
    val s = seconds.coerceAtLeast(0)
    return when {
        s < 60 -> "${s}s"
        s < 3_600 -> "${s / 60}m"
        s < 86_400 -> "${s / 3_600}h"
        else -> {
            val days = s / 86_400
            when {
                days < 7 -> "${days}d"
                days < 30 -> "${days / 7}w"
                days < 365 -> "${days / 30}mo"
                else -> "${days / 365}y"
            }
        }
    }
}

internal fun removeQuotes(text: String): String {
    val quoteChars = charArrayOf('"', '\u201C', '\u201D', '\u2018', '\u2019')
    return text.filterNot { it in quoteChars }
}

/**
 * Minimal inline markdown: **bold** (same contrast as the body, just heavier), *italic* (softer
 * contrast) and `inline code` (monospace on a faint slip). Emphasis only opens at a word boundary
 * and only closes on the same line, so stray asterisks (like `2*3` or `f*ck`), bullets (`* item`),
 * and unclosed markers while streaming stay literal instead of leaking italic across the rest of
 * the reply. Backticks are likewise kept literal until a matching run closes on the same line.
 */
internal fun renderMarkdown(
        text: String,
        boldColor: Color,
        italicColor: Color,
        codeColor: Color = boldColor,
        codeBackground: Color = Color.Transparent,
        codeSize: TextUnit? = null
): AnnotatedString = buildAnnotatedString {
    val plain = StringBuilder()
    fun flush() {
        if (plain.isNotEmpty()) {
            append(plain.toString())
            plain.clear()
        }
    }
    var i = 0
    while (i < text.length) {
        if (text[i] == '`') {
            var run = 1
            while (i + run < text.length && text[i + run] == '`') run++
            val contentStart = i + run
            val close = findClosingBackticks(text, contentStart, run)
            if (close >= contentStart) {
                flush()
                withStyle(
                        SpanStyle(
                                fontFamily = FontFamily.Monospace,
                                fontSize = codeSize ?: TextUnit.Unspecified,
                                color = codeColor,
                                background = codeBackground
                        )
                ) { append(text.substring(contentStart, close)) }
                i = close + run
            } else {
                plain.append(text, i, i + run)
                i += run
            }
            continue
        }
        if (text[i] != '*') {
            plain.append(text[i])
            i++
            continue
        }
        var run = 1
        while (i + run < text.length && text[i + run] == '*') run++
        // A triple run means bold + italic; fall back to bold when no triple closer exists.
        val lengths = if (run >= 3) listOf(3, 2) else listOf(run.coerceAtMost(2))
        var matched = false
        for (len in lengths) {
            val contentStart = i + len
            if (!opensEmphasis(text, i, len)) continue
            val close = findClosingMarker(text, contentStart, "*".repeat(len))
            if (close <= contentStart) continue
            flush()
            val style =
                    when (len) {
                        3 ->
                                SpanStyle(
                                        fontWeight = FontWeight.Bold,
                                        fontStyle = FontStyle.Italic,
                                        color = boldColor
                                )
                        2 -> SpanStyle(fontWeight = FontWeight.Bold, color = boldColor)
                        else -> SpanStyle(fontStyle = FontStyle.Italic, color = italicColor)
                    }
            withStyle(style) { append(text.substring(contentStart, close)) }
            i = close + len
            matched = true
            break
        }
        if (matched) continue
        plain.append(text, i, i + run)
        i += run
    }
    flush()
}

/**
 * Finds the closing backtick run on the same line. A run of the same length closes the span; runs
 * of another length are skipped so ` ``code`` ` can contain a lone backtick. Unclosed backticks
 * return -1 and stay literal, which keeps streaming output readable.
 */
private fun findClosingBackticks(text: String, from: Int, run: Int): Int {
    val lineEnd = text.indexOf('\n', from).let { if (it < 0) text.length else it }
    var index = text.indexOf('`', from)
    while (index >= 0 && index < lineEnd) {
        var count = 1
        while (index + count < lineEnd && text[index + count] == '`') count++
        if (count == run) return index
        index = text.indexOf('`', index + count)
    }
    return -1
}

/**
 * Emphasis may only open where the marker is not glued to a letter or digit, and where it is
 * immediately followed by text. That keeps arithmetic and mid-word asterisks literal.
 */
internal fun opensEmphasis(text: String, index: Int, markerLength: Int): Boolean {
    val before = text.getOrNull(index - 1)
    if (before != null && before.isLetterOrDigit()) return false
    val after = text.getOrNull(index + markerLength) ?: return false
    return !after.isWhitespace()
}

/**
 * Finds the closing marker for inline emphasis on the same line. The closer must hug the text
 * before it, must not sit inside a longer run of asterisks, and must not be glued to a following
 * word, so a lone marker cannot italicize the rest of the reply.
 */
internal fun findClosingMarker(text: String, from: Int, marker: String): Int {
    val lineEnd = text.indexOf('\n', from).let { if (it < 0) text.length else it }
    var index = text.indexOf(marker, from)
    while (index >= 0 && index < lineEnd) {
        val before = text.getOrNull(index - 1)
        val after = text.getOrNull(index + marker.length)
        val hugsText = before != null && !before.isWhitespace()
        val cleanEdge = after == null || (!after.isLetterOrDigit() && after != '*')
        if (hugsText && cleanEdge) return index
        index = text.indexOf(marker, index + 1)
    }
    return -1
}
