package top.felineio.feline.android.ui

import android.graphics.BitmapFactory
import androidx.compose.animation.core.Animatable
import androidx.compose.animation.core.tween
import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.InsertDriveFile
import androidx.compose.material.icons.filled.ArrowUpward
import androidx.compose.material.icons.filled.AttachFile
import androidx.compose.material.icons.filled.Close
import androidx.compose.material.icons.filled.Download
import androidx.compose.material.icons.filled.Share
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.LocalClipboardManager
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Density
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import top.felineio.feline.android.DeleteTarget
import top.felineio.feline.android.EditTarget
import top.felineio.feline.android.LiveRow
import top.felineio.feline.android.utils.*
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import uniffi.feline_ffi.*

internal const val PRESENT_FILE_TOOL = "present_file"

/** The one tool whose result stores pictures, so the transcript shows them beside it. */
internal const val VIEW_PICTURE_TOOL = "view_picture"

/**
 * The marginal number every message carries: its database id, in the same place on the page. A
 * message that has been compacted reads as a cross-reference to the fold that swallowed it: `3
 * folded 12` means "message id 3, now part of the fold stored as message id 12". It is set in tiny
 * italics so it reads as a scribe's note, not a badge.
 */
@Composable
internal fun MarginMark(
        number: Int,
        foldedInto: Int?,
        theme: AppTheme,
        modifier: Modifier = Modifier,
        folded: Boolean = false
) {
    val muted = theme.muted.copy(alpha = 0.55f)
    val rubrum = theme.accent.copy(alpha = 0.7f)
    Row(modifier, verticalAlignment = Alignment.CenterVertically) {
        Text("$number", color = muted, fontSize = 9.sp, fontStyle = FontStyle.Italic)
        if (foldedInto != null) {
            Text(
                    "  ${tr("folded")} ",
                    color = rubrum,
                    fontSize = 9.sp,
                    fontStyle = FontStyle.Italic
            )
            Text("$foldedInto", color = rubrum, fontSize = 9.sp, fontStyle = FontStyle.Italic)
        } else if (folded) {
            Text("  ${tr("folded")}", color = rubrum, fontSize = 9.sp, fontStyle = FontStyle.Italic)
        }
    }
}

@Composable
internal fun SummaryMessageView(
        turn: Turn,
        theme: AppTheme,
        number: Int,
        canEdit: Boolean,
        diary: Boolean = false,
        onEdit: () -> Unit
) {
    val folded = turn.foldedInto != null
    val ink = if (folded) theme.muted.copy(alpha = 0.75f) else theme.bodyInk
    Column(verticalArrangement = Arrangement.spacedBy(if (theme.manuscript) 6.dp else 8.dp)) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            Text(
                    if (!theme.manuscript) tr("Compacted")
                    else if (diary) tr("\u2766  FROM THE DIARY  \u2766")
                    else tr("\u2766  PREVIOUSLY IN THE TALE  \u2766"),
                    color = theme.accent.copy(alpha = if (folded) 0.55f else 0.9f),
                    fontFamily =
                            when {
                                theme.manuscript -> theme.displayFamily
                                theme.playful -> theme.playfulFamily
                                else -> null
                            },
                    fontSize = 11.sp,
                    fontWeight = FontWeight.Normal,
                    letterSpacing =
                            if (theme.manuscript) 1.sp else if (theme.playful) 0.4.sp else 0.sp,
                    modifier = Modifier.weight(1f, fill = false)
            )
            Spacer(Modifier.width(10.dp))
            FadingRule(theme, Modifier.weight(1f), fadeIn = false, alpha = 0.55f)
            Spacer(Modifier.width(8.dp))
            MarginMark(number, null, theme)
        }
        MarkdownText(
                text = turn.text,
                theme = theme,
                color = ink,
                fontSize = 13.sp,
                lineHeight = if (theme.manuscript) 22.sp else 20.sp,
                italicColor = theme.italicInk,
                fontFamily = chatFontFamily(),
                fontStyle = if (chatFontItalic()) FontStyle.Italic else null,
                modifier =
                        Modifier.fillMaxWidth()
                                .then(
                                        if (diary && theme.manuscript && !folded)
                                                Modifier.drawBehind {
                                                    drawLine(
                                                            theme.accent.copy(alpha = 0.45f),
                                                            Offset(1f, 0f),
                                                            Offset(1f, size.height),
                                                            strokeWidth = 2f
                                                    )
                                                }
                                        else Modifier
                                )
                                .clickable(enabled = canEdit) { onEdit() }
                                .padding(
                                        start =
                                                if (theme.manuscript) {
                                                    if (diary) 14.dp else 10.dp
                                                } else 0.dp,
                                        top = if (theme.manuscript) 2.dp else 0.dp
                                )
        )
        if (theme.manuscript)
                FadingRule(theme, Modifier.fillMaxWidth(), fadeIn = true, alpha = 0.35f)
    }
}

/** A thought block: a quiet "Reasoning" tag over dimmed, indented prose. */
@Composable
internal fun ReasoningMessageView(
        text: String,
        theme: AppTheme,
        number: Int? = null,
        streaming: Boolean = false,
        singleLine: Boolean = false
) {
    val ink = theme.muted.copy(alpha = 0.9f)
    Row(Modifier.fillMaxWidth().height(IntrinsicSize.Min)) {
        Box(Modifier.width(2.dp).fillMaxHeight().background(theme.line.copy(alpha = 0.8f)))
        Column(Modifier.padding(start = 10.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                Text(
                        if (streaming) tr("Reasoning\u2026") else tr("Reasoning"),
                        color = theme.muted,
                        fontSize = 10.sp,
                        fontWeight = FontWeight.Medium
                )
                if (number != null) {
                    Spacer(Modifier.width(8.dp))
                    MarginMark(number, null, theme)
                }
            }
            if (singleLine) {
                val preview = remember(text) { text.replace(Regex("\\s+"), " ").trim() }
                if (preview.isNotEmpty()) {
                    Text(
                            preview,
                            color = ink,
                            fontSize = 13.sp,
                            lineHeight = 20.sp,
                            fontFamily = chatFontFamily(),
                            fontStyle = if (chatFontItalic()) FontStyle.Italic else null,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                            modifier = Modifier.fillMaxWidth()
                    )
                }
            } else {
                MarkdownText(
                        text = text,
                        theme = theme,
                        color = ink,
                        fontSize = 13.sp,
                        lineHeight = 20.sp,
                        italicColor = theme.italicInk,
                        fontFamily = chatFontFamily(),
                        fontStyle = if (chatFontItalic()) FontStyle.Italic else null,
                        modifier = Modifier.fillMaxWidth()
                )
            }
        }
    }
}

