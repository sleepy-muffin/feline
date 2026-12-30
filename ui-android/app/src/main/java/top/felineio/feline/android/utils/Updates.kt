package top.felineio.feline.android.utils

import android.app.Activity
import android.content.Context
import android.content.Intent
import android.content.pm.PackageInfo
import android.content.pm.PackageManager
import android.net.Uri
import android.os.Build
import android.provider.Settings
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.core.content.FileProvider
import top.felineio.feline.android.BuildConfig
import top.felineio.feline.android.ui.tr
import java.io.File
import java.io.IOException
import java.io.RandomAccessFile
import java.net.HttpURLConnection
import java.net.URL
import java.security.MessageDigest
import java.util.Locale
import java.util.concurrent.atomic.AtomicInteger
import java.util.concurrent.atomic.AtomicLong
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.async
import kotlinx.coroutines.awaitAll
import kotlinx.coroutines.coroutineScope
import kotlinx.coroutines.delay
import kotlinx.coroutines.withContext
import org.json.JSONObject

/** One download location for the APK that matches this device's ABI. */
internal data class UpdateFile(val url: String, val sha256: String?, val size: Long?)

/** A release described by `update.json` on the download mirror. */
internal data class UpdateRelease(
        val version: String,
        val versionCode: Long,
        val notes: String,
        val files: Map<String, List<UpdateFile>>
)

/** The outcome of comparing the installed app with the published release. */
internal sealed interface UpdateCheck {
    data class Available(val release: UpdateRelease) : UpdateCheck

    data class UpToDate(val version: String) : UpdateCheck

    data class Failed(val reason: String) : UpdateCheck
}

/** The stages the download reports back to the caller, always on the main dispatcher. */
internal sealed interface UpdateProgress {
    data class Downloading(val done: Long, val total: Long) : UpdateProgress

    data object Verifying : UpdateProgress
}

/**
 * The newest release the launch check found. Held outside the composition because the check starts
 * in [top.felineio.feline.android.MainActivity] before the settings page exists, and the page must see
 * it whenever the user opens it later.
 */
internal var availableRelease by mutableStateOf<UpdateRelease?>(null)

private const val PREFS = "composer"
private const val KEY_CHECK_ON_LAUNCH = "update_check_on_launch"
private const val KEY_ANNOUNCED = "update_announced_code"

private const val CONNECT_TIMEOUT_MS = 15_000
private const val READ_TIMEOUT_MS = 30_000
private const val CHUNKS = 4
private const val MIN_CHUNK_BYTES = 1_000_000L
private const val ATTEMPTS = 3
private const val BUFFER_BYTES = 16 * 1024
private const val APK_MIME = "application/vnd.android.package-archive"

/** The flag that makes PackageManager populate a package's signing certificates. */
private val certificateFlags: Int =
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.P) PackageManager.GET_SIGNING_CERTIFICATES
        else @Suppress("DEPRECATION") PackageManager.GET_SIGNATURES

/** True unless the user has turned the launch check off; on by default. */
internal fun checksOnLaunch(context: Context): Boolean =
        context.getSharedPreferences(PREFS, Context.MODE_PRIVATE)
                .getBoolean(KEY_CHECK_ON_LAUNCH, true)

/** Persists the launch-check preference. */
internal fun setChecksOnLaunch(context: Context, enabled: Boolean) {
    context.getSharedPreferences(PREFS, Context.MODE_PRIVATE)
            .edit()
            .putBoolean(KEY_CHECK_ON_LAUNCH, enabled)
            .apply()
}

/**
 * True the first time a given release's version code is seen, so a launch that keeps finding the
 * same pending update announces it once instead of on every start.
 */
internal fun announceOnce(context: Context, release: UpdateRelease): Boolean {
    val prefs = context.getSharedPreferences(PREFS, Context.MODE_PRIVATE)
    if (prefs.getLong(KEY_ANNOUNCED, 0L) == release.versionCode) return false
    prefs.edit().putLong(KEY_ANNOUNCED, release.versionCode).apply()
    return true
}

/** The ABI of the installed split: Android lists the device's ABIs newest first. */
internal fun deviceAbi(): String = Build.SUPPORTED_ABIS.firstOrNull() ?: "universal"

/** The first mirror for this device, falling back to the universal APK. */
internal fun fileForDevice(release: UpdateRelease, abi: String = deviceAbi()): UpdateFile? =
        release.files[abi]?.firstOrNull() ?: release.files["universal"]?.firstOrNull()

