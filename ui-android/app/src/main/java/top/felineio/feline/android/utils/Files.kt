package top.felineio.feline.android.utils

import android.content.Context
import android.net.Uri
import android.provider.OpenableColumns
import top.felineio.feline.android.R
import top.felineio.feline.android.ui.tr
import java.io.File
import java.util.Locale

private const val TEMP_PREFIX = ".feline-tmp-"

/** The app's database file inside `filesDir`; the store and the export/import doors share it. */
internal const val DATABASE_FILE = "palimpsest.db"

private const val DATABASE_STAGED_SUFFIX = ".incoming"
private const val DATABASE_PREVIOUS_SUFFIX = ".previous"

/** Sidecars SQLite may leave beside the database; none of them may outlive a swap. */
private val DatabaseSidecars = listOf("-journal", "-wal", "-shm")

/** The default top-level folders of the private library. */
internal val LibraryFolders =
        listOf("Scripts", "Documents", "Pictures", ATTACHMENTS_FOLDER, "Trash")

/** Example Lua scripts copied into `Scripts/` once, so the model can see the API in use. */
private val ExampleScripts =
        listOf(
                "md2docx.lua" to R.raw.example_md2docx,
                "table_to_xlsx.lua" to R.raw.example_table_to_xlsx,
                "slides_to_pptx.lua" to R.raw.example_slides_to_pptx,
                "archive_roundtrip.lua" to R.raw.example_archive_roundtrip,
                "image_resize.lua" to R.raw.example_image_resize,
                "browser_shot.lua" to R.raw.example_browser_shot
        )

/**
 * Creates the library's categories and seeds the example scripts. Called at startup; an example is
 * never overwritten, so edits and deletions the user makes survive.
 */
internal fun ensureLibraryFolders(context: Context): Result<Unit> = runCatching {
    val workspace = File(context.filesDir, "workspace")
    if (!workspace.exists() && !workspace.mkdirs()) {
        error(tr("Could not create the library."))
    }
    LibraryFolders.forEach { folder -> File(workspace, folder).mkdirs() }
    val scripts = File(workspace, "Scripts")
    ExampleScripts.forEach { (name, resource) ->
        val target = File(scripts, name)
        if (target.exists()) return@forEach
        val temp = File.createTempFile(TEMP_PREFIX, ".tmp", scripts)
        try {
            context.resources.openRawResource(resource).use { input ->
                temp.outputStream().use { output -> input.copyTo(output) }
            }
            if (!temp.renameTo(target)) error(tr("Could not create the example scripts."))
        } finally {
            if (temp.exists()) temp.delete()
        }
    }
}

internal data class WorkspaceEntry(
        val relative: String,
        val name: String,
        val isDirectory: Boolean,
        val editable: Boolean,
        val size: Long,
        val modifiedAt: Long
)

internal fun displayNameFor(context: Context, uri: Uri): String {
    context.contentResolver.query(uri, arrayOf(OpenableColumns.DISPLAY_NAME), null, null, null)
            ?.use { cursor ->
                if (cursor.moveToFirst()) {
                    val index = cursor.getColumnIndex(OpenableColumns.DISPLAY_NAME)
                    if (index >= 0) {
                        val name = cursor.getString(index)
                        if (!name.isNullOrBlank()) return name
                    }
                }
            }
    return uri.lastPathSegment?.substringAfterLast('/') ?: "attachment"
}

internal fun sanitizeFileName(name: String): String {
    val base = name.substringAfterLast('/').substringAfterLast('\\').trim()
    val cleaned =
            buildString {
                        for (char in base) {
                            if (char != '\u0000' && !char.isISOControl()) append(char)
                        }
                    }
                    .trim('.', ' ')
    return cleaned.ifBlank { "attachment" }
}

internal fun uniqueFile(directory: File, name: String): File {
    val safe = sanitizeFileName(name)
    var candidate = File(directory, safe)
    if (!candidate.exists()) return candidate
    val dot = safe.lastIndexOf('.')
    val stem = if (dot > 0) safe.substring(0, dot) else safe
    val extension = if (dot > 0) safe.substring(dot) else ""
    var counter = 1
    while (candidate.exists()) {
        candidate = File(directory, "$stem ($counter)$extension")
        counter++
    }
    return candidate
}

internal fun workspacePath(workspace: File, relative: String): File? =
        runCatching {
                    val root = workspace.canonicalFile
                    val target =
                            if (relative.isEmpty()) root else File(root, relative).canonicalFile
                    if (target != root && !target.path.startsWith(root.path + File.separator)) null
                    else target
                }
                .getOrNull()