/** Tool traffic: a small heading over a sunken, full-width monospace block. */
@Composable
internal fun ToolMessageView(
        title: String,
        text: String,
        theme: AppTheme,
        number: Int? = null,
        singleLine: Boolean = false,
        pictures: List<Picture> = emptyList()
) {
    Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            Text(title, color = theme.accent, fontSize = 11.sp, fontWeight = FontWeight.SemiBold)
            if (number != null) {
                Spacer(Modifier.width(8.dp))
                MarginMark(number, null, theme)
            }
        }
        Box(
                Modifier.fillMaxWidth()
                        .clip(RoundedCornerShape(6.dp))
                        .background(theme.codeSurface)
                        .padding(horizontal = 10.dp, vertical = 8.dp)
        ) {
            Text(
                    text,
                    color = theme.bodyInk,
                    fontFamily = FontFamily.Monospace,
                    fontSize = theme.toolTextSize,
                    lineHeight = theme.toolLineHeight,
                    maxLines = if (singleLine) 1 else Int.MAX_VALUE,
                    overflow = TextOverflow.Ellipsis
            )
        }
        PictureStrip(pictures, theme)
    }
}

/** Decode the stored JPEG derivative off the composition thread; a bad sequence is a blank frame. */
private fun decodePicture(data: ByteArray): ImageBitmap? =
        runCatching { BitmapFactory.decodeByteArray(data, 0, data.size)?.asImageBitmap() }.getOrNull()

/**
 * One picture the model received, framed like a mounted print: the mat is 85 % as wide as the
 * transcript and 45 % of that width tall, so every picture occupies the same slab whatever its
 * own ratio. The picture keeps its ratio inside the mat, leaving empty edges where they disagree.
 */
@Composable
internal fun PictureFrame(picture: Picture, theme: AppTheme) {
    val image by
            produceState<ImageBitmap?>(initialValue = null, picture.id, picture.data.size) {
                value = withContext(Dispatchers.IO) { decodePicture(picture.data) }
            }
    val shape =
            RoundedCornerShape(
                    when {
                        theme.manuscript -> 2.dp
                        theme.playful -> 14.dp
                        else -> 10.dp
                    }
            )
    BoxWithConstraints(Modifier.fillMaxWidth(), contentAlignment = Alignment.Center) {
        // Size the mat in dp straight from the available width rather than through
        // `aspectRatio`: an unbounded width would make `aspectRatio` fall back to a
        // zero-size slab, which is exactly the "folded to a single line" bug. Here the
        // frame is always 85 % of the width across and 45 % of the width tall.
        val matWidth = maxWidth * 0.85f
        val matHeight = maxWidth * 0.45f
        Column(
                Modifier.width(matWidth),
                horizontalAlignment = Alignment.CenterHorizontally,
                verticalArrangement = Arrangement.spacedBy(4.dp)
        ) {
            Box(
                    Modifier.width(matWidth)
                            .height(matHeight)
                            .clip(shape)
                            .background(theme.surface)
                            .border(1.dp, theme.line.copy(alpha = 0.75f), shape),
                    contentAlignment = Alignment.Center
            ) {
                val bitmap = image
                if (bitmap != null) {
                    Image(
                            bitmap = bitmap,
                            contentDescription = picture.caption.ifBlank { tr("Picture") },
                            contentScale = ContentScale.Fit,
                            modifier = Modifier.fillMaxSize().padding(8.dp)
                    )
                }
            }
            if (picture.caption.isNotBlank()) {
                Text(
                        picture.caption,
                        color = theme.muted,
                        fontSize = 10.sp,
                        fontStyle = if (theme.manuscript) FontStyle.Italic else null,
                        textAlign = TextAlign.Center,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis
                )
            }
        }
    }
}

/** The pictures one message carried, one under another, centered under its row. */
@Composable
internal fun PictureStrip(pictures: List<Picture>, theme: AppTheme) {
    if (pictures.isEmpty()) return
    Column(Modifier.fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(10.dp)) {
        for (picture in pictures) PictureFrame(picture, theme)
    }
}

/** A file the model hands back: a prominent inline card that stays where it was presented. */
@Composable
internal fun DownloadButtonRow(
        fileName: String,
        theme: AppTheme,
        number: Int? = null,
        highlight: Boolean = false,
        onClick: () -> Unit,
        onShare: () -> Unit
) {
    val shape =
            RoundedCornerShape(
                    when {
                        theme.manuscript -> 2.dp
                        theme.playful -> 14.dp
                        else -> 10.dp
                    }
            )
    val pulse = remember { Animatable(0f) }
    LaunchedEffect(highlight) {
        if (highlight) {
            pulse.snapTo(1f)
            pulse.animateTo(0f, tween(durationMillis = 2400))
        } else {
            pulse.snapTo(0f)
        }
    }
    val glow = pulse.value
    val border = theme.accent.copy(alpha = 0.45f + 0.55f * glow)
    val fill = theme.accent.copy(alpha = 0.06f + 0.12f * glow)
    Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            Text(
                    tr("Presented file"),
                    color = theme.accent,
                    fontFamily =
                            when {
                                theme.manuscript -> theme.displayFamily
                                theme.playful -> theme.playfulFamily
                                else -> null
                            },
                    fontSize = 11.sp,
                    fontWeight = FontWeight.SemiBold,
                    letterSpacing = if (theme.manuscript) 1.sp else 0.sp
            )
            if (number != null) {
                Spacer(Modifier.width(8.dp))
                MarginMark(number, null, theme)
            }
        }
        Row(
                Modifier.fillMaxWidth()
                        .clip(shape)
                        .background(fill)
                        .border(1.dp + 1.dp * glow, border, shape)
                        .clickable(onClick = onClick)
                        .padding(horizontal = 12.dp, vertical = 10.dp),
                verticalAlignment = Alignment.CenterVertically
        ) {
            Box(
                    Modifier.size(38.dp)
                            .clip(CircleShape)
                            .background(theme.accent.copy(alpha = 0.16f)),
                    contentAlignment = Alignment.Center
            ) {
                Icon(
                        Icons.AutoMirrored.Filled.InsertDriveFile,
                        contentDescription = null,
                        tint = theme.accent,
                        modifier = Modifier.size(20.dp)
                )
            }
            Spacer(Modifier.width(10.dp))
            Text(
                    fileName,
                    color = theme.ink,
                    fontFamily = if (theme.playful) theme.playfulFamily else null,
                    fontSize = 14.sp,
                    fontWeight = FontWeight.SemiBold,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.weight(1f)
            )
            Spacer(Modifier.width(6.dp))
            Box(
                    Modifier.size(34.dp)
                            .clip(RoundedCornerShape(8.dp))
                            .clickable(onClick = onShare),
                    contentAlignment = Alignment.Center
            ) { Icon(Icons.Default.Share, contentDescription = tr("Share"), tint = theme.accent) }
            Spacer(Modifier.width(4.dp))
            Row(
                    Modifier.clip(RoundedCornerShape(if (theme.manuscript) 2.dp else 9.dp))
                            .background(theme.accent)
                            .clickable(onClick = onClick)
                            .padding(horizontal = 10.dp, vertical = 7.dp),
                    verticalAlignment = Alignment.CenterVertically
            ) {
                Icon(
                        Icons.Default.Download,
                        contentDescription = null,
                        tint = theme.accentInk,
                        modifier = Modifier.size(16.dp)
                )
                Spacer(Modifier.width(4.dp))
                Text(
                        tr("Save"),
                        color = theme.accentInk,
                        fontSize = 12.sp,
                        fontWeight = FontWeight.SemiBold
                )
            }
        }
    }
}

