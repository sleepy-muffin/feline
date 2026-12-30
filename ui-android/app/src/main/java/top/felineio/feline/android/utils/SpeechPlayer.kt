package top.felineio.feline.android.utils

import android.content.Context
import android.media.AudioAttributes
import android.media.AudioFocusRequest
import android.media.AudioManager
import android.media.MediaPlayer
import java.io.File
import java.io.IOException
import java.util.concurrent.atomic.AtomicBoolean
import kotlin.coroutines.resume
import kotlin.coroutines.resumeWithException
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Deferred
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.async
import kotlinx.coroutines.cancel
import kotlinx.coroutines.launch
import kotlinx.coroutines.suspendCancellableCoroutine

/**
 * Speaks one message, one cached clip at a time.
 *
 * The next clip is synthesized while the current one plays, so a long reply does not pause at
 * every paragraph. Playback holds transient audio focus: another app's sound stops it, and it
 * never keeps talking after the reader leaves the chat, sends a new prompt, or puts the phone
 * away (the caller stops it at those moments). Nothing here runs in the background as a service.
 */
internal class SpeechPlayer(context: Context) {
    private val appContext = context.applicationContext
    private val audio = appContext.getSystemService(AudioManager::class.java)
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)

    private var job: Job? = null
    private var player: MediaPlayer? = null
    private var focus: AudioFocusRequest? = null
    /** The reading in progress, so a user stop can end the screen's state too. */
    private var onFinished: (() -> Unit)? = null
    /** A reading is live only while its own generation is current. */
    private var generation = 0
    /** Kept in step with the callbacks, so callers can refuse a second reading at once. */
    @Volatile private var running = false

    /** True while a reading is being prepared or played; callers refuse a second one. */
    val busy: Boolean
        get() = running

    /** Starts speaking [text], replacing any reading already in progress. */
    fun play(
            settings: SpeechSettings,
            text: String,
            nothingToRead: String,
            onStarted: () -> Unit,
            onFinished: () -> Unit,
            onEmpty: (String) -> Unit,
            onError: (String) -> Unit
    ) {
        cancelQuietly()
        val run = generation
        running = true
        this.onFinished = onFinished
        job =
                scope.launch {
                    try {
                        val chunks = chunkForSpeech(speakableText(text))
                        if (chunks.isEmpty()) {
                            empty(run, nothingToRead, onEmpty)
                            return@launch
                        }
                        // A clip is fetched as a `Result`, so a failed prefetch is never an
                        // unobserved child failure — it is surfaced only when it is awaited, and
                        // a request that fails in the background cannot end the app.
                        var ready: Deferred<Result<File>> =
                                async(Dispatchers.IO) {
                                    runCatching { speechClip(appContext, settings, chunks[0]) }
                                }
                        var began = false
                        for (index in chunks.indices) {
                            val clip = ready.await().getOrThrow()
                            // The next clip is already being fetched while this one is heard.
                            val next =
                                    if (index + 1 < chunks.size)
                                            async(Dispatchers.IO) {
                                                runCatching {
                                                    speechClip(appContext, settings, chunks[index + 1])
                                                }
                                            }
                                    else null
                            if (!began) {
                                began = true
                                requestFocus()
                                onStarted()
                            }
                            playClip(clip)
                            ready = next ?: break
                        }
                        complete(run)
                    } catch (cancel: CancellationException) {
                        throw cancel
                    } catch (failure: Throwable) {
                        fail(run, failure.message ?: "Playback failed.", onError)
                    } finally {
                        abandonFocus()
                    }
                }
    }

    /** Stops speaking at once; the screen is told through the reading's own end callback. */
    fun stop() {
        val callback = onFinished
        cancelQuietly()
        callback?.invoke()
    }

    /** Ends the lifetime of this player: no reading survives the chat screen's disposal. */
    fun release() {
        stop()
        scope.cancel()
    }

    private fun complete(run: Int) {
        if (run != generation) return
        running = false
        val callback = onFinished
        onFinished = null
        callback?.invoke()
    }

    private fun fail(run: Int, message: String, onError: (String) -> Unit) {
        if (run != generation) return
        running = false
        onFinished = null
        onError(message)
    }

    /** Nothing speakable was left after the markup was stripped; not a request failure. */
    private fun empty(run: Int, message: String, onEmpty: (String) -> Unit) {
        if (run != generation) return
        running = false
        onFinished = null
        onEmpty(message)
    }

    /** Cancels a reading without firing its end callback, for a fresh start or a silent stop. */
    private fun cancelQuietly() {
        generation++
        running = false
        onFinished = null
        job?.cancel()
        job = null
        releasePlayer()
        abandonFocus()
    }

    private suspend fun playClip(clip: File) {
        val media = MediaPlayer()
        player = media
        try {
            media.setAudioAttributes(
                    AudioAttributes.Builder()
                            .setUsage(AudioAttributes.USAGE_MEDIA)
                            .setContentType(AudioAttributes.CONTENT_TYPE_SPEECH)
                            .build()
            )
            media.setDataSource(clip.absolutePath)
            suspendCancellableCoroutine<Unit> { continuation ->
                val resumed = AtomicBoolean(false)
                fun finish(error: Throwable?) {
                    if (!resumed.compareAndSet(false, true)) return
                    if (error == null) continuation.resume(Unit)
                    else continuation.resumeWithException(error)
                }
                media.setOnPreparedListener {
                    it.setOnPreparedListener(null)
                    runCatching { it.start() }.onFailure { failure -> finish(failure) }
                }
                media.setOnCompletionListener { finish(null) }
                media.setOnErrorListener { _, what, extra ->
                    finish(IOException("The clip could not be played ($what/$extra)."))
                    true
                }
                continuation.invokeOnCancellation { runCatching { media.stop() } }
                runCatching { media.prepareAsync() }.onFailure { finish(it) }
            }
        } finally {
            // A stop from another thread may already have taken this player down.
            if (player === media) {
                player = null
                runCatching { media.reset() }
                runCatching { media.release() }
            }
        }
    }

    private fun releasePlayer() {
        val media = player ?: return
        player = null
        runCatching { media.stop() }
        runCatching { media.reset() }
        runCatching { media.release() }
    }

    private fun requestFocus() {
        val manager = audio ?: return
        val attributes =
                AudioAttributes.Builder()
                        .setUsage(AudioAttributes.USAGE_MEDIA)
                        .setContentType(AudioAttributes.CONTENT_TYPE_SPEECH)
                        .build()
        val request =
                AudioFocusRequest.Builder(AudioManager.AUDIOFOCUS_GAIN_TRANSIENT)
                        .setAudioAttributes(attributes)
                        .setWillPauseWhenDucked(false)
                        .setOnAudioFocusChangeListener { change ->
                            if (change == AudioManager.AUDIOFOCUS_LOSS ||
                                            change == AudioManager.AUDIOFOCUS_LOSS_TRANSIENT
                            ) {
                                scope.launch { stop() }
                            }
                        }
                        .build()
        focus = request
        runCatching { manager.requestAudioFocus(request) }
    }

    private fun abandonFocus() {
        val request = focus ?: return
        focus = null
        runCatching { audio?.abandonAudioFocusRequest(request) }
    }
}
