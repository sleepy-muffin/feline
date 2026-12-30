package top.felineio.feline.android.ui

import android.graphics.BitmapFactory
import androidx.activity.compose.BackHandler
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth

import androidx.compose.foundation.layout.ime
import androidx.compose.foundation.layout.navigationBars
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.union
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.InsertDriveFile
import androidx.compose.material.icons.filled.AddPhotoAlternate
import androidx.compose.material.icons.filled.Close
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.produceState
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import java.io.File
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import top.felineio.feline.android.utils.AttachmentItem
import top.felineio.feline.android.utils.attachmentSize
import top.felineio.feline.android.utils.workspaceFile

/**
 * The composer's attachment queue, as a sheet that rises over the chat.
 *
 * The queue is only references to files already in the library, so the sheet never owns anything:
 * adding copies a chosen file into `Attachments/`, removing forgets the reference and leaves the
 * file where it is, and closing the sheet keeps the queue for the prompt still being written. It is
 * a plain overlay in the app's own tree rather than a dialog, so it follows the interface text size
 * without re-providing density and wears the current theme's paper, rule and ornament.
 */
@Composable
internal fun AttachmentSheet(
        items: List<AttachmentItem>,
        workspace: File,
        theme: AppTheme,
        onAddPictures: () -> Unit,
        onAddFiles: () -> Unit,
        onRemove: (AttachmentItem) -> Unit,
        onDismiss: () -> Unit
) {
    BackHandler(onBack = onDismiss)
    // Dim the app and swallow touches, so a stray tap cannot press the composer under the sheet.
    val interaction = remember { MutableInteractionSource() }
    Box(Modifier.fillMaxSize()) {
        Box(
                Modifier.fillMaxSize()
                        .background(Color.Black.copy(alpha = if (theme.dark) 0.42f else 0.24f))
                        .clickable(
                                interactionSource = interaction,
                                indication = null,
                                onClick = onDismiss
                        )
        )
        // The panel swallows taps in its own padding too; only the dimmed area above it dismisses.
        val shell = RoundedCornerShape(topStart = 18.dp, topEnd = 18.dp)
        Surface(
                color = theme.surface,
                shape = shell,
                modifier =
                        Modifier.align(Alignment.BottomCenter)
                                .fillMaxWidth()
                                .fillMaxHeight(0.62f)
                                .pointerInput(Unit) { detectTapGestures {} }
        ) {
            Column(
                    Modifier.fillMaxSize()
                            .windowInsetsPadding(
                                    WindowInsets.navigationBars.union(WindowInsets.ime)
                            )
                            .padding(horizontal = 18.dp, vertical = 14.dp)
            ) {
                Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
                    Text(
                            tr("Attachments"),
                            color = theme.ink,
                            fontFamily =
                                    if (theme.manuscript || theme.playful) theme.displayFamily
                                    else null,
                            fontSize = 16.sp,
                            fontWeight = FontWeight.SemiBold,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                            modifier = Modifier.weight(1f)
                    )
                    TextButton(onClick = onDismiss) {
                        Text(tr("Done"), color = theme.accent, fontSize = 13.sp)
                    }
                }
                if (theme.manuscript) OrnamentRule(theme, Modifier.padding(vertical = 6.dp))
                else if (theme.playful) BlossomRule(theme, Modifier.padding(vertical = 6.dp))
                else
                        HorizontalDivider(
                                color = theme.line.copy(alpha = 0.6f),
                                modifier = Modifier.padding(vertical = 6.dp)
                        )
                Row(
                        Modifier.fillMaxWidth(),
                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                        verticalAlignment = Alignment.CenterVertically
                ) {
                    SheetAction(tr("Add picture"), theme, accent = true, onClick = onAddPictures) {
                        Icon(
                                Icons.Default.AddPhotoAlternate,
                                contentDescription = null,
                                tint = theme.accent,
                                modifier = Modifier.size(16.dp)
                        )
                    }
                    SheetAction(tr("Add file"), theme, accent = false, onClick = onAddFiles)
                }
                Text(
                        tr("Files are copied into Attachments/."),
                        color = theme.muted,
                        fontSize = 10.sp,
                        modifier = Modifier.padding(top = 2.dp, bottom = 4.dp)
                )
                if (items.isEmpty()) {
                    Box(
                            Modifier.weight(1f).fillMaxWidth(),
                            contentAlignment = Alignment.Center
                    ) {
                        Text(
                                tr("No attachments yet."),
                                color = theme.muted,
                                fontSize = 12.sp,
                                textAlign = TextAlign.Center
                        )
                    }
                } else {
                    // Lazy, so a queue of twenty pictures decodes twenty small thumbnails over time,
                    // not all of them at once.
                    LazyColumn(Modifier.weight(1f).fillMaxWidth()) {
                        items(items) { item ->
                            AttachmentRow(item, workspace, theme, onRemove)
                            if (item != items.last()) {
                                HorizontalDivider(color = theme.line.copy(alpha = 0.35f))
                            }
                        }
                    }
                }
            }
        }
    }
}