/** A tool result collapsed to one transcript row: its exit status, or its first line. */
internal fun toolResultSummary(text: String): String {
    val exit = Regex("\\[exit status: ([^\\]]+)]").find(text)?.groupValues?.getOrNull(1)
    if (exit != null) return tr("exit %s", exit)
    if (text.contains("[timed out after")) return tr("timed out")
    val first = text.lineSequence().firstOrNull { it.isNotBlank() }?.trim().orEmpty()
    return first.ifBlank { tr("no output") }
}

/** A compaction summary as it streams in. */
@Composable
internal fun CompactionMessageView(text: String, theme: AppTheme) {
    Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
        Text(
                if (theme.manuscript) tr("\u2766  COMPACTING  \u2766") else tr("Compacting"),
                color = theme.accent.copy(alpha = 0.9f),
                fontSize = 11.sp,
                fontWeight = FontWeight.SemiBold
        )
        MarkdownText(
                text = text,
                theme = theme,
                color = theme.bodyInk,
                fontSize = 13.sp,
                lineHeight = 20.sp,
                italicColor = theme.italicInk,
                fontFamily = chatFontFamily(),
                fontStyle = if (chatFontItalic()) FontStyle.Italic else null,
                modifier = Modifier.fillMaxWidth()
        )
    }
}

/** The prompt the user just sent, shown while its reply streams in. */
@Composable
internal fun LivePromptBlock(text: String, chat: Chat, theme: AppTheme) {
    Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
        if (theme.manuscript) RubricLabel(localizedPromptName(chat), theme)
        else if (theme.playful)
                PlayfulLabel(
                        localizedPromptName(chat),
                        theme,
                        isUser = true,
                        Modifier.align(Alignment.End)
                )
        else
                Text(
                        localizedPromptName(chat),
                        color = theme.muted,
                        fontSize = 11.sp,
                        modifier = Modifier.align(Alignment.End)
                )
        LivePromptView(text, theme)
    }
}

@Composable
internal fun LivePromptView(text: String, theme: AppTheme) {
    val bubbleShape =
            if (theme.manuscript) RoundedCornerShape(0.dp)
            else RoundedCornerShape(16.dp, 16.dp, 4.dp, 16.dp)
    MarkdownText(
            text = text,
            theme = theme,
            color = theme.promptInk,
            fontSize = 14.sp,
            lineHeight = if (theme.manuscript) 24.sp else 21.sp,
            italicColor = theme.italicInk,
            fontFamily = chatFontFamily(),
            fontStyle = if (theme.manuscript || chatFontItalic()) FontStyle.Italic else null,
            modifier =
                    Modifier.fillMaxWidth()
                            .clip(bubbleShape)
                            .background(
                                    if (theme.manuscript) Color.Transparent
                                    else theme.accent.copy(alpha = 0.18f)
                            )
                            .padding(if (theme.manuscript) 0.dp else 13.dp)
    )
}

/** The assistant's reply as it streams in, with the chat's answer label above it. */
@Composable
internal fun LiveAnswerView(text: String, chat: Chat, theme: AppTheme) {
    // Only the Sakura series bubbles assistant replies; common and medieval pages run full-width.
    val bubble = theme.playful
    val bubbleShape =
            if (bubble) RoundedCornerShape(6.dp, 18.dp, 18.dp, 18.dp) else RoundedCornerShape(0.dp)
    Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
        if (theme.manuscript)
                RubricLabel(localizedAnswerName(chat, theme.manuscript, theme.playful), theme)
        else if (theme.playful)
                PlayfulLabel(
                        localizedAnswerName(chat, theme.manuscript, theme.playful),
                        theme,
                        isUser = false
                )
        else
                Text(
                        localizedAnswerName(chat, theme.manuscript, theme.playful),
                        color = theme.accent,
                        fontSize = 11.sp,
                        fontWeight = FontWeight.SemiBold
                )
        MarkdownText(
                text = text,
                theme = theme,
                color = theme.bodyInk,
                fontSize = if (theme.manuscript) 15.sp else 14.sp,
                lineHeight = if (theme.manuscript) 26.sp else 22.sp,
                italicColor = theme.italicInk,
                fontFamily = chatFontFamily(),
                fontStyle = if (chatFontItalic()) FontStyle.Italic else null,
                modifier =
                        Modifier.fillMaxWidth()
                                .clip(bubbleShape)
                                .background(if (bubble) theme.surface else Color.Transparent)
                                .then(
                                        if (bubble)
                                                Modifier.border(
                                                        1.dp,
                                                        theme.line.copy(alpha = 0.9f),
                                                        bubbleShape
                                                )
                                        else Modifier
                                )
                                .padding(if (bubble) 14.dp else 0.dp)
        )
    }
}

/** Long-press actions shared by reasoning and tool rows. */
@OptIn(ExperimentalFoundationApi::class)
@Composable
internal fun MessageActions(
        text: String,
        theme: AppTheme,
        canEdit: Boolean,
        onEdit: () -> Unit,
        onDelete: () -> Unit,
        onScrollToPreviousPrompt: (() -> Unit)? = null,
        content: @Composable () -> Unit
) {
    val clipboard = LocalClipboardManager.current
    var menuExpanded by remember { mutableStateOf(false) }
    Box(
            Modifier.fillMaxWidth()
                    .combinedClickable(onClick = {}, onLongClick = { menuExpanded = true })
    ) {
        content()
        ScaledDropdownMenu(expanded = menuExpanded, onDismissRequest = { menuExpanded = false }) {
            DropdownMenuItem(
                    text = {
                        Text(tr("Edit message"), color = if (canEdit) theme.ink else theme.muted)
                    },
                    enabled = canEdit,
                    onClick = {
                        menuExpanded = false
                        onEdit()
                    }
            )
            DropdownMenuItem(
                    text = { Text(tr("Copy")) },
                    onClick = {
                        menuExpanded = false
                        clipboard.setText(AnnotatedString(text))
                    }
            )
            if (onScrollToPreviousPrompt != null) {
                DropdownMenuItem(
                        text = { Text(tr("Scroll to previous prompt")) },
                        onClick = {
                            menuExpanded = false
                            onScrollToPreviousPrompt()
                        }
                )
            }
            DropdownMenuItem(
                    text = { Text(tr("Delete message"), color = theme.danger) },
                    onClick = {
                        menuExpanded = false
                        onDelete()
                    }
            )
        }
    }
}