internal fun workspaceFile(workspace: File, relative: String): File? =
        runCatching {
                    val root = workspace.canonicalFile
                    val file = File(workspace, relative).canonicalFile
                    if (file == root ||
                                    !file.path.startsWith(root.path + File.separator) ||
                                    !file.isFile
                    ) {
                        null
                    } else file
                }
                .getOrNull()

internal fun isValidWorkspaceName(name: String): Boolean =
        name.isNotEmpty() &&
                name != "." &&
                name != ".." &&
                !name.contains('/') &&
                !name.contains('\\') &&
                name.none { it.isISOControl() }

internal fun joinWorkspaceRelative(directory: String, name: String): String =
        if (directory.isEmpty()) name else "$directory/$name"

internal fun isEditableText(file: File): Boolean {
    if (!file.isFile || file.length() > 2_000_000L) return false
    val buffer = ByteArray(8192)
    val read =
            runCatching { file.inputStream().use { it.read(buffer) } }.getOrNull() ?: return false
    if (read <= 0) return true
    var suspicious = 0
    for (index in 0 until read) {
        val value = buffer[index].toInt() and 0xFF
        if (value == 0) return false
        if (value < 0x20 && value != 0x09 && value != 0x0A && value != 0x0D) suspicious++
    }
    return suspicious * 10 <= read
}

internal fun listWorkspace(workspace: File, relative: String): Result<List<WorkspaceEntry>> =
        runCatching {
            val root = workspace.canonicalFile
            val dir = workspacePath(workspace, relative) ?: error(tr("Could not list the library."))
            if (!dir.exists() && !dir.mkdirs()) error(tr("Could not list the library."))
            if (!dir.isDirectory) error(tr("Could not list the library."))
            val files = dir.listFiles() ?: error(tr("Could not list the library."))
            files
                    .filterNot { it.name.startsWith(TEMP_PREFIX) }
                    .map { file ->
                        WorkspaceEntry(
                                relative =
                                        file.relativeTo(root).path.replace(File.separatorChar, '/'),
                                name = file.name,
                                isDirectory = file.isDirectory,
                                editable = !file.isDirectory && isEditableText(file),
                                size = if (file.isFile) file.length() else 0L,
                                modifiedAt = file.lastModified()
                        )
                    }
                    .sortedWith(
                            compareByDescending<WorkspaceEntry> { it.isDirectory }.thenBy {
                                it.name.lowercase(Locale.ROOT)
                            }
                    )
        }

internal fun readWorkspaceText(workspace: File, relative: String): Result<String> = runCatching {
    val file = workspaceFile(workspace, relative) ?: error(tr("Could not open this file."))
    file.readText(Charsets.UTF_8)
}

internal fun writeWorkspaceText(workspace: File, relative: String, text: String): Result<Unit> =
        runCatching {
            val root = workspace.canonicalFile
            val target =
                    workspacePath(workspace, relative) ?: error(tr("Could not save this file."))
            if (target == root || target.isDirectory) error(tr("Could not save this file."))
            val parent = target.parentFile ?: error(tr("Could not save this file."))
            if (!parent.exists() && !parent.mkdirs()) error(tr("Could not save this file."))
            if (!parent.isDirectory) error(tr("Could not save this file."))
            val temp = File.createTempFile(TEMP_PREFIX, ".tmp", parent)
            try {
                temp.writeText(text, Charsets.UTF_8)
                if (!temp.renameTo(target)) error(tr("Could not save this file."))
            } finally {
                if (temp.exists()) temp.delete()
            }
        }

internal fun createWorkspaceFolder(workspace: File, relative: String): Result<Unit> = runCatching {
    val root = workspace.canonicalFile
    val target = workspacePath(workspace, relative) ?: error(tr("Could not create this folder."))
    if (target == root || target.exists()) error(tr("Could not create this folder."))
    if (!target.mkdirs()) error(tr("Could not create this folder."))
}

internal fun createWorkspaceTextFile(workspace: File, relative: String): Result<Unit> =
        runCatching {
            val root = workspace.canonicalFile
            val target =
                    workspacePath(workspace, relative) ?: error(tr("Could not create this file."))
            if (target == root || target.exists()) error(tr("Could not create this file."))
            val parent = target.parentFile ?: error(tr("Could not create this file."))
            if (!parent.exists() && !parent.mkdirs()) error(tr("Could not create this file."))
            if (!target.createNewFile()) error(tr("Could not create this file."))
        }