/** One small action in the sheet's header line, drawn like the composer's own slips. */
@Composable
private fun SheetAction(
        label: String,
        theme: AppTheme,
        accent: Boolean,
        onClick: () -> Unit,
        leading: (@Composable () -> Unit)? = null
) {
    Row(
            Modifier.clip(RoundedCornerShape(if (theme.manuscript) 2.dp else 16.dp))
                    .border(
                            1.dp,
                            theme.line.copy(alpha = 0.7f),
                            RoundedCornerShape(if (theme.manuscript) 2.dp else 16.dp)
                    )
                    .clickable(onClick = onClick)
                    .padding(horizontal = 12.dp, vertical = 7.dp),
            verticalAlignment = Alignment.CenterVertically
    ) {
        if (leading != null) {
            leading()
            Spacer(Modifier.width(5.dp))
        }
        Text(label, color = if (accent) theme.accent else theme.ink, fontSize = 12.sp)
    }
}

/** A file in the queue: its preview or a generic glyph, its name, its size, and a way out. */
@Composable
private fun AttachmentRow(
        item: AttachmentItem,
        workspace: File,
        theme: AppTheme,
        onRemove: (AttachmentItem) -> Unit
) {
    Row(
            Modifier.fillMaxWidth().padding(vertical = 6.dp),
            verticalAlignment = Alignment.CenterVertically
    ) {
        AttachmentThumbnail(item, workspace, theme)
        Spacer(Modifier.width(12.dp))
        Column(Modifier.weight(1f)) {
            Text(
                    item.label,
                    color = theme.ink,
                    fontSize = 12.sp,
                    fontFamily = if (theme.playful) theme.playfulFamily else null,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis
            )
            Text(attachmentSize(item.size), color = theme.muted, fontSize = 10.sp)
        }
        IconButton(onClick = { onRemove(item) }, modifier = Modifier.size(36.dp)) {
            Icon(
                    Icons.Default.Close,
                    contentDescription = tr("Remove"),
                    tint = theme.muted,
                    modifier = Modifier.size(16.dp)
            )
        }
    }
}

/** The row's preview: a scaled-down decode for a picture, a sheet glyph for anything else. */
@Composable
private fun AttachmentThumbnail(item: AttachmentItem, workspace: File, theme: AppTheme) {
    val file = remember(item.relative, item.size) { workspaceFile(workspace, item.relative) }
    val image by
            produceState<ImageBitmap?>(initialValue = null, item.relative, item.size) {
                value =
                        withContext(Dispatchers.IO) {
                            if (item.picture) file?.let(::decodeThumbnail) else null
                        }
            }
    val shape = RoundedCornerShape(if (theme.manuscript) 2.dp else 8.dp)
    Box(
            Modifier.size(44.dp)
                    .clip(shape)
                    .background(if (theme.dim) Color.Black else theme.surfaceHigh)
                    .border(1.dp, theme.line.copy(alpha = 0.6f), shape),
            contentAlignment = Alignment.Center
    ) {
        val bitmap = image
        if (bitmap != null) {
            Image(
                    bitmap = bitmap,
                    contentDescription = null,
                    contentScale = ContentScale.Crop,
                    modifier = Modifier.fillMaxSize()
            )
        } else {
            Icon(
                    Icons.AutoMirrored.Filled.InsertDriveFile,
                    contentDescription = null,
                    tint = theme.muted,
                    modifier = Modifier.size(22.dp)
            )
        }
    }
}

private const val THUMBNAIL_PIXELS = 160

/**
 * Decode only as much of a picture as the 44 dp row needs. Reading its bounds first lets
 * `inSampleSize` skip most of the pixels, so a 12 megapixel camera shot never lands in memory whole.
 */
private fun decodeThumbnail(file: File): ImageBitmap? =
        runCatching {
                    val bounds = BitmapFactory.Options().apply { inJustDecodeBounds = true }
                    BitmapFactory.decodeFile(file.path, bounds)
                    if (bounds.outWidth <= 0 || bounds.outHeight <= 0) return null
                    var sample = 1
                    while (bounds.outWidth / sample > THUMBNAIL_PIXELS ||
                                    bounds.outHeight / sample > THUMBNAIL_PIXELS) {
                        sample *= 2
                    }
                    val options = BitmapFactory.Options().apply { inSampleSize = sample }
                    BitmapFactory.decodeFile(file.path, options)?.asImageBitmap()
                }
                .getOrNull()