@OptIn(ExperimentalFoundationApi::class)
@Composable
internal fun TurnView(
        turn: Turn,
        theme: AppTheme,
        number: Int,
        foldedInto: Int?,
        dimmed: Boolean,
        onDeleteRequest: () -> Unit,
        onBranchRequest: () -> Unit,
        onEditPrompt: () -> Unit,
        onEditAnswer: () -> Unit,
        onFormatPrompt: (String) -> Unit,
        onFormatAnswer: (String) -> Unit,
        canEdit: Boolean,
        promptLabel: String = tr("You"),
        answerLabel: String = tr("Assistant"),
        onScrollToPreviousPrompt: (() -> Unit)? = null,
        pictures: List<Picture> = emptyList(),
        onReadOut: (() -> Unit)? = null,
        reading: Boolean = false
) {
    // One row is one message: a user line renders as the prompt, an assistant line as the reply.
    val isUser = turn.kind == 1L
    val label = if (isUser) promptLabel else answerLabel
    val clipboard = LocalClipboardManager.current
    var menuExpanded by remember { mutableStateOf(false) }
    var formatExpanded by remember { mutableStateOf(false) }
    val manuscript = theme.manuscript
    val textColor =
            when {
                isUser && dimmed -> theme.muted.copy(alpha = 0.62f)
                isUser -> theme.promptInk
                dimmed -> theme.muted.copy(alpha = 0.72f)
                else -> theme.bodyInk
            }
    val italicColor = if (dimmed) theme.muted.copy(alpha = 0.5f) else theme.italicInk
    // User prompts stay bubbled in common and Sakura; assistant replies only bubble on Sakura.
    val bubble = !manuscript && (isUser || theme.playful)
    val bubbleShape =
            when {
                !bubble -> RoundedCornerShape(0.dp)
                theme.playful && isUser -> RoundedCornerShape(18.dp, 18.dp, 6.dp, 18.dp)
                theme.playful -> RoundedCornerShape(6.dp, 18.dp, 18.dp, 18.dp)
                else -> RoundedCornerShape(16.dp, 16.dp, 4.dp, 16.dp)
            }
    Column(verticalArrangement = Arrangement.spacedBy(if (manuscript) 5.dp else 6.dp)) {
        if (manuscript) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                Box(Modifier.weight(1f)) { RubricLabel(label, theme) }
                MarginMark(
                        number,
                        foldedInto,
                        theme,
                        Modifier.padding(start = 8.dp),
                        folded = dimmed
                )
            }
        } else {
            Row(
                    Modifier.fillMaxWidth(),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = if (isUser) Arrangement.End else Arrangement.Start
            ) {
                MarginMark(number, foldedInto, theme, Modifier.padding(end = 6.dp), folded = dimmed)
                if (theme.playful) {
                    PlayfulLabel(label, theme, isUser)
                } else {
                    Text(
                            label,
                            color = if (isUser) theme.muted else theme.accent,
                            fontSize = 11.sp,
                            fontWeight = if (isUser) FontWeight.Normal else FontWeight.SemiBold
                    )
                }
            }
        }
        Box(
                Modifier.fillMaxWidth(),
                contentAlignment =
                        if (manuscript || !isUser) Alignment.CenterStart else Alignment.CenterEnd
        ) {
            Box {
                MarkdownText(
                        text = turn.text,
                        theme = theme,
                        color = textColor,
                        fontSize = if (manuscript) (if (isUser) 14.sp else 15.sp) else 14.sp,
                        lineHeight =
                                if (manuscript) (if (isUser) 24.sp else 26.sp)
                                else (if (isUser) 21.sp else 22.sp),
                        italicColor = italicColor,
                        fontFamily = chatFontFamily(),
                        fontStyle =
                                if ((manuscript && isUser) || chatFontItalic()) FontStyle.Italic
                                else null,
                        applyDropCap = !isUser && manuscript,
                        modifier =
                                (if (!bubble) Modifier.fillMaxWidth()
                                        else Modifier.widthIn(max = 300.dp))
                                        .clip(bubbleShape)
                                        .background(
                                                if (!bubble) Color.Transparent
                                                else if (isUser)
                                                        theme.accent.copy(
                                                                alpha = if (dimmed) 0.10f else 0.18f
                                                        )
                                                else if (dimmed) theme.surface.copy(alpha = 0.6f)
                                                else theme.surface
                                        )
                                        .then(
                                                if (bubble && theme.playful)
                                                        Modifier.border(
                                                                1.dp,
                                                                if (isUser)
                                                                        theme.accent.copy(
                                                                                alpha = 0.35f
                                                                        )
                                                                else theme.line.copy(alpha = 0.9f),
                                                                bubbleShape
                                                        )
                                                else Modifier
                                        )
                                        .combinedClickable(
                                                onClick = {},
                                                onLongClick = { menuExpanded = true }
                                        )
                                        .padding(
                                                if (!bubble) 0.dp else if (isUser) 13.dp else 14.dp
                                        )
                )
                ScaledDropdownMenu(expanded = menuExpanded, onDismissRequest = { menuExpanded = false }) {
                    DropdownMenuItem(
                            text = {
                                Text(
                                        tr("Edit message"),
                                        color = if (canEdit) theme.ink else theme.muted
                                )
                            },
                            enabled = canEdit,
                            onClick = {
                                menuExpanded = false
                                if (isUser) onEditPrompt() else onEditAnswer()
                            }
                    )
                    DropdownMenuItem(
                            text = { Text(tr("Format message")) },
                            onClick = {
                                menuExpanded = false
                                formatExpanded = true
                            }
                    )
                    DropdownMenuItem(
                            text = { Text(tr("Copy")) },
                            onClick = {
                                menuExpanded = false
                                clipboard.setText(AnnotatedString(turn.text))
                            }
                    )
                    if (onReadOut != null) {
                        DropdownMenuItem(
                                text = {
                                    Text(
                                            if (reading) tr("Stop reading")
                                            else tr("Read out")
                                    )
                                },
                                onClick = {
                                    menuExpanded = false
                                    onReadOut()
                                }
                        )
                    }
                    if (!isUser && onScrollToPreviousPrompt != null) {
                        DropdownMenuItem(
                                text = { Text(tr("Scroll to previous prompt")) },
                                onClick = {
                                    menuExpanded = false
                                    onScrollToPreviousPrompt()
                                }
                        )
                    }
                    DropdownMenuItem(
                            text = { Text(tr("Branch from here")) },
                            onClick = {
                                menuExpanded = false
                                onBranchRequest()
                            }
                    )
                    DropdownMenuItem(
                            text = { Text(tr("Delete message"), color = theme.danger) },
                            onClick = {
                                menuExpanded = false
                                onDeleteRequest()
                            }
                    )
                }
                ScaledDropdownMenu(
                        expanded = formatExpanded,
                        onDismissRequest = { formatExpanded = false }
                ) {
                    DropdownMenuItem(
                            text = { Text(tr("Italicize text outside quotes")) },
                            onClick = {
                                formatExpanded = false
                                val formatted = italicizeOutsideQuotes(turn.text)
                                if (isUser) onFormatPrompt(formatted) else onFormatAnswer(formatted)
                            }
                    )
                    DropdownMenuItem(
                            text = { Text(tr("Remove quotes")) },
                            onClick = {
                                formatExpanded = false
                                val formatted = removeQuotes(turn.text)
                                if (isUser) onFormatPrompt(formatted) else onFormatAnswer(formatted)
                            }
                    )
                }
            }
        }
        PictureStrip(pictures, theme)
    }
}