internal fun renameWorkspaceEntry(
        workspace: File,
        relative: String,
        newName: String
): Result<Unit> = runCatching {
    val root = workspace.canonicalFile
    val clean = newName.trim()
    if (!isValidWorkspaceName(clean)) error(tr("Could not rename this item."))
    val source = workspacePath(workspace, relative) ?: error(tr("Could not rename this item."))
    if (source == root) error(tr("Could not rename this item."))
    val parentRelative =
            source.parentFile?.relativeTo(root)?.path?.replace(File.separatorChar, '/').orEmpty()
    val destRelative =
            if (parentRelative.isEmpty() || parentRelative == ".") clean
            else "$parentRelative/$clean"
    val dest = workspacePath(workspace, destRelative) ?: error(tr("Could not rename this item."))
    if (dest.canonicalFile == source.canonicalFile) return@runCatching
    if (dest.exists()) error(tr("Could not rename this item."))
    if (!source.renameTo(dest)) error(tr("Could not rename this item."))
}

internal fun deleteWorkspaceEntry(workspace: File, relative: String): Result<Unit> = runCatching {
    val root = workspace.canonicalFile
    val target = workspacePath(workspace, relative) ?: error(tr("Could not delete this item."))
    if (target == root) error(tr("Could not delete this item."))
    val removed = if (target.isDirectory) target.deleteRecursively() else target.delete()
    if (!removed) error(tr("Could not delete this item."))
}

internal fun copyFileToUri(context: Context, source: File, uri: Uri): Result<Unit> = runCatching {
    context.contentResolver.openOutputStream(uri)?.use { output ->
        source.inputStream().use { input -> input.copyTo(output) }
    }
            ?: error(tr("Could not open the chosen file."))
}

/** Copy a picked document to a file this app owns, e.g. before inspecting an import. */
internal fun copyUriToFile(context: Context, uri: Uri, target: File): Result<Unit> = runCatching {
    val input =
            context.contentResolver.openInputStream(uri)
                    ?: error(tr("Could not open the selected file."))
    try {
        input.use { source -> target.outputStream().use { sink -> source.copyTo(sink) } }
    } catch (failure: Throwable) {
        target.delete()
        throw failure
    }
}

/**
 * Copy a checked database file to the staging name beside the live database. The running process
 * still has the live database open, so the import is only staged here;
 * [applyPendingDatabaseImport] moves it into place at the next startup, before anything opens it.
 */
internal fun stageDatabaseImport(filesDir: File, candidate: File): Result<Unit> = runCatching {
    val staged = File(filesDir, DATABASE_FILE + DATABASE_STAGED_SUFFIX)
    if (staged.exists() && !staged.delete()) error(tr("Could not import the database."))
    candidate.inputStream().use { input ->
        staged.outputStream().use { output -> input.copyTo(output) }
    }
}

/**
 * Move a staged database into place, keeping the one it replaces as `<db>.previous` for one-shot
 * recovery. Called at startup before the store opens, so no sidecar of the old file can be replayed
 * against the new one.
 */
internal fun applyPendingDatabaseImport(filesDir: File): Boolean {
    val staged = File(filesDir, DATABASE_FILE + DATABASE_STAGED_SUFFIX)
    if (!staged.isFile) return false
    val db = File(filesDir, DATABASE_FILE)
    val previous = File(filesDir, DATABASE_FILE + DATABASE_PREVIOUS_SUFFIX)
    DatabaseSidecars.forEach { File(filesDir, DATABASE_FILE + it).delete() }
    previous.delete()
    if (db.exists() && !db.renameTo(previous)) {
        staged.delete()
        return false
    }
    if (!staged.renameTo(db)) {
        if (previous.exists()) previous.renameTo(db)
        staged.delete()
        return false
    }
    return true
}

/**
 * Put back the database an import replaced, after the imported one failed to open. Returns whether
 * a previous copy was restored.
 */
internal fun restorePreviousDatabase(filesDir: File): Boolean {
    val previous = File(filesDir, DATABASE_FILE + DATABASE_PREVIOUS_SUFFIX)
    if (!previous.isFile) return false
    val db = File(filesDir, DATABASE_FILE)
    DatabaseSidecars.forEach { File(filesDir, DATABASE_FILE + it).delete() }
    if (db.exists() && !db.delete()) return false
    return previous.renameTo(db)
}

internal fun copyUriToDirectory(context: Context, uri: Uri, directory: File): Result<File> =
        runCatching {
            if (!directory.exists() && !directory.mkdirs()) {
                error(tr("Could not create the workspace."))
            }
            val target = uniqueFile(directory, displayNameFor(context, uri))
            val input =
                    context.contentResolver.openInputStream(uri)
                            ?: error(tr("Could not open the selected file."))
            try {
                input.use { source -> target.outputStream().use { sink -> source.copyTo(sink) } }
            } catch (failure: Throwable) {
                target.delete()
                throw failure
            }
            target
        }
