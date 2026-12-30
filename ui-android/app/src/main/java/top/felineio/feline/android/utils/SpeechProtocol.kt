package top.felineio.feline.android.utils

import java.util.Base64
import org.json.JSONArray
import org.json.JSONObject

/**
 * Gemini's speech contract, kept free of Android types so it stays readable and easy to reason
 * about: a unary request under `v1beta/interactions` and a WAV clip in the last audio step of the
 * reply.
 */

internal const val SPEECH_DEFAULT_MODEL = "gemini-3.8-flash-lite-tts"
internal const val SPEECH_DEFAULT_VOICE = "Kore"
internal const val SPEECH_DEFAULT_STYLE = ""

/** One prebuilt Gemini voice and the one-word character it is meant to convey. */
internal data class SpeechVoice(val name: String, val character: String)

internal val SpeechVoices =
        listOf(
                SpeechVoice("Zephyr", "Bright"),
                SpeechVoice("Puck", "Upbeat"),
                SpeechVoice("Charon", "Informative"),
                SpeechVoice("Kore", "Firm"),
                SpeechVoice("Fenrir", "Excitable"),
                SpeechVoice("Leda", "Youthful"),
                SpeechVoice("Orus", "Firm"),
                SpeechVoice("Aoede", "Breezy"),
                SpeechVoice("Callirrhoe", "Easy-going"),
                SpeechVoice("Autonoe", "Bright"),
                SpeechVoice("Enceladus", "Breathy"),
                SpeechVoice("Iapetus", "Clear"),
                SpeechVoice("Umbriel", "Easy-going"),
                SpeechVoice("Algieba", "Smooth"),
                SpeechVoice("Despina", "Smooth"),
                SpeechVoice("Erinome", "Clear"),
                SpeechVoice("Algenib", "Gravelly"),
                SpeechVoice("Rasalgethi", "Informative"),
                SpeechVoice("Laomedeia", "Upbeat"),
                SpeechVoice("Achernar", "Soft"),
                SpeechVoice("Alnilam", "Firm"),
                SpeechVoice("Schedar", "Even"),
                SpeechVoice("Gacrux", "Mature"),
                SpeechVoice("Pulcherrima", "Forward"),
                SpeechVoice("Achird", "Friendly"),
                SpeechVoice("Zubenelgenubi", "Casual"),
                SpeechVoice("Vindemiatrix", "Gentle"),
                SpeechVoice("Sadachbia", "Lively"),
                SpeechVoice("Sadaltager", "Knowledgeable"),
                SpeechVoice("Sulafat", "Warm")
        )

/** Failure in the speech exchange itself, with a message meant for the reader. */
internal class SpeechProtocolException(message: String) : Exception(message)

/** The JSON body of one unary speak request. */
internal fun speechRequestBody(model: String, text: String, voice: String, style: String): String {
    val content = JSONObject().put("type", "text").put("text", text)
    val styleValue = style.trim()
    if (styleValue.isNotEmpty()) {
        content.put(
                "annotations",
                JSONArray().put(
                        JSONObject().put("type", "speech_metadata").put("style", styleValue)
                )
        )
    }
    val input = JSONObject().put("type", "user_input").put("content", JSONArray().put(content))
    val generation =
            JSONObject().put(
                    "speech_config",
                    JSONArray().put(JSONObject().put("voice", voice.trim().ifEmpty { SPEECH_DEFAULT_VOICE }))
            )
    return JSONObject()
            .put("model", model.trim().ifEmpty { SPEECH_DEFAULT_MODEL })
            .put("input", JSONArray().put(input))
            .put("response_format", JSONObject().put("type", "audio"))
            .put("generation_config", generation)
            .toString()
}

/**
 * Pulls the finished WAV out of a reply: base64 in the last `audio` step.
 *
 * The documented shape is `steps[] → content[] → type == "audio"`, but the audio step is the
 * only thing that matters, so any nested audio payload is accepted and the last one wins. A
 * reply with no audio is reported with the provider's own `error` message when there is one.
 */
internal fun speechAudioFromResponse(body: String): ByteArray {
    val root =
            runCatching { JSONObject(body) }
                    .getOrElse {
                        throw SpeechProtocolException(
                                "The speech service sent a reply that was not JSON."
                        )
                    }
    val payloads = mutableListOf<String>()
    collectAudio(root, payloads)
    val data = payloads.lastOrNull() ?: throw SpeechProtocolException(speechMessage(root, body))
    val audio =
            runCatching { Base64.getMimeDecoder().decode(data) }
                    .getOrElse { throw SpeechProtocolException("The speech reply held no audio data.") }
    if (!startsWithRiff(audio)) {
        throw SpeechProtocolException("The speech service did not return a WAV clip.")
    }
    return audio
}

/** A short, readable account of a provider error reply. */
internal fun speechErrorMessage(status: Int, body: String): String {
    val root = runCatching { JSONObject(body) }.getOrNull()
    val detail = root?.let { speechDetail(it) }.orEmpty().trim()
    if (detail.isNotEmpty()) return "HTTP $status: $detail"
    val snippet = body.trim().take(200)
    return "HTTP $status: " + (snippet.ifEmpty { "the reply was empty." })
}

private fun speechMessage(root: JSONObject, body: String): String {
    val detail = speechDetail(root).trim()
    if (detail.isNotEmpty()) return detail
    val snippet = body.trim().take(200)
    return "The speech service returned no audio." +
            (if (snippet.isEmpty()) "" else " Reply: $snippet")
}

/** The provider's `error.message`, whether it nests one object or a list. */
private fun speechDetail(root: JSONObject): String {
    val error = root.optJSONObject("error")
    if (error != null) {
        val message = error.optString("message").trim()
        if (message.isNotEmpty()) return message
    }
    val list = root.optJSONArray("errors")
    if (list != null && list.length() > 0) {
        val first = list.optJSONObject(0)
        val message = first?.optString("message").orEmpty().trim()
        if (message.isNotEmpty()) return message
    }
    return ""
}

private fun collectAudio(node: Any?, out: MutableList<String>) {
    when (node) {
        is JSONObject -> {
            if (node.optString("type") == "audio") {
                val data = node.optString("data").trim()
                if (data.isNotEmpty()) out.add(data)
                return
            }
            val keys = node.keys()
            while (keys.hasNext()) collectAudio(node.opt(keys.next()), out)
        }
        is JSONArray -> for (index in 0 until node.length()) collectAudio(node.opt(index), out)
        is String ->
                if (node.startsWith("data:audio/")) out.add(node.substringAfter(',', "").trim())
    }
}

private fun startsWithRiff(audio: ByteArray): Boolean =
        audio.size >= 12 &&
                audio[0] == 'R'.code.toByte() &&
                audio[1] == 'I'.code.toByte() &&
                audio[2] == 'F'.code.toByte() &&
                audio[3] == 'F'.code.toByte() &&
                audio[8] == 'W'.code.toByte() &&
                audio[9] == 'A'.code.toByte() &&
                audio[10] == 'V'.code.toByte() &&
                audio[11] == 'E'.code.toByte()