@OptIn(ExperimentalFoundationApi::class)
@Composable
internal fun MessageWithDelete(
        text: String,
        theme: AppTheme,
        onDeleteRequest: () -> Unit,
        onEditRequest: () -> Unit,
        onFormatRequest: (String) -> Unit
) {
    val clipboard = LocalClipboardManager.current
    var menuExpanded by remember { mutableStateOf(false) }
    var formatExpanded by remember { mutableStateOf(false) }
    val manuscript = theme.manuscript
    val bubbleShape =
            if (manuscript) RoundedCornerShape(0.dp)
            else if (theme.playful) RoundedCornerShape(18.dp, 18.dp, 6.dp, 18.dp)
            else RoundedCornerShape(16.dp, 16.dp, 4.dp, 16.dp)
    Box(
            Modifier.fillMaxWidth(),
            contentAlignment = if (manuscript) Alignment.CenterStart else Alignment.CenterEnd
    ) {
        Box {
            MarkdownText(
                    text = text,
                    theme = theme,
                    color = theme.promptInk,
                    fontSize = 14.sp,
                    lineHeight = if (manuscript) 24.sp else 21.sp,
                    italicColor = theme.italicInk,
                    fontFamily = chatFontFamily(),
                    fontStyle = if (manuscript || chatFontItalic()) FontStyle.Italic else null,
                    modifier =
                            (if (manuscript) Modifier.fillMaxWidth()
                                    else Modifier.widthIn(max = 300.dp))
                                    .clip(bubbleShape)
                                    .background(
                                            if (manuscript) Color.Transparent
                                            else theme.accent.copy(alpha = 0.18f)
                                    )
                                    .then(
                                            if (theme.playful)
                                                    Modifier.border(
                                                            1.dp,
                                                            theme.accent.copy(alpha = 0.35f),
                                                            bubbleShape
                                                    )
                                            else Modifier
                                    )
                                    .combinedClickable(
                                            onClick = {},
                                            onLongClick = { menuExpanded = true }
                                    )
                                    .padding(if (manuscript) 0.dp else 13.dp)
            )
            ScaledDropdownMenu(expanded = menuExpanded, onDismissRequest = { menuExpanded = false }) {
                DropdownMenuItem(
                        text = { Text(tr("Edit message")) },
                        onClick = {
                            menuExpanded = false
                            onEditRequest()
                        }
                )
                DropdownMenuItem(
                        text = { Text(tr("Format message")) },
                        onClick = {
                            menuExpanded = false
                            formatExpanded = true
                        }
                )
                DropdownMenuItem(
                        text = { Text(tr("Copy")) },
                        onClick = {
                            menuExpanded = false
                            clipboard.setText(AnnotatedString(text))
                        }
                )
                DropdownMenuItem(
                        text = { Text(tr("Delete message"), color = theme.danger) },
                        onClick = {
                            menuExpanded = false
                            onDeleteRequest()
                        }
                )
            }
            ScaledDropdownMenu(expanded = formatExpanded, onDismissRequest = { formatExpanded = false }) {
                DropdownMenuItem(
                        text = { Text(tr("Italicize text outside quotes")) },
                        onClick = {
                            formatExpanded = false
                            onFormatRequest(italicizeOutsideQuotes(text))
                        }
                )
                DropdownMenuItem(
                        text = { Text(tr("Remove quotes")) },
                        onClick = {
                            formatExpanded = false
                            onFormatRequest(removeQuotes(text))
                        }
                )
            }
        }
    }
}

