package top.felineio.feline.android.utils

/**
 * Turns a markdown reply into something worth hearing.
 *
 * A model writes for the eye: headings, bullets, table pipes, emphasis markers and code all read
 * as noise out loud. Code is dropped whole — reading an identifier list aloud is never useful —
 * while prose keeps its punctuation so the voice can phrase it. Long text is cut at sentence
 * bounds, because one request per clip keeps the first sounds quick and lets a later clip fail
 * without losing what has already been spoken.
 */

/** Longest clip in characters: roughly a minute and a half of speech, a few megabytes. */
internal const val SPEECH_CHUNK_CHARS = 1200

/** The reply as plain, speakable prose. Empty when the message is only code or markup. */
internal fun speakableText(markdown: String): String {
    val text = markdown.replace("\r\n", "\n").replace('\r', '\n')
    val out = StringBuilder()
    var inCode = false
    for (line in text.split('\n')) {
        val trimmed = line.trim()
        if (trimmed.startsWith("```") || trimmed.startsWith("~~~")) {
            inCode = !inCode
            continue
        }
        if (inCode) continue
        if (trimmed.isEmpty()) {
            out.append('\n')
            continue
        }
        if (isHorizontalRule(trimmed) || isTableDivider(trimmed)) continue
        val spoken = speakableLine(trimmed)
        if (spoken.isNotEmpty()) out.append(spoken).append('\n')
    }
    return out.toString().replace(Regex("\n{3,}"), "\n\n").trim()
}

/** Cuts the reply into clips of at most [limit] characters, preferring paragraph and sentence ends. */
internal fun chunkForSpeech(text: String, limit: Int = SPEECH_CHUNK_CHARS): List<String> {
    val clean = text.trim()
    if (clean.isEmpty() || limit <= 0) return emptyList()
    val pieces = clean.split(Regex("\n\n+")).flatMap { paragraph ->
        val value = paragraph.trim()
        when {
            value.isEmpty() -> emptyList()
            value.length <= limit -> listOf(value)
            else ->
                    splitSentences(value).flatMap { sentence ->
                        if (sentence.length <= limit) listOf(sentence)
                        else hardSplit(sentence, limit)
                    }
        }
    }
    val chunks = mutableListOf<String>()
    val current = StringBuilder()
    for (piece in pieces) {
        if (current.isNotEmpty() && current.length + 2 + piece.length > limit) {
            chunks.add(current.toString())
            current.clear()
        }
        if (current.isNotEmpty()) current.append("\n\n")
        current.append(piece)
    }
    if (current.isNotEmpty()) chunks.add(current.toString())
    return chunks
}

private val sentenceEnds = setOf('。', '｡', '！', '？', '.', '!', '?', '；', ';', '…', '\n')
private val sentenceClosers =
        setOf('"', '\'', '”', '’', '」', '』', '）', ')', '】', ']', '》', '〉')

private fun splitSentences(paragraph: String): List<String> {
    val parts = mutableListOf<String>()
    val buffer = StringBuilder()
    var index = 0
    while (index < paragraph.length) {
        val char = paragraph[index]
        buffer.append(char)
        if (char !in sentenceEnds) {
            index++
            continue
        }
        // A run of terminators and closing quotes belongs to the sentence that just ended.
        var next = index + 1
        while (next < paragraph.length && paragraph[next] in sentenceEnds) {
            buffer.append(paragraph[next])
            next++
        }
        while (next < paragraph.length && paragraph[next] in sentenceClosers) {
            buffer.append(paragraph[next])
            next++
        }
        while (next < paragraph.length && paragraph[next].isWhitespace()) next++
        val piece = buffer.toString().trim()
        if (piece.isNotEmpty()) parts.add(piece)
        buffer.clear()
        index = next
    }
    val tail = buffer.toString().trim()
    if (tail.isNotEmpty()) parts.add(tail)
    return parts
}

/** A single sentence longer than a clip: cut at the last space if there is one, else anywhere. */
private fun hardSplit(sentence: String, limit: Int): List<String> {
    val out = mutableListOf<String>()
    var rest = sentence.trim()
    while (rest.length > limit) {
        var cut = limit
        val space = rest.lastIndexOf(' ', limit - 1)
        if (space > limit / 2) cut = space
        val head = rest.substring(0, cut).trim()
        if (head.isNotEmpty()) out.add(head)
        rest = rest.substring(cut).trimStart()
    }
    if (rest.isNotEmpty()) out.add(rest)
    return out
}

private fun isHorizontalRule(line: String): Boolean {
    if (line.length < 3) return false
    val marker = line.firstOrNull { !it.isWhitespace() } ?: return false
    if (marker != '-' && marker != '*' && marker != '_') return false
    return line.all { it == marker || it.isWhitespace() } && line.count { it == marker } >= 3
}

private fun isTableDivider(line: String): Boolean {
    if (line.length < 3 || line.none { it == '|' }) return false
    return line.all { it == '|' || it == '-' || it == ':' || it.isWhitespace() } &&
            line.contains('-')
}

private fun speakableLine(line: String): String {
    var value = line
    value = value.replace(Regex("^(#{1,6})\\s+"), "")
    while (value.startsWith(">")) value = value.substring(1).trimStart()
    value = value.replace(Regex("^[-*+]\\s+"), "")
    value = value.replace(Regex("^\\d+[.)]\\s+"), "")
    value = value.replace(Regex("^\\[[ xX]\\]\\s*"), "")
    if (value.contains('|')) {
        val cells =
                value.trim()
                        .trim('|')
                        .split('|')
                        .map { it.trim() }
                        .filter { it.isNotEmpty() }
        value = cells.joinToString(", ")
    }
    return inlineText(value).trim()
}

private fun inlineText(value: String): String {
    var text = value
    // Images carry no words for the voice; their alt text is usually a filename.
    text = text.replace(Regex("!\\[[^\\]]*\\]\\([^)]*\\)"), "")
    // Links keep the label and lose the target; a labelled URL still reads as the URL.
    text = text.replace(Regex("\\[([^\\]]+)\\]\\([^)]*\\)"), { it.groupValues[1] })
    text = text.replace(Regex("\\[([^\\]]+)\\]\\[[^\\]]*\\]"), { it.groupValues[1] })
    text = text.replace(Regex("<((?:https?|mailto):[^>]+)>"), { it.groupValues[1] })
    // Markup that survived the line pass: tags first, entities second, so a literal `&lt;`
    // is not mistaken for an opening tag afterwards.
    text = text.replace(Regex("<[^>]+>"), "")
    text = decodeEntities(text)
    // Backticks and emphasis markers are punctuation to the voice, so their content stays.
    text = text.replace(Regex("`+"), "")
    text = text.replace(Regex("[*~]+"), "")
    text = text.replace(Regex("\\b_([^_]+)_\\b"), { it.groupValues[1] })
    return text.replace(Regex("[ \\t\u00A0]+"), " ")
}

private fun decodeEntities(value: String): String {
    var text = value
    val entities =
            mapOf(
                    "&amp;" to "&",
                    "&lt;" to "<",
                    "&gt;" to ">",
                    "&quot;" to "\"",
                    "&#39;" to "'",
                    "&#x27;" to "'",
                    "&nbsp;" to " ",
                    "&mdash;" to "—",
                    "&ndash;" to "–",
                    "&hellip;" to "…"
            )
    for ((entity, replacement) in entities) text = text.replace(entity, replacement)
    return text
}
