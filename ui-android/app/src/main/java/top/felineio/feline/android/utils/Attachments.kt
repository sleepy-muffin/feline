package top.felineio.feline.android.utils

import java.io.File
import java.util.Locale

/** The library folder the composer copies attached files into. */
internal const val ATTACHMENTS_FOLDER = "Attachments"

/**
 * One file waiting with the prompt being written. It is only a reference: the file itself already
 * lives in the library, under [relative], so nothing megabytes-sized travels through Rust on a save
 * or a send, and the model reads it exactly as it reads any other workspace file.
 */
internal data class AttachmentItem(
        val relative: String,
        val name: String,
        val size: Long,
        val picture: Boolean
) {
    /**
     * Pictures are named by their file name; everything else is named by its path, because a file
     * name alone would not say where the model can find it.
     */
    val label: String
        get() = if (picture) name else relative
}

/**
 * Pictures the app previews and the model can inspect: PNG and JPEG, the two formats `view_picture`
 * reads. Association images (HEIC), WebP and GIF are kept as plain files rather than transcoded.
 */
internal fun isPictureName(name: String): Boolean =
        when (name.substringAfterLast('.', "").lowercase(Locale.ROOT)) {
            "png", "jpg", "jpeg" -> true
            else -> false
        }

/** Describe a file that has just been copied into the library. */
internal fun attachmentItem(workspace: File, file: File): AttachmentItem {
    val path =
            runCatching { file.relativeTo(workspace) }
                    .getOrNull()
                    ?.path
                    ?.replace(File.separatorChar, '/')
                    ?: "$ATTACHMENTS_FOLDER/${file.name}"
    return AttachmentItem(path, file.name, file.length(), isPictureName(file.name))
}

/**
 * The tail a prompt gains when it carries attachments: the paths only, one per line. They are
 * ordinary workspace files to the model, so it looks at a picture with `view_picture` only when the
 * prompt actually calls for it.
 */
internal fun attachmentsBlock(items: List<AttachmentItem>): String =
        if (items.isEmpty()) ""
        else "Attachments:\n\n" + items.joinToString("\n") { it.relative }

/** A short, locale-neutral byte count for an attachment row. */
internal fun attachmentSize(bytes: Long): String {
    val size = bytes.coerceAtLeast(0L)
    return when {
        size < 1_024L -> String.format(Locale.ROOT, "%d B", size)
        size < 1_048_576L -> String.format(Locale.ROOT, "%.0f KB", size / 1_024.0)
        size < 1_073_741_824L -> String.format(Locale.ROOT, "%.1f MB", size / 1_048_576.0)
        else -> String.format(Locale.ROOT, "%.1f GB", size / 1_073_741_824.0)
    }
}