@Composable
internal fun ColumnScope.ChatPage(
        current: Chat?,
        theme: AppTheme,
        chatListState: LazyListState,
        prompt: String,
        onPromptChange: (String) -> Unit,
        busy: Boolean,
        steerPending: Boolean,
        compacting: Boolean,
        error: String?,
        livePrompt: String,
        liveRows: List<LiveRow>,
        onMissing: () -> Unit,
        onSend: (Chat) -> Unit,
        onCancel: () -> Unit,
        onSteer: () -> Unit,
        onCancelSteer: () -> Unit,
        onBranch: (Chat, Int) -> Unit,
        onEdit: (EditTarget) -> Unit,
        onDelete: (DeleteTarget) -> Unit,
        onInspect: () -> Unit,
        onSetTurnText: (Int, String) -> Unit,
        onSetPendingPrompt: (String) -> Unit,
        onPickFile: () -> Unit,
        onDownloadFile: (String) -> Unit,
        onShareFile: (String) -> Unit,
        pictures: List<Picture> = emptyList(),
        attachmentCount: Int = 0,
        onReadOut: (Turn) -> Unit,
        speakingTurnId: Long? = null
) {
    val baseDensity = LocalDensity.current
    val scope = rememberCoroutineScope()
    val ui = uiScale()
    val target = chatScale()
    val picturesByMessage = remember(pictures) { pictures.groupBy { it.messageId } }
    CompositionLocalProvider(
            LocalDensity provides Density(baseDensity.density, baseDensity.fontScale / ui * target)
    ) {
        val chat = current
        if (chat == null) {
            onMissing()
        } else {
            val hasLiveContent =
                    liveRows.any { row ->
                        when (row) {
                            is LiveRow.Prompt -> row.text.isNotBlank()
                            is LiveRow.Reasoning -> row.text.isNotBlank()
                            is LiveRow.Text -> row.text.isNotBlank()
                            is LiveRow.Compaction -> row.text.isNotBlank()
                            is LiveRow.Tool -> row.name != PRESENT_FILE_TOOL || row.isResult
                        }
                    }
            if (chat.turns.isEmpty() && chat.pendingPrompt.isBlank() && !busy) {
                Box(
                        Modifier.weight(1f).fillMaxWidth().padding(24.dp),
                        contentAlignment = Alignment.Center
                ) {
                    Column(
                            horizontalAlignment = Alignment.CenterHorizontally,
                            verticalArrangement = Arrangement.spacedBy(6.dp)
                    ) {
                        if (theme.playful) {
                            Text(
                                    "\u2740",
                                    color = theme.accent.copy(alpha = 0.55f),
                                    fontFamily = theme.playfulFamily,
                                    fontSize = 34.sp
                            )
                        }
                        Text(
                                if (theme.playful) tr("A little page, all yours.")
                                else tr("Start a conversation."),
                                color = theme.ink,
                                fontFamily = if (theme.playful) theme.playfulFamily else null,
                                fontSize = 16.sp,
                                fontWeight = FontWeight.SemiBold
                        )
                        Text(
                                if (theme.playful)
                                        tr("Set a soft scene, then write the first line.")
                                else tr("Set the scene, then write the first line."),
                                color = theme.muted,
                                fontFamily = if (theme.playful) theme.playfulFamily else null,
                                fontSize = 13.sp
                        )
                    }
                }
            } else {
                LazyColumn(
                        state = chatListState,
                        modifier =
                                Modifier.weight(1f)
                                        .fillMaxWidth()
                                        .padding(horizontal = 16.dp)
                                        .fadeEdges(top = 22.dp, bottom = 22.dp),
                        contentPadding = PaddingValues(vertical = 4.dp),
                        verticalArrangement = Arrangement.spacedBy(16.dp)
                ) {
                    itemsIndexed(chat.turns, key = { _, turn -> "turn-${chat.id}-${turn.id}" }) {
                            turnIndex,
                            turn ->
                        val nextTurn = chat.turns.getOrNull(turnIndex + 1)
                        val turnPictures = picturesByMessage[turn.id].orEmpty()
                        // No fleuron sits between two adjacent tool call / tool result rows.
                        val bothToolRows =
                                (turn.kind == 4L || turn.kind == 5L) &&
                                        (nextTurn?.kind == 4L || nextTurn?.kind == 5L)
                        val ornament = !bothToolRows && turnIndex < chat.turns.lastIndex
                        val previousPromptIndex =
                                if (turn.kind == 1L) null
                                else
                                        (turnIndex - 1 downTo 0).firstOrNull {
                                            chat.turns[it].kind == 1L
                                        }
                        val scrollToPreviousPrompt: (() -> Unit)? =
                                previousPromptIndex?.let { index ->
                                    {
                                        scope.launch { chatListState.animateScrollToItem(index) }
                                        Unit
                                    }
                                }
                        if (turn.kind == 4L && turn.toolName == PRESENT_FILE_TOOL) {
                            return@itemsIndexed
                        }
                        if (turn.kind == 5L && turn.toolName == PRESENT_FILE_TOOL) {
                            val path = turn.text.trim()
                            if (path.startsWith("Error:")) {
                                MessageActions(
                                        text = turn.text,
                                        theme = theme,
                                        canEdit = !busy,
                                        onEdit = {
                                            if (!busy) {
                                                onEdit(
                                                        EditTarget(
                                                                chat.id,
                                                                turnIndex,
                                                                tr("Edit message"),
                                                                turn.text
                                                        )
                                                )
                                            }
                                        },
                                        onDelete = {
                                            if (!busy) onDelete(DeleteTarget(chat.id, turnIndex))
                                        },
                                        onScrollToPreviousPrompt = scrollToPreviousPrompt
                                ) {
                                    ToolMessageView(
                                            tr("Tool result \u00b7 %s", turn.toolName.orEmpty()),
                                            toolResultSummary(turn.text),
                                            theme,
                                            number = turn.id.toInt(),
                                            singleLine = true,
                                            pictures = turnPictures
                                    )
                                }
                            } else {
                                DownloadButtonRow(
                                        fileName = path,
                                        theme = theme,
                                        number = turn.id.toInt(),
                                        onClick = { onDownloadFile(path) },
                                        onShare = { onShareFile(path) }
                                )
                            }
                            if (ornament && theme.manuscript) Fleuron(theme)
                            else if (ornament && theme.playful) PetalFleuron(theme)
                            return@itemsIndexed
                        }
                        // A summary is a message too; it just renders as a folded ledger entry.
                        if (turn.kind == 6L) {
                            SummaryMessageView(
                                    turn,
                                    theme,
                                    number = turn.id.toInt(),
                                    onEdit = {
                                        if (!busy) {
                                            onEdit(
                                                    EditTarget(
                                                            chat.id,
                                                            turnIndex,
                                                            tr("Edit assistant message"),
                                                            turn.text
                                                    )
                                            )
                                        }
                                    },
                                    canEdit = !busy
                            )
                            if (ornament && theme.manuscript) Fleuron(theme)
                            else if (ornament && theme.playful) PetalFleuron(theme)
                            return@itemsIndexed
                        }
                        if (turn.kind == 3L) {
                            MessageActions(
                                    text = turn.text,
                                    theme = theme,
                                    canEdit = !busy,
                                    onEdit = {
                                        if (!busy) {
                                            onEdit(
                                                    EditTarget(
                                                            chat.id,
                                                            turnIndex,
                                                            tr("Edit message"),
                                                            turn.text
                                                    )
                                            )
                                        }
                                    },
                                    onDelete = {
                                        if (!busy) onDelete(DeleteTarget(chat.id, turnIndex))
                                    },
                                    onScrollToPreviousPrompt = scrollToPreviousPrompt
                            ) {
                                ReasoningMessageView(
                                        turn.text,
                                        theme,
                                        number = turn.id.toInt()
                                        // Avoid make the reasoning message single line.
                                        // Because even some major models like `deepseek-flash` may
                                        // incorrectly output final messages in reasoning block.
                                        )
                            }
                            if (ornament && theme.manuscript) Fleuron(theme)
                            else if (ornament && theme.playful) PetalFleuron(theme)
                            return@itemsIndexed
                        }
                        if (turn.kind == 4L) {
                            MessageActions(
                                    text = turn.text,
                                    theme = theme,
                                    canEdit = !busy,
                                    onEdit = {
                                        if (!busy) {
                                            onEdit(
                                                    EditTarget(
                                                            chat.id,
                                                            turnIndex,
                                                            tr("Edit message"),
                                                            turn.text
                                                    )
                                            )
                                        }
                                    },
                                    onDelete = {
                                        if (!busy) onDelete(DeleteTarget(chat.id, turnIndex))
                                    },
                                    onScrollToPreviousPrompt = scrollToPreviousPrompt
                            ) {
                                ToolMessageView(
                                        tr("Tool call \u00b7 %s", turn.toolName.orEmpty()),
                                        turn.text,
                                        theme,
                                        number = turn.id.toInt(),
                                        singleLine = true
                                )
                            }
                            if (ornament && theme.manuscript) Fleuron(theme)
                            else if (ornament && theme.playful) PetalFleuron(theme)
                            return@itemsIndexed
                        }
                        if (turn.kind == 5L) {
                            MessageActions(
                                    text = turn.text,
                                    theme = theme,
                                    canEdit = !busy,
                                    onEdit = {
                                        if (!busy) {
                                            onEdit(
                                                    EditTarget(
                                                            chat.id,
                                                            turnIndex,
                                                            tr("Edit message"),
                                                            turn.text
                                                    )
                                            )
                                        }
                                    },
                                    onDelete = {
                                        if (!busy) onDelete(DeleteTarget(chat.id, turnIndex))
                                    },
                                    onScrollToPreviousPrompt = scrollToPreviousPrompt
                            ) {
                                ToolMessageView(
                                        tr("Tool result \u00b7 %s", turn.toolName.orEmpty()),
                                        toolResultSummary(turn.text),
                                        theme,
                                        number = turn.id.toInt(),
                                        singleLine = true,
                                        pictures = turnPictures
                                )
                            }
                            if (ornament && theme.manuscript) Fleuron(theme)
                            else if (ornament && theme.playful) PetalFleuron(theme)
                            return@itemsIndexed
                        }
                        TurnView(
                                turn,
                                theme,
                                number = turn.id.toInt(),
                                foldedInto = turn.foldedInto?.toInt(),
                                // Folded messages are the ones already absorbed into a summary;
                                // they stay
                                // on the page but dimmed, so the transcript still reads as one
                                // story.
                                dimmed = turn.foldedInto != null,
                                onDeleteRequest = {
                                    if (!busy) onDelete(DeleteTarget(chat.id, turnIndex))
                                },
                                onBranchRequest = { if (!busy) onBranch(chat, turnIndex) },
                                onEditPrompt = {
                                    if (!busy) {
                                        onEdit(
                                                EditTarget(
                                                        chat.id,
                                                        turnIndex,
                                                        tr("Edit user message"),
                                                        turn.text
                                                )
                                        )
                                    }
                                },
                                onEditAnswer = {
                                    if (!busy) {
                                        onEdit(
                                                EditTarget(
                                                        chat.id,
                                                        turnIndex,
                                                        tr("Edit assistant message"),
                                                        turn.text
                                                )
                                        )
                                    }
                                },
                                onFormatPrompt = { formatted ->
                                    onSetTurnText(turnIndex, formatted)
                                },
                                onFormatAnswer = { formatted ->
                                    onSetTurnText(turnIndex, formatted)
                                },
                                canEdit = !busy,
                                promptLabel = localizedPromptName(chat),
                                answerLabel =
                                        localizedAnswerName(chat, theme.manuscript, theme.playful),
                                onScrollToPreviousPrompt = scrollToPreviousPrompt,
                                pictures = turnPictures,
                                // Only the answer is read out; prompts, reasoning, tools and
                                // summaries have nothing a voice should follow.
                                onReadOut = if (turn.kind == 2L) ({ onReadOut(turn) }) else null,
                                reading = speakingTurnId == turn.id
                        )
                        if (ornament && theme.manuscript) Fleuron(theme)
                        else if (ornament && theme.playful) PetalFleuron(theme)
                    }

                    if (livePrompt.isNotBlank()) {
                        item(key = "live-prompt-${chat.id}") {
                            LivePromptBlock(livePrompt, chat, theme)
                        }
                    }
                    for ((index, row) in liveRows.withIndex()) {
                        if (row is LiveRow.Reasoning && row.text.isBlank()) continue
                        if (row is LiveRow.Text && row.text.isBlank()) continue
                        if (row is LiveRow.Compaction && row.text.isBlank()) continue
                        if (row is LiveRow.Tool && row.name == PRESENT_FILE_TOOL && !row.isResult)
                                continue
                        item(key = "live-row-${chat.id}-$index") {
                            when (row) {
                                is LiveRow.Prompt -> LivePromptBlock(row.text, chat, theme)
                                is LiveRow.Reasoning ->
                                        ReasoningMessageView(row.text, theme, streaming = true)
                                is LiveRow.Text -> LiveAnswerView(row.text, chat, theme)
                                is LiveRow.Compaction -> CompactionMessageView(row.text, theme)
                                is LiveRow.Tool -> {
                                    if (row.name == PRESENT_FILE_TOOL && row.isResult) {
                                        val path = row.text.trim()
                                        if (path.startsWith("Error:")) {
                                            ToolMessageView(
                                                    tr("Tool result \u00b7 %s", row.name),
                                                    toolResultSummary(row.text),
                                                    theme,
                                                    singleLine = true,
                                                    pictures = row.pictures
                                            )
                                        } else {
                                            DownloadButtonRow(
                                                    fileName = path,
                                                    theme = theme,
                                                    highlight = true,
                                                    onClick = { onDownloadFile(path) },
                                                    onShare = { onShareFile(path) }
                                            )
                                        }
                                    } else {
                                        val isResult = row.isResult
                                        ToolMessageView(
                                                if (isResult) tr("Tool result \u00b7 %s", row.name)
                                                else tr("Tool call \u00b7 %s", row.name),
                                                if (isResult) toolResultSummary(row.text)
                                                else row.text,
                                                theme,
                                                // Only the reasoning block actively receiving
                                                // deltas (streaming = true)
                                                // stays expanded.
                                                singleLine = true,
                                                // A result's pictures arrive with the result, so
                                                // they show while the turn still streams.
                                                pictures =
                                                        if (isResult) row.pictures else emptyList()
                                        )
                                    }
                                }
                            }
                        }
                    }
                    if (chat.pendingPrompt.isNotBlank()) {
                        item(key = "pending-${chat.id}") {
                            Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
                                if (theme.manuscript) RubricLabel(localizedPromptName(chat), theme)
                                else if (theme.playful)
                                        PlayfulLabel(
                                                localizedPromptName(chat),
                                                theme,
                                                isUser = true,
                                                Modifier.align(Alignment.End)
                                        )
                                else
                                        Text(
                                                localizedPromptName(chat),
                                                color = theme.muted,
                                                fontSize = 11.sp,
                                                modifier = Modifier.align(Alignment.End)
                                        )
                                MessageWithDelete(
                                        chat.pendingPrompt,
                                        theme,
                                        onDeleteRequest = {
                                            if (!busy) onDelete(DeleteTarget(chat.id, null))
                                        },
                                        onEditRequest = {
                                            if (!busy) {
                                                onEdit(
                                                        EditTarget(
                                                                chat.id,
                                                                null,
                                                                tr("Edit user message"),
                                                                chat.pendingPrompt
                                                        )
                                                )
                                            }
                                        },
                                        onFormatRequest = { formatted ->
                                            onSetPendingPrompt(formatted)
                                        }
                                )
                            }
                        }
                    }
                }
            }
            error?.let {
                Text(
                        it,
                        color = theme.danger,
                        fontSize = 12.sp,
                        modifier = Modifier.padding(horizontal = 16.dp, vertical = 4.dp)
                )
            }
            if (compacting && liveRows.none { it is LiveRow.Compaction }) {
                Text(
                        tr("Compacting older messages…"),
                        color = theme.muted,
                        fontSize = 11.sp,
                        modifier = Modifier.padding(horizontal = 16.dp, vertical = 4.dp)
                )
            } else if (busy && !hasLiveContent) {
                Text(
                        tr("Thinking…"),
                        color = theme.muted,
                        fontSize = 11.sp,
                        modifier = Modifier.padding(horizontal = 16.dp, vertical = 4.dp)
                )
            }
            val composerShape = RoundedCornerShape(topStart = 24.dp, topEnd = 24.dp)
            Column(
                    Modifier.fillMaxWidth()
                            .then(
                                    if (theme.manuscript) Modifier
                                    else if (theme.playful)
                                            Modifier.clip(composerShape)
                                                    .background(theme.surface)
                                                    .border(
                                                            1.dp,
                                                            theme.line.copy(alpha = 0.8f),
                                                            composerShape
                                                    )
                                    else Modifier.background(theme.surface)
                            )
                            .padding(
                                    horizontal = if (theme.manuscript) 16.dp else 12.dp,
                                    vertical = 10.dp
                            )
            ) {
                // An attachment alone is a complete prompt: the paths carry everything the model needs.
                val hasDraft = prompt.isNotBlank() || attachmentCount > 0
                if (theme.manuscript) OrnamentRule(theme, Modifier.padding(bottom = 8.dp))
                else if (theme.playful) BlossomRule(theme, Modifier.padding(bottom = 8.dp))
                Row(verticalAlignment = Alignment.Bottom) {
                    IconButton(onClick = onPickFile, enabled = !busy) {
                        Box {
                            Icon(
                                    Icons.Default.AttachFile,
                                    contentDescription = tr("Attachments"),
                                    tint =
                                            if (busy) theme.muted.copy(alpha = 0.5f)
                                            else theme.accent
                            )
                            if (attachmentCount > 0) {
                                Box(
                                        Modifier.align(Alignment.TopEnd)
                                                .offset(x = 7.dp, y = (-7).dp)
                                                .size(15.dp)
                                                .clip(CircleShape)
                                                .background(theme.accent),
                                        contentAlignment = Alignment.Center
                                ) {
                                    Text(
                                            if (attachmentCount > 9) "9+"
                                            else "$attachmentCount",
                                            color = theme.accentInk,
                                            fontSize = 8.sp,
                                            fontWeight = FontWeight.Bold,
                                            maxLines = 1
                                    )
                                }
                            }
                        }
                    }
                    if (theme.manuscript) {
                        UnderlineField(
                                value = prompt,
                                onValueChange = onPromptChange,
                                hint = tr("Write your part…"),
                                theme = theme,
                                modifier = Modifier.weight(1f),
                                maxLines = 6,
                                readOnly = steerPending,
                                italic = true,
                                chat = true
                        )
                    } else
                            OutlinedTextField(
                                    value = prompt,
                                    onValueChange = onPromptChange,
                                    modifier = Modifier.weight(1f),
                                    readOnly = steerPending,
                                    textStyle =
                                            MaterialTheme.typography.bodyLarge.copy(
                                                    fontFamily = chatFontFamily(),
                                                    fontStyle =
                                                            if (chatFontItalic()) FontStyle.Italic
                                                            else null
                                            ),
                                    visualTransformation = chatScriptTransformation(),
                                    placeholder = {
                                        Text(
                                                tr("Message"),
                                                color = theme.muted,
                                                fontFamily = chatFontFamily(),
                                                fontStyle =
                                                        if (chatFontItalic()) FontStyle.Italic
                                                        else null
                                        )
                                    },
                                    minLines = 1,
                                    maxLines = 6,
                                    shape =
                                            if (theme.playful) RoundedCornerShape(20.dp)
                                            else RoundedCornerShape(16.dp),
                                    colors = fieldColors(theme)
                            )
                    Spacer(Modifier.width(8.dp))
                    if (busy && steerPending) {
                        // The steered text is frozen while it waits to be taken; cancel unfreezes
                        // it.
                        if (theme.manuscript) {
                            Box(
                                    Modifier.align(Alignment.Bottom)
                                            .clip(RoundedCornerShape(2.dp))
                                            .border(1.dp, theme.danger, RoundedCornerShape(2.dp))
                                            .background(theme.danger.copy(alpha = 0.10f))
                                            .clickable { onCancelSteer() }
                                            .padding(horizontal = 14.dp, vertical = 11.dp)
                            ) {
                                Text(
                                        tr("CANCEL"),
                                        color = theme.danger,
                                        fontSize = 11.sp,
                                        fontWeight = FontWeight.SemiBold,
                                        letterSpacing = 2.sp
                                )
                            }
                        } else
                                FilledIconButton(
                                        onClick = { onCancelSteer() },
                                        colors =
                                                IconButtonDefaults.filledIconButtonColors(
                                                        containerColor = theme.danger,
                                                        contentColor = theme.accentInk
                                                )
                                ) { Icon(Icons.Default.Close, tr("Cancel steering")) }
                    } else if (busy && prompt.isNotBlank()) {
                        // Text typed while a reply streams steers into the running turn at its next
                        // step.
                        if (theme.manuscript) {
                            Box(
                                    Modifier.align(Alignment.Bottom)
                                            .clip(RoundedCornerShape(2.dp))
                                            .border(1.dp, theme.accent, RoundedCornerShape(2.dp))
                                            .background(theme.accent.copy(alpha = 0.10f))
                                            .clickable { onSteer() }
                                            .padding(horizontal = 14.dp, vertical = 11.dp)
                            ) {
                                Text(
                                        tr("STEER"),
                                        color = theme.accent,
                                        fontSize = 11.sp,
                                        fontWeight = FontWeight.SemiBold,
                                        letterSpacing = 2.sp
                                )
                            }
                        } else
                                FilledIconButton(
                                        onClick = { onSteer() },
                                        colors =
                                                IconButtonDefaults.filledIconButtonColors(
                                                        containerColor = theme.accent,
                                                        contentColor = theme.accentInk
                                                )
                                ) {
                                    if (theme.playful)
                                            Text(
                                                    "\u2740",
                                                    color = theme.accentInk,
                                                    fontFamily = theme.playfulFamily,
                                                    fontSize = 16.sp
                                            )
                                    else Icon(Icons.Default.ArrowUpward, tr("Steer"))
                                }
                    } else if (busy) {
                        // While a reply streams the send control becomes a stop: it interrupts the
                        // stream, and whatever already arrived is kept as the reply.
                        if (theme.manuscript) {
                            Box(
                                    Modifier.align(Alignment.Bottom)
                                            .clip(RoundedCornerShape(2.dp))
                                            .border(1.dp, theme.danger, RoundedCornerShape(2.dp))
                                            .background(theme.danger.copy(alpha = 0.10f))
                                            .clickable { onCancel() }
                                            .padding(horizontal = 14.dp, vertical = 11.dp)
                            ) {
                                Text(
                                        tr("STOP"),
                                        color = theme.danger,
                                        fontSize = 11.sp,
                                        fontWeight = FontWeight.SemiBold,
                                        letterSpacing = 2.sp
                                )
                            }
                        } else
                                FilledIconButton(
                                        onClick = { onCancel() },
                                        colors =
                                                IconButtonDefaults.filledIconButtonColors(
                                                        containerColor = theme.danger,
                                                        contentColor = theme.accentInk
                                                )
                                ) { Icon(Icons.Default.Close, tr("Stop")) }
                    } else if (theme.manuscript) {
                        // A rubricated send: no icon, no filled circle - just a ruled slip of paper
                        // with
                        // the word "seal" set in small caps, like a wax seal on a letter.
                        Box(
                                Modifier.align(Alignment.Bottom)
                                        .clip(RoundedCornerShape(2.dp))
                                        .border(
                                                width = 1.dp,
                                                color = theme.accent,
                                                shape = RoundedCornerShape(2.dp)
                                        )
                                        .background(theme.accent.copy(alpha = 0.10f))
                                        .clickable(enabled = hasDraft) { onSend(chat) }
                                        .padding(horizontal = 14.dp, vertical = 11.dp)
                        ) {
                            Text(
                                    tr("SEAL"),
                                    color =
                                            if (!hasDraft) theme.muted.copy(alpha = 0.6f)
                                            else theme.accent,
                                    fontSize = 11.sp,
                                    fontWeight = FontWeight.SemiBold,
                                    letterSpacing = 2.sp
                            )
                        }
                    } else
                            FilledIconButton(
                                    onClick = { onSend(chat) },
                                    enabled = hasDraft,
                                    colors =
                                            IconButtonDefaults.filledIconButtonColors(
                                                    containerColor = theme.accent,
                                                    contentColor = theme.accentInk,
                                                    disabledContainerColor = theme.surfaceHigh,
                                                    disabledContentColor = theme.muted
                                            )
                            ) {
                                if (theme.playful)
                                        Text(
                                                "\u2740",
                                                color = theme.accentInk,
                                                fontFamily = theme.playfulFamily,
                                                fontSize = 16.sp
                                        )
                                else Icon(Icons.Default.ArrowUpward, tr("Send"))
                            }
                }
            }
        }
    }
}
