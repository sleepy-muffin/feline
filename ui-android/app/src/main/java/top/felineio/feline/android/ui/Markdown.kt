package top.felineio.feline.android.ui

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.TextUnit
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import top.felineio.feline.android.utils.renderMarkdown

internal sealed class MarkdownBlock {
    data class Paragraph(val text: String) : MarkdownBlock()

    data class Heading(val level: Int, val text: String) : MarkdownBlock()

    data class Divider(val marker: Char) : MarkdownBlock()

    data class Table(
            val header: List<String>,
            val alignments: List<TextAlign>,
            val rows: List<List<String>>
    ) : MarkdownBlock()

    data class CodeBlock(val language: String, val text: String) : MarkdownBlock()
}

private data class TableParse(val block: MarkdownBlock.Table, val next: Int)

private val HeadingPattern = Regex("^(#{1,6})[ \\t]+(.*)$")
private val DividerPattern = Regex("^\\s*([-*_])(?:\\s*\\1){2,}\\s*$")
private val SeparatorCellPattern = Regex("^:?-+:?$")

internal fun parseMarkdownBlocks(text: String): List<MarkdownBlock> {
    val lines = text.replace("\r\n", "\n").replace('\r', '\n').split('\n')
    val blocks = mutableListOf<MarkdownBlock>()
    var i = 0
    while (i < lines.size) {
        val line = lines[i]
        if (line.isBlank()) {
            i++
            continue
        }

        val fence = fenceOpen(line)
        if (fence != null) {
            val (marker, language) = fence
            val body = StringBuilder()
            i++
            while (i < lines.size) {
                if (isFenceClose(lines[i], marker)) {
                    i++
                    break
                }
                if (body.isNotEmpty()) body.append('\n')
                body.append(lines[i])
                i++
            }
            blocks.add(MarkdownBlock.CodeBlock(language, body.toString()))
            continue
        }

        val heading = parseHeading(line)
        if (heading != null) {
            blocks.add(heading)
            i++
            continue
        }

        if (isDivider(line)) {
            blocks.add(MarkdownBlock.Divider(line.trim().first()))
            i++
            continue
        }

        val table = parseTable(lines, i)
        if (table != null) {
            blocks.add(table.block)
            i = table.next
            continue
        }

        val paragraph = mutableListOf<String>()
        while (i < lines.size) {
            val current = lines[i]
            if (current.isBlank()) break
            if (paragraph.isNotEmpty() && isBlockStart(lines, i)) break
            paragraph.add(current)
            i++
        }
        if (paragraph.isNotEmpty())
                blocks.add(MarkdownBlock.Paragraph(paragraph.joinToString("\n")))
    }
    return blocks
}

private fun isBlockStart(lines: List<String>, index: Int): Boolean {
    val line = lines[index]
    if (line.isBlank()) return true
    if (fenceOpen(line) != null) return true
    if (parseHeading(line) != null) return true
    if (isDivider(line)) return true
    return parseTable(lines, index) != null
}

private fun fenceOpen(line: String): Pair<String, String>? {
    val trimmed = line.trimStart()
    val char =
            when {
                trimmed.startsWith("```") -> '`'
                trimmed.startsWith("~~~") -> '~'
                else -> return null
            }
    var count = 0
    while (count < trimmed.length && trimmed[count] == char) count++
    if (count < 3) return null
    val marker = char.toString().repeat(count)
    return marker to trimmed.substring(count).trim()
}

private fun isFenceClose(line: String, marker: String): Boolean {
    val trimmed = line.trim()
    if (trimmed.length < marker.length) return false
    val char = marker[0]
    return trimmed.all { it == char }
}

private fun parseHeading(line: String): MarkdownBlock.Heading? {
    val match = HeadingPattern.matchEntire(line.trim()) ?: return null
    val content = match.groupValues[2].trim()
    if (content.isEmpty()) return null
    return MarkdownBlock.Heading(match.groupValues[1].length, content)
}

private fun isDivider(line: String): Boolean = DividerPattern.matches(line)

private fun parseTable(lines: List<String>, start: Int): TableParse? {
    val headerLine = lines[start]
    if (!headerLine.contains('|')) return null
    if (start + 1 >= lines.size) return null
    val separatorLine = lines[start + 1]
    if (!separatorLine.contains('|')) return null

    val header = splitTableRow(headerLine)
    val separator = splitTableRow(separatorLine)
    if (header.isEmpty() || separator.isEmpty()) return null
    if (header.size != separator.size) return null
    if (!separator.all { SeparatorCellPattern.matches(it.trim()) }) return null

    val alignments = separator.map { parseAlignment(it) }
    val rows = mutableListOf<List<String>>()
    var i = start + 2
    while (i < lines.size) {
        val line = lines[i]
        if (line.isBlank() || !line.contains('|')) break
        rows.add(normalizeCells(splitTableRow(line), header.size))
        i++
    }
    return TableParse(MarkdownBlock.Table(header, alignments, rows), i)
}

