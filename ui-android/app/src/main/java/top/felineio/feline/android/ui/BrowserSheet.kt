package top.felineio.feline.android.ui

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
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
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.ime
import androidx.compose.foundation.layout.navigationBars
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.union
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.viewinterop.AndroidView

/**
 * The app's own page, on screen while the model needs a person.
 *
 * The model browses in this WebView, but normally nothing of it is drawn: the page is a means to read
 * text, not something the reader should watch. Two exceptions lower the page into view: a bot check,
 * which only a person can pass, and the reader's own **Show the browser** in the chat menu. A sheet
 * that opened itself goes away by itself once the page is readable; one the reader opened stays until
 * they close it.
 *
 * Closing never stops the model: **Close**, and Back with it, only puts the page away, and the call
 * keeps running unwatched. **Dismiss** is the one button that lets a blocked call go, so an
 * accidental close can never waste a request. It is disabled whenever no check is on screen, which
 * includes the moment the reader has just passed one.
 *
 * The page stays in the view tree even while the sheet is hidden. A WebView that has no window may
 * defer its loading, and the model reads pages it is never shown; one dp of invisible surface is a
 * cheap price for a page that always loads.
 */
@Composable
internal fun BrowserSheet(host: BrowserHost, theme: AppTheme) {
  // Before the first browse there is nothing to keep alive, so no WebView is built at startup.
  if (!host.hasPage) return
  val visible = host.sheetVisible
  val check = host.checkOnScreen
  val context = LocalContext.current
  val address = host.pageAddress
  // Dim the app underneath and swallow touches, so a stray tap does not scroll or press the page
  // that the sheet is covering. Tapping outside deliberately does nothing: a check is not something
  // to dismiss by accident while the model is waiting.
  val interaction = remember { MutableInteractionSource() }
  Box(Modifier.fillMaxSize()) {
    if (visible) {
      // Back only puts the page away, exactly as **Close** does, so a gesture can never
      // cancel a call the model is waiting on. A check is let go only by its own button.
      BackHandler { host.hide() }
      Box(
              Modifier.fillMaxSize()
                      .background(Color.Black.copy(alpha = if (theme.dark) 0.42f else 0.24f))
                      .clickable(
                              interactionSource = interaction,
                              indication = null,
                              onClick = {}
                      )
      )
    }
    Surface(
            color = theme.surface,
            shape = RoundedCornerShape(topStart = 18.dp, topEnd = 18.dp),
            modifier =
                    Modifier.align(Alignment.BottomCenter)
                            .fillMaxWidth()
                            .then(
                                    if (visible) Modifier.fillMaxHeight(0.7f)
                                    else Modifier.size(1.dp).alpha(0f)
                            )
    ) {
      Column(
              Modifier.fillMaxSize()
                      .windowInsetsPadding(
                              WindowInsets.navigationBars.union(WindowInsets.ime)
                      )
      ) {
        if (visible) {
          Column(Modifier.fillMaxWidth().padding(start = 18.dp, top = 14.dp, end = 18.dp)) {
            Text(
                    tr(if (check) "A security check needs you" else "Showing the page"),
                    color = theme.ink,
                    fontFamily =
                            if (theme.manuscript || theme.playful) theme.displayFamily else null,
                    fontSize = 16.sp,
                    fontWeight = FontWeight.SemiBold,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis
            )
            Spacer(Modifier.height(3.dp))
            Text(
                    if (check)
                            tr(
                                    "The model is waiting for this page. Solve the check below, or let it go."
                            )
                    else tr("The model is browsing this page. Close it when you are done."),
                    color = theme.muted,
                    fontSize = 11.sp
            )
            if (address.isNotEmpty()) {
              Text(
                      address,
                      color = theme.muted,
                      fontSize = 10.sp,
                      maxLines = 1,
                      overflow = TextOverflow.Ellipsis
              )
            }
          }
          HorizontalDivider(color = theme.line, modifier = Modifier.padding(top = 10.dp))
        }
        AndroidView(
                factory = { host.view(context) },
                modifier =
                        Modifier.fillMaxWidth()
                                .then(
                                        if (visible) Modifier.weight(1f) else Modifier.size(1.dp)
                                )
        )
        if (visible) {
          HorizontalDivider(color = theme.line)
          Row(
                  Modifier.fillMaxWidth().padding(horizontal = 10.dp, vertical = 4.dp),
                  horizontalArrangement = Arrangement.End,
                  verticalAlignment = Alignment.CenterVertically
          ) {
            // Dismiss lets a blocked call go, so it is live only while a check is on screen; the
            // moment the reader passes the check it goes quiet, with nothing left to give up.
            TextButton(
                    onClick = { host.dismissCheck() },
                    enabled = check,
                    content = {
                      Text(
                              tr("Dismiss"),
                              color = if (check) theme.ink else theme.muted.copy(alpha = 0.45f),
                              fontSize = 13.sp
                      )
                    }
            )
            Spacer(Modifier.width(3.dp))
            TextButton(
                    onClick = { host.reload() },
                    content = { Text(tr("Reload"), color = theme.accent, fontSize = 13.sp) }
            )
            Spacer(Modifier.width(3.dp))
            TextButton(
                    onClick = { host.reset() },
                    content = { Text(tr("Reset"), color = theme.muted, fontSize = 13.sp) }
            )
            Spacer(Modifier.width(3.dp))
            TextButton(
                    onClick = { host.hide() },
                    content = { Text(tr("Close"), color = theme.muted, fontSize = 13.sp) }
            )
          }
        }
      }
    }
  }
}