/** Reads update.json from the mirror without trusting a cached copy. */
private fun fetchManifestText(url: String): String {
    val connection = open(url)
    try {
        if (connection.responseCode != HttpURLConnection.HTTP_OK) {
            error("HTTP ${connection.responseCode}")
        }
        return connection.inputStream.use { it.readBytes().toString(Charsets.UTF_8) }
    } finally {
        connection.disconnect()
    }
}

/** Parses the release manifest, rejecting a document with no downloadable files. */
internal fun parseRelease(json: String): UpdateRelease {
    val root = JSONObject(json)
    val version = root.getString("version")
    val versionCode = root.getLong("versionCode")
    val notes = root.optString("notes", "").trim()
    val node = root.getJSONObject("files")
    val files = buildMap {
        val abis = node.keys()
        while (abis.hasNext()) {
            val abi = abis.next()
            val entries = node.getJSONArray(abi)
            put(
                    abi,
                    (0 until entries.length()).map { index ->
                        val entry = entries.getJSONObject(index)
                        UpdateFile(
                                url = entry.getString("url"),
                                sha256 =
                                        entry.optString("sha256", "")
                                                .trim()
                                                .lowercase(Locale.ROOT)
                                                .ifBlank { null },
                                size = entry.optLong("size", 0L).takeIf { it > 0L }
                        )
                    }
            )
        }
    }
    require(files.isNotEmpty()) { tr("The update manifest could not be read.") }
    return UpdateRelease(version, versionCode, notes, files)
}

/** Compares the published release with the installed app, on the IO dispatcher. */
internal suspend fun checkForUpdate(
        context: Context,
        manifestUrl: String = BuildConfig.UPDATE_MANIFEST_URL
): UpdateCheck =
        withContext(Dispatchers.IO) {
            runCatching {
                val release = parseRelease(fetchManifestText(manifestUrl))
                if (release.versionCode > installedVersionCode(context)) {
                    UpdateCheck.Available(release)
                } else {
                    UpdateCheck.UpToDate(BuildConfig.APP_VERSION)
                }
            }
                    .getOrElse { failure ->
                        UpdateCheck.Failed(failure.message ?: tr("Could not check for updates."))
                    }
        }

/** The installed app's version code, tolerant of the API 28 split. */
private fun installedVersionCode(context: Context): Long =
        runCatching {
                    packageVersionCode(
                            context.packageManager.getPackageInfo(context.packageName, 0)
                    )
                }
                .getOrDefault(0L)

/** PackageInfo's version code, using the 64-bit field where the platform has it. */
private fun packageVersionCode(info: PackageInfo): Long =
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.P) info.longVersionCode
        else @Suppress("DEPRECATION") info.versionCode.toLong()

/**
 * Downloads the right APK for this device, then checks its checksum and signing certificate. The
 * returned file is safe to hand to the system installer; any failure throws with a message fit for
 * the settings page.
 */
internal suspend fun prepareUpdate(
        context: Context,
        release: UpdateRelease,
        onProgress: (UpdateProgress) -> Unit
): File {
    val file = fileForDevice(release) ?: error(tr("No download matches this device."))
    val apk = downloadApk(context, file, onProgress)
    if (!apkMatchesInstalledApp(context, apk, release.versionCode)) {
        apk.delete()
        error(tr("The downloaded file is not signed by the installed app's key."))
    }
    return apk
}

/**
 * Downloads the APK into the private cache. A server that honours byte ranges is fetched as four
 * parallel chunks, each retried from where it stopped; one that does not is fetched as a single
 * stream. The caller's progress callback runs on the main dispatcher and is throttled to whole
 * percents.
 */
internal suspend fun downloadApk(
        context: Context,
        file: UpdateFile,
        onProgress: (UpdateProgress) -> Unit
): File =
        withContext(Dispatchers.IO) {
            val directory = File(context.cacheDir, "updates")
            if (!directory.exists() && !directory.mkdirs()) {
                error(tr("Could not prepare the update folder."))
            }
            val raw = file.url.substringBefore('?').substringAfterLast('/')
            val target =
                    File(
                            directory,
                            if (raw.isBlank()) "feline-update.apk" else sanitizeFileName(raw)
                    )
            if (target.exists() && !target.delete()) {
                error(tr("Could not clear the previous download."))
            }

            val total = file.size ?: probeSize(file.url)
            if (total == null || total <= 0L) {
                downloadSequentially(file.url, target, file.size, onProgress)
            } else {
                downloadInChunks(file.url, target, total, onProgress)
            }

            if (file.size != null && target.length() != file.size) {
                error(tr("The download was incomplete."))
            }
            withContext(Dispatchers.Main) { onProgress(UpdateProgress.Verifying) }
            val expected = file.sha256
            if (!expected.isNullOrBlank() && !sha256(target).equals(expected, ignoreCase = true)) {
                target.delete()
                error(tr("The downloaded file did not match the published checksum."))
            }
            target
        }

