package top.felineio.feline.android.utils

import android.content.Context
import java.io.File
import java.io.IOException
import java.net.HttpURLConnection
import java.net.URL
import java.security.MessageDigest

/**
 * Reading a reply aloud through Gemini's text-to-speech.
 *
 * The configuration lives beside the theme and the fonts in the `composer` preferences, not in a
 * provider preset: speech is a separate service with its own key, and a reader should not have to
 * edit their chat preset to hear a message. Every clip is cached by content, so listening twice
 * is free and the same paragraph is never billed twice.
 */

internal const val SPEECH_BASE_URL_KEY = "speech_base_url"
internal const val SPEECH_API_KEY_KEY = "speech_api_key"
internal const val SPEECH_MODEL_KEY = "speech_model"
internal const val SPEECH_VOICE_KEY = "speech_voice"
internal const val SPEECH_STYLE_KEY = "speech_style"

internal const val SPEECH_DEFAULT_BASE_URL = "https://generativelanguage.googleapis.com/v1beta"
internal const val SPEECH_CONNECT_TIMEOUT_MS = 10_000
internal const val SPEECH_READ_TIMEOUT_MS = 60_000
private const val SPEECH_CACHE_FILES = 40
private const val SPEECH_CACHE_BYTES = 64L * 1024L * 1024L

internal data class SpeechSettings(
        val baseUrl: String = SPEECH_DEFAULT_BASE_URL,
        val apiKey: String = "",
        val model: String = SPEECH_DEFAULT_MODEL,
        val voice: String = SPEECH_DEFAULT_VOICE,
        val style: String = SPEECH_DEFAULT_STYLE
) {
    val configured: Boolean
        get() = apiKey.isNotBlank()
}

internal fun loadSpeechSettings(context: Context): SpeechSettings {
    val prefs = context.getSharedPreferences("composer", Context.MODE_PRIVATE)
    return SpeechSettings(
            baseUrl = prefs.getString(SPEECH_BASE_URL_KEY, SPEECH_DEFAULT_BASE_URL)
                    ?.trim()
                    ?.ifEmpty { SPEECH_DEFAULT_BASE_URL } ?: SPEECH_DEFAULT_BASE_URL,
            apiKey = prefs.getString(SPEECH_API_KEY_KEY, "").orEmpty().trim(),
            model = prefs.getString(SPEECH_MODEL_KEY, SPEECH_DEFAULT_MODEL)
                    ?.trim()
                    ?.ifEmpty { SPEECH_DEFAULT_MODEL } ?: SPEECH_DEFAULT_MODEL,
            voice = prefs.getString(SPEECH_VOICE_KEY, SPEECH_DEFAULT_VOICE)
                    ?.trim()
                    ?.ifEmpty { SPEECH_DEFAULT_VOICE } ?: SPEECH_DEFAULT_VOICE,
            style = prefs.getString(SPEECH_STYLE_KEY, SPEECH_DEFAULT_STYLE).orEmpty().trim()
    )
}

internal fun saveSpeechSettings(context: Context, settings: SpeechSettings) {
    context.getSharedPreferences("composer", Context.MODE_PRIVATE)
            .edit()
            .putString(SPEECH_BASE_URL_KEY, settings.baseUrl.trim())
            .putString(SPEECH_API_KEY_KEY, settings.apiKey.trim())
            .putString(SPEECH_MODEL_KEY, settings.model.trim())
            .putString(SPEECH_VOICE_KEY, settings.voice.trim())
            .putString(SPEECH_STYLE_KEY, settings.style.trim())
            .apply()
}

/** `…/interactions` for a base URL that may or may not already name the version path. */
internal fun speechEndpoint(baseUrl: String): String {
    val base = baseUrl.trim().trimEnd('/').ifEmpty { SPEECH_DEFAULT_BASE_URL }
    return "$base/interactions"
}

/** One speak request; the reply is a complete WAV clip. Blocking, so callers use IO. */
internal fun synthesizeSpeech(settings: SpeechSettings, text: String): ByteArray {
    val body = speechRequestBody(settings.model, text, settings.voice, settings.style)
    val url =
            runCatching { URL(speechEndpoint(settings.baseUrl)) }
                    .getOrElse { throw IOException("The speech base URL is not valid.") }
    val connection =
            (url.openConnection() as? HttpURLConnection)
                    ?: throw IOException("The speech base URL is not an HTTP endpoint.")
    try {
        connection.requestMethod = "POST"
        connection.doOutput = true
        connection.connectTimeout = SPEECH_CONNECT_TIMEOUT_MS
        connection.readTimeout = SPEECH_READ_TIMEOUT_MS
        connection.setRequestProperty("Content-Type", "application/json")
        connection.setRequestProperty("x-goog-api-key", settings.apiKey)
        connection.outputStream.use { it.write(body.toByteArray(Charsets.UTF_8)) }
        val status = connection.responseCode
        val reply =
                (if (status in 200..299) connection.inputStream else connection.errorStream)
                        ?.use { it.readBytes().toString(Charsets.UTF_8) }
                        .orEmpty()
        if (status !in 200..299) throw IOException(speechErrorMessage(status, reply))
        return speechAudioFromResponse(reply)
    } finally {
        connection.disconnect()
    }
}

/**
 * The cached clip for [text], synthesized only when it is not already on disk.
 *
 * The key covers every input that changes the sound, so changing the voice or the style naturally
 * produces a different file instead of replaying the old voice.
 */
internal suspend fun speechClip(
        context: Context,
        settings: SpeechSettings,
        text: String
): File {
    val directory = speechCacheDir(context)
    val file = File(directory, speechCacheKey(settings, text) + ".wav")
    if (file.isFile && file.length() > 0) {
        file.setLastModified(System.currentTimeMillis())
        return file
    }
    val audio = synthesizeSpeech(settings, text)
    val temporary = File(directory, file.name + ".part")
    runCatching { temporary.writeBytes(audio) }
            .onFailure {
                temporary.delete()
                throw IOException("Could not save the speech clip: ${it.message}")
            }
    if (!temporary.renameTo(file)) {
        temporary.delete()
        throw IOException("Could not save the speech clip.")
    }
    pruneSpeechCache(directory)
    return file
}

internal fun speechCacheDir(context: Context): File =
        File(context.cacheDir, "speech").apply { if (!isDirectory) mkdirs() }

internal fun speechCacheKey(settings: SpeechSettings, text: String): String {
    val digest = MessageDigest.getInstance("SHA-256")
    val material =
            listOf(settings.model, settings.voice, settings.style, text).joinToString("\u0000")
    return digest.digest(material.toByteArray(Charsets.UTF_8))
            .joinToString("") { "%02x".format(it) }
}

/** Keeps the newest [SPEECH_CACHE_FILES] clips and the whole cache under [SPEECH_CACHE_BYTES]. */
internal fun pruneSpeechCache(directory: File) {
    val files = directory.listFiles()?.filter { it.isFile } ?: return
    var total = 0L
    files.sortedByDescending { it.lastModified() }.forEachIndexed { index, file ->
        total += file.length()
        if (index >= SPEECH_CACHE_FILES || total > SPEECH_CACHE_BYTES) file.delete()
    }
}
