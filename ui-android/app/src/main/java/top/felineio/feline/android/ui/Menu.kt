package top.felineio.feline.android.ui

import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.material3.DropdownMenu
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.unit.Density

/**
 * A [DropdownMenu] whose items follow *Interface text size*.
 *
 * A menu is a popup, and a popup is a Compose root of its own: [androidx.compose.ui.window.Popup]
 * builds a `PopupLayout` (an `AbstractComposeView`) from the activity's context, so the popup
 * derives [LocalDensity] from `Resources.displayMetrics` and ignores whatever density is provided
 * *around* the menu. The interface scale therefore has to be restored inside the popup, over the
 * items themselves.
 *
 * The whole item scales, not only its label: the popup is given a larger `density` factor, so
 * `Dp` (row height, padding, menu width) and `Sp` (label text) grow together by the same
 * multiplier. Scaling only `fontScale` would have enlarged the words while leaving the tap target
 * cramped.
 */
@Composable
internal fun ScaledDropdownMenu(
        expanded: Boolean,
        onDismissRequest: () -> Unit,
        content: @Composable ColumnScope.() -> Unit
) {
    DropdownMenu(expanded = expanded, onDismissRequest = onDismissRequest) {
        val context = LocalContext.current
        val metrics = context.resources.displayMetrics
        val fontScale = context.resources.configuration.fontScale
        val scale = uiScale()
        CompositionLocalProvider(
                LocalDensity provides Density(metrics.density * scale, fontScale)
        ) {
            content()
        }
    }
}