/** A connection that never reuses a cached copy and gives up on a dead mirror. */
private fun open(url: String): HttpURLConnection =
        (URL(url).openConnection() as HttpURLConnection).apply {
            connectTimeout = CONNECT_TIMEOUT_MS
            readTimeout = READ_TIMEOUT_MS
            instanceFollowRedirects = true
            setRequestProperty("Cache-Control", "no-cache")
            setRequestProperty("User-Agent", "Feline/${BuildConfig.APP_VERSION}")
        }

/** Asks for one byte to learn the total size, or null when the mirror ignores byte ranges. */
private fun probeSize(url: String): Long? {
    val connection = open(url)
    try {
        connection.setRequestProperty("Range", "bytes=0-0")
        if (connection.responseCode != HttpURLConnection.HTTP_PARTIAL) return null
        val range = connection.getHeaderField("Content-Range") ?: return null
        return range.substringAfterLast('/', "").trim().toLongOrNull()?.takeIf { it > 0L }
    } finally {
        connection.disconnect()
    }
}

private suspend fun downloadInChunks(
        url: String,
        target: File,
        total: Long,
        onProgress: (UpdateProgress) -> Unit
) = coroutineScope {
    RandomAccessFile(target, "rw").use { it.setLength(total) }
    val chunks = minOf(CHUNKS.toLong(), maxOf(1L, (total + MIN_CHUNK_BYTES - 1) / MIN_CHUNK_BYTES))
    val done = AtomicLong(0L)
    val lastPercent = AtomicInteger(0)
    withContext(Dispatchers.Main) { onProgress(UpdateProgress.Downloading(0L, total)) }
    (0 until chunks.toInt())
            .map { index ->
                val start = total * index / chunks
                val end = total * (index + 1) / chunks - 1
                async(Dispatchers.IO) {
                    fetchRange(url, target, start, end) { written ->
                        val completed = done.addAndGet(written)
                        val percent = (completed * 100 / total).toInt()
                        if (lastPercent.getAndSet(percent) != percent) {
                            withContext(Dispatchers.Main) {
                                onProgress(UpdateProgress.Downloading(completed, total))
                            }
                        }
                    }
                }
            }
            .awaitAll()
}

/** A response that stopped before the requested range was complete; safe to retry. */
private class ShortResponse(message: String) : IOException(message)

/**
 * Copies [start]..[end] of [url] into [target], resuming each retry from the last byte written. The
 * attempt counter resets whenever bytes arrive, so a long download only gives up after several
 * consecutive failures.
 */
private suspend fun fetchRange(
        url: String,
        target: File,
        start: Long,
        end: Long,
        report: suspend (Long) -> Unit
) {
    var position = start
    var attempt = 0
    while (position <= end) {
        try {
            val connection = open(url)
            try {
                connection.setRequestProperty("Range", "bytes=$position-$end")
                if (connection.responseCode != HttpURLConnection.HTTP_PARTIAL) {
                    error(tr("The download server sent an unexpected reply."))
                }
                connection.inputStream.use { input ->
                    RandomAccessFile(target, "rw").use { output ->
                        output.seek(position)
                        val buffer = ByteArray(BUFFER_BYTES)
                        while (position <= end) {
                            val want = minOf(buffer.size.toLong(), end - position + 1).toInt()
                            val read = input.read(buffer, 0, want)
                            if (read <= 0) break
                            output.write(buffer, 0, read)
                            position += read
                            attempt = 0
                            report(read.toLong())
                        }
                    }
                }
            } finally {
                connection.disconnect()
            }
            // An empty body before `end` means the mirror cut the response short; retry the rest.
            if (position <= end) throw ShortResponse("range $position-$end ended early")
        } catch (failure: IOException) {
            attempt += 1
            if (attempt >= ATTEMPTS) {
                if (failure is ShortResponse) {
                    throw IllegalStateException(tr("The download was incomplete."), failure)
                }
                throw failure
            }
            delay(1000L * attempt)
        }
    }
}