private fun splitTableRow(line: String): List<String> {
    val trimmed = line.trim()
    val cells = mutableListOf<String>()
    val cell = StringBuilder()
    var start = 0
    var end = trimmed.length
    if (trimmed.startsWith("|")) start = 1
    if (trimmed.endsWith("|") && end > start) end -= 1
    var i = start
    while (i < end) {
        val char = trimmed[i]
        if (char == '\\' && i + 1 < end && trimmed[i + 1] == '|') {
            cell.append('|')
            i += 2
            continue
        }
        if (char == '|') {
            cells.add(cell.toString().trim())
            cell.clear()
            i++
            continue
        }
        cell.append(char)
        i++
    }
    cells.add(cell.toString().trim())
    return cells
}

private fun normalizeCells(cells: List<String>, count: Int): List<String> {
    if (cells.size == count) return cells
    if (cells.size > count) return cells.take(count)
    return cells + List(count - cells.size) { "" }
}

private fun parseAlignment(cell: String): TextAlign {
    val value = cell.trim()
    val left = value.startsWith(":")
    val right = value.endsWith(":")
    return when {
        left && right -> TextAlign.Center
        right -> TextAlign.End
        else -> TextAlign.Start
    }
}

@Composable
internal fun MarkdownText(
        text: String,
        theme: AppTheme,
        color: Color,
        fontSize: TextUnit,
        lineHeight: TextUnit,
        modifier: Modifier = Modifier,
        italicColor: Color = theme.italicInk,
        fontFamily: FontFamily? = chatFontFamily(),
        fontStyle: FontStyle? = null,
        applyDropCap: Boolean = false
) {
    val blocks = remember(text) { parseMarkdownBlocks(text) }
    val codeColor = theme.accent
    val codeBackground = theme.codeSurface
    Column(
            modifier = modifier,
            verticalArrangement = Arrangement.spacedBy(if (theme.manuscript) 6.dp else 8.dp)
    ) {
        blocks.forEachIndexed { index, block ->
            when (block) {
                is MarkdownBlock.Paragraph -> {
                    val body =
                            remember(
                                    block.text,
                                    color,
                                    italicColor,
                                    codeColor,
                                    codeBackground,
                                    fontSize
                            ) {
                                renderMarkdown(
                                        block.text,
                                        color,
                                        italicColor,
                                        codeColor,
                                        codeBackground,
                                        codeSize = fontSize * 0.9f
                                )
                            }
                    val shown = if (applyDropCap && index == 0) withDropCap(body, theme) else body
                    Text(
                            chatScriptFonts(shown),
                            color = color,
                            fontFamily = fontFamily,
                            fontStyle = fontStyle,
                            fontSize = fontSize,
                            lineHeight = lineHeight,
                            modifier = Modifier.fillMaxWidth()
                    )
                }
                is MarkdownBlock.Heading ->
                        MarkdownHeading(
                                block,
                                theme,
                                color,
                                italicColor,
                                fontSize,
                                lineHeight,
                                fontFamily,
                                fontStyle,
                                codeColor,
                                codeBackground
                        )
                is MarkdownBlock.Divider -> MarkdownDivider(theme)
                is MarkdownBlock.Table ->
                        MarkdownTable(
                                block,
                                theme,
                                color,
                                italicColor,
                                fontSize,
                                lineHeight,
                                fontFamily,
                                fontStyle,
                                codeColor,
                                codeBackground
                        )
                is MarkdownBlock.CodeBlock -> MarkdownCodeBlock(block, theme)
            }
        }
    }
}

@Composable
private fun MarkdownHeading(
        heading: MarkdownBlock.Heading,
        theme: AppTheme,
        color: Color,
        italicColor: Color,
        fontSize: TextUnit,
        lineHeight: TextUnit,
        fontFamily: FontFamily?,
        fontStyle: FontStyle?,
        codeColor: Color,
        codeBackground: Color
) {
    val scale =
            when (heading.level) {
                1 -> 1.5f
                2 -> 1.32f
                3 -> 1.18f
                4 -> 1.08f
                else -> 1.0f
            }
    val headingSize = fontSize.scaled(scale)
    val headingLine = lineHeight.scaled(scale)
    val headingFamily =
            when {
                theme.manuscript -> theme.displayFamily
                theme.playful -> theme.playfulFamily
                else -> fontFamily
            }
    val headingStyle =
            when {
                theme.manuscript || theme.playful -> FontStyle.Normal
                else -> fontStyle
            }
    val body =
            remember(heading.text, color, italicColor, codeColor, codeBackground, headingSize) {
                renderMarkdown(
                        heading.text,
                        color,
                        italicColor,
                        codeColor,
                        codeBackground,
                        codeSize = headingSize * 0.9f
                )
            }
    Text(
            chatScriptFonts(body),
            color = if (heading.level <= 3) theme.accent else color,
            fontFamily = headingFamily,
            fontStyle = headingStyle,
            fontSize = headingSize,
            lineHeight = headingLine,
            fontWeight = if (theme.manuscript) FontWeight.Normal else FontWeight.SemiBold,
            letterSpacing = if (theme.manuscript) 0.6.sp else if (theme.playful) 0.2.sp else 0.sp,
            modifier = Modifier.fillMaxWidth()
    )
}

