package top.felineio.feline.android.utils

import androidx.compose.foundation.gestures.scrollBy
import androidx.compose.foundation.lazy.LazyListState
import kotlinx.coroutines.yield
import top.felineio.feline.android.LiveRow

/**
 * Bring the trailing edge of the last item into view.
 *
 * `scrollToItem(lastIndex)` aligns the item's top with the viewport top, which is wrong for a
 * long streaming answer or reasoning block taller than the screen: the viewport would sit on that
 * item's header instead of its bottom. The jump is therefore re-measured on every attempt, and
 * whatever overflow remains is scrolled off afterwards, so the actual bottom ends at the viewport's
 * bottom edge even when the item count moved between the request and the measurement.
 */
internal suspend fun LazyListState.scrollToEnd() {
  // A handful of attempts: the first jump and the overflow correction normally finish in two,
  // the rest cover an item count that changed under the jump (for instance the live rows being
  // replaced by the stored turns) without looping forever.
  repeat(4) {
    val info = layoutInfo
    val target = info.totalItemsCount - 1
    if (target < 0) return
    val last = info.visibleItemsInfo.lastOrNull() ?: return
    if (last.index == target) {
      val overflow = last.offset + last.size - info.viewportEndOffset
      if (overflow <= 0) return
      scrollBy(overflow.toFloat())
    } else {
      scrollToItem(target)
    }
    yield()
  }
}

/** The part of a live row that grows while it streams, for cheap follow-effect keys. */
internal fun LiveRow.visibleLength(): Int =
        when (this) {
          is LiveRow.Prompt -> text.length
          is LiveRow.Reasoning -> text.length
          is LiveRow.Text -> text.length
          is LiveRow.Compaction -> text.length
          is LiveRow.Tool -> text.length
        }