/** Single-stream fallback for a mirror without byte-range support, retried from the start. */
private suspend fun downloadSequentially(
        url: String,
        target: File,
        expected: Long?,
        onProgress: (UpdateProgress) -> Unit
) {
    var attempt = 0
    while (true) {
        try {
            val connection = open(url)
            try {
                if (connection.responseCode != HttpURLConnection.HTTP_OK) {
                    error(tr("The download server sent an unexpected reply."))
                }
                val total = expected ?: connection.contentLengthLong.coerceAtLeast(0L)
                var written = 0L
                RandomAccessFile(target, "rw").use { output ->
                    output.setLength(0)
                    connection.inputStream.use { input ->
                        val buffer = ByteArray(BUFFER_BYTES)
                        var done = 0L
                        var lastPercent = -1
                        while (true) {
                            val read = input.read(buffer)
                            if (read <= 0) break
                            output.write(buffer, 0, read)
                            done += read
                            val percent = if (total > 0L) (done * 100 / total).toInt() else 0
                            if (total <= 0L || percent != lastPercent) {
                                lastPercent = percent
                                withContext(Dispatchers.Main) {
                                    onProgress(UpdateProgress.Downloading(done, total))
                                }
                            }
                        }
                        written = done
                    }
                }
                if (total > 0L && written != total) throw ShortResponse("short stream")
                return
            } finally {
                connection.disconnect()
            }
        } catch (failure: IOException) {
            attempt += 1
            if (attempt >= ATTEMPTS) throw failure
            delay(1000L * attempt)
        }
    }
}

/** The APK's own SHA-256, lowercase hex. */
private fun sha256(file: File): String {
    val digest = MessageDigest.getInstance("SHA-256")
    file.inputStream().use { input ->
        val buffer = ByteArray(BUFFER_BYTES)
        while (true) {
            val read = input.read(buffer)
            if (read <= 0) break
            digest.update(buffer, 0, read)
        }
    }
    return digest.digest().toHex()
}

private fun ByteArray.toHex(): String {
    val text = StringBuilder(size * 2)
    for (byte in this) text.append((byte.toInt() and 0xFF).toString(16).padStart(2, '0'))
    return text.toString()
}

/** The signing certificates of a package, as raw DER bytes. */
private fun certificateBytes(info: PackageInfo): List<ByteArray> =
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.P) {
            info.signingInfo?.apkContentsSigners?.map { it.toByteArray() }.orEmpty()
        } else {
            @Suppress("DEPRECATION") info.signatures?.map { it.toByteArray() }.orEmpty()
        }

/**
 * True when the downloaded APK carries the installed app's package name, the expected version code
 * and a signing certificate the installed app already trusts. This is what stops a tampered or
 * mirrored-over file from ever reaching the installer.
 */
internal fun apkMatchesInstalledApp(
        context: Context,
        apk: File,
        expectedVersionCode: Long
): Boolean {
    val manager = context.packageManager
    val installed =
            runCatching { manager.getPackageInfo(context.packageName, certificateFlags) }
                    .getOrNull()
                    ?: return false
    val archive = manager.getPackageArchiveInfo(apk.absolutePath, certificateFlags) ?: return false
    if (archive.packageName != context.packageName) return false
    if (packageVersionCode(archive) != expectedVersionCode) return false
    val trusted = certificateBytes(installed).map { sha256(it) }.toSet()
    val offered = certificateBytes(archive)
    return offered.isNotEmpty() && offered.all { sha256(it) in trusted }
}

private fun sha256(bytes: ByteArray): String =
        MessageDigest.getInstance("SHA-256").digest(bytes).toHex()

/** True when Android will let this app hand the APK to the system installer. */
internal fun canInstallPackages(context: Context): Boolean =
        context.packageManager.canRequestPackageInstalls()

/** The settings screen that grants the unknown-sources permission to this app. */
internal fun installPermissionIntent(context: Context): Intent =
        Intent(
                Settings.ACTION_MANAGE_UNKNOWN_APP_SOURCES,
                Uri.parse("package:${context.packageName}")
        )

/** Opens the system installer on a downloaded APK through the app's FileProvider. */
internal fun installApk(context: Context, apk: File) {
    val uri = FileProvider.getUriForFile(context, "${context.packageName}.fileprovider", apk)
    val intent =
            Intent(Intent.ACTION_VIEW)
                    .setDataAndType(uri, APK_MIME)
                    .addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
    if (context !is Activity) intent.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
    context.startActivity(intent)
}

/** A short, locale-neutral byte count for the download line. */
internal fun humanSize(bytes: Long): String =
        when {
            bytes <= 0L -> "0 MB"
            bytes >= 1_048_576L -> String.format(Locale.ROOT, "%.1f MB", bytes / 1_048_576.0)
            else -> String.format(Locale.ROOT, "%.0f KB", bytes / 1024.0)
        }