@Composable
private fun MarkdownDivider(theme: AppTheme) {
    when {
        theme.manuscript -> OrnamentRule(theme, Modifier.padding(vertical = 2.dp))
        theme.playful -> BlossomRule(theme, Modifier.padding(vertical = 2.dp))
        else ->
                FadingRule(
                        theme,
                        Modifier.fillMaxWidth().padding(vertical = 4.dp),
                        fadeIn = true,
                        alpha = 0.55f
                )
    }
}

@Composable
private fun MarkdownCodeBlock(block: MarkdownBlock.CodeBlock, theme: AppTheme) {
    if (block.text.isEmpty()) return
    val shape = RoundedCornerShape(if (theme.manuscript) 2.dp else 8.dp)
    val scroll = rememberScrollState()
    Box(
            Modifier.fillMaxWidth()
                    .clip(shape)
                    .background(theme.codeSurface)
                    .border(1.dp, theme.line.copy(alpha = 0.8f), shape)
                    .padding(horizontal = 10.dp, vertical = 8.dp)
    ) {
        Text(
                block.text,
                color = theme.bodyInk,
                fontFamily = FontFamily.Monospace,
                fontSize = theme.monoTextSize,
                lineHeight = theme.monoLineHeight,
                modifier = Modifier.horizontalScroll(scroll)
        )
    }
}

@Composable
private fun MarkdownTable(
        table: MarkdownBlock.Table,
        theme: AppTheme,
        color: Color,
        italicColor: Color,
        fontSize: TextUnit,
        lineHeight: TextUnit,
        fontFamily: FontFamily?,
        fontStyle: FontStyle?,
        codeColor: Color,
        codeBackground: Color
) {
    val shape = RoundedCornerShape(if (theme.manuscript) 2.dp else 10.dp)
    val borderColor =
            if (theme.playful) theme.accent.copy(alpha = 0.35f) else theme.line.copy(alpha = 0.85f)
    val cellSize = fontSize.scaled(0.94f)
    val cellLine = lineHeight.scaled(0.94f)
    Column(
            Modifier.fillMaxWidth()
                    .clip(shape)
                    .background(theme.surface)
                    .border(1.dp, borderColor, shape)
    ) {
        MarkdownTableRow(
                table.header,
                table.alignments,
                theme,
                color,
                italicColor,
                cellSize,
                cellLine,
                fontFamily,
                fontStyle,
                codeColor,
                codeBackground,
                header = true
        )
        table.rows.forEach { row ->
            Box(Modifier.fillMaxWidth().height(1.dp).background(theme.line.copy(alpha = 0.55f)))
            MarkdownTableRow(
                    row,
                    table.alignments,
                    theme,
                    color,
                    italicColor,
                    cellSize,
                    cellLine,
                    fontFamily,
                    fontStyle,
                    codeColor,
                    codeBackground,
                    header = false
            )
        }
    }
}

@Composable
private fun MarkdownTableRow(
        cells: List<String>,
        alignments: List<TextAlign>,
        theme: AppTheme,
        color: Color,
        italicColor: Color,
        fontSize: TextUnit,
        lineHeight: TextUnit,
        fontFamily: FontFamily?,
        fontStyle: FontStyle?,
        codeColor: Color,
        codeBackground: Color,
        header: Boolean
) {
    val headerFamily =
            when {
                theme.manuscript -> theme.displayFamily
                theme.playful -> theme.playfulFamily
                else -> fontFamily
            }
    Row(
            Modifier.fillMaxWidth()
                    .background(
                            if (header)
                                    theme.surfaceHigh.copy(
                                            alpha = if (theme.manuscript) 0.6f else 0.5f
                                    )
                            else Color.Transparent
                    ),
            verticalAlignment = Alignment.Top
    ) {
        for (index in alignments.indices) {
            val cell = cells.getOrElse(index) { "" }
            val align = alignments[index]
            val cellColor = if (header) theme.accent else color
            val cellFamily = if (header) headerFamily else fontFamily
            val cellStyle = if (header) FontStyle.Normal else fontStyle
            val annotated =
                    remember(cell, cellColor, italicColor, codeColor, codeBackground, fontSize) {
                        renderMarkdown(
                                cell,
                                cellColor,
                                italicColor,
                                codeColor,
                                codeBackground,
                                codeSize = fontSize * 0.9f
                        )
                    }
            Box(
                    Modifier.weight(1f).padding(horizontal = 8.dp, vertical = 6.dp),
                    contentAlignment =
                            when (align) {
                                TextAlign.Center -> Alignment.Center
                                TextAlign.End -> Alignment.CenterEnd
                                else -> Alignment.CenterStart
                            }
            ) {
                Text(
                        chatScriptFonts(annotated),
                        color = cellColor,
                        fontFamily = cellFamily,
                        fontStyle = cellStyle,
                        fontSize = fontSize,
                        lineHeight = lineHeight,
                        fontWeight = if (header) FontWeight.SemiBold else FontWeight.Normal,
                        textAlign = align,
                        modifier = Modifier.fillMaxWidth()
                )
            }
        }
    }
}

private fun TextUnit.scaled(factor: Float): TextUnit = (value * factor).sp
