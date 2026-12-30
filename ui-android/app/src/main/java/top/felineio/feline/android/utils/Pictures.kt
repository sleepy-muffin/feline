package top.felineio.feline.android.utils

import java.util.concurrent.atomic.AtomicReference
import uniffi.feline_ffi.FelineStore
import uniffi.feline_ffi.Picture

/**
 * The pictures this stream added since [mark], and advance it past them.
 *
 * A turn stores a `view_picture` capture before it reports the result, so a live row can show the
 * picture while the turn is still streaming instead of waiting for the end-of-turn reload. Only
 * `view_picture` produces pictures, so callers check the tool name first and the store is not read
 * for any other result.
 *
 * A `null` mark means the newest picture id could not be read when the turn began: then nothing is
 * claimed live, and the ordinary reload shows the picture once the turn ends.
 */
internal fun streamedPictures(
        store: FelineStore,
        chatId: Long,
        mark: AtomicReference<Long?>
): List<Picture> {
    val from = mark.get() ?: return emptyList()
    val stored = runCatching { store.loadPictures(chatId) }.getOrDefault(emptyList())
    val fresh = stored.filter { it.id > from }
    if (fresh.isNotEmpty()) mark.set(fresh.maxOf { it.id })
    return fresh
}
