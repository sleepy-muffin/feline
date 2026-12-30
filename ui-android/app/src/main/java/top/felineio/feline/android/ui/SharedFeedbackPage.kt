package top.felineio.feline.android.ui

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.font.FontStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp

internal data class SharedFeedback(val added: List<String>, val failed: List<String>)

@Composable
internal fun SharedFeedbackPage(feedback: SharedFeedback, theme: AppTheme, onDone: () -> Unit) {
    val title =
            when {
                feedback.added.isEmpty() -> tr("Could not add files")
                feedback.added.size == 1 -> tr("File added")
                else -> tr("Files added")
            }
    Box(Modifier.fillMaxSize()) {
        if (theme.manuscript || theme.playful) PaperPage(theme)
        Column(
                Modifier.fillMaxSize()
                        .then(
                                if (theme.manuscript || theme.playful) Modifier
                                else Modifier.background(theme.canvas)
                        )
                        .windowInsetsPadding(WindowInsets.displayCutout)
                        .windowInsetsPadding(WindowInsets.navigationBars.union(WindowInsets.ime))
        ) {
            Row(
                    Modifier.fillMaxWidth().height(60.dp).padding(horizontal = 20.dp),
                    verticalAlignment = Alignment.CenterVertically
            ) {
                Text(
                        title,
                        color = theme.ink,
                        fontFamily =
                                if (theme.manuscript || theme.playful) theme.displayFamily
                                else null,
                        fontSize =
                                if (theme.manuscript) 22.sp
                                else if (theme.playful) 21.sp else 19.sp,
                        fontWeight = if (theme.playful) FontWeight.Normal else FontWeight.SemiBold
                )
            }
            if (theme.manuscript) OrnamentRule(theme, Modifier.padding(top = 2.dp))
            else if (theme.playful) BlossomRule(theme, Modifier.padding(top = 2.dp))
            else HorizontalDivider(color = theme.accent.copy(alpha = 0.35f))
            Column(
                    Modifier.weight(1f).verticalScroll(rememberScrollState()).padding(20.dp),
                    verticalArrangement = Arrangement.spacedBy(16.dp)
            ) {
                val message =
                        if (feedback.added.isNotEmpty()) {
                            if (feedback.added.size == 1)
                                    tr(
                                            "The file has been put into the private workspace directory of the application. The model can access them if the profile provides the relevant files. (You can change the profiles in thread settings, the one opened on the right-top in a thread view (the screen you talk to the model).)"
                                    )
                            else
                                    tr(
                                            "The files have been put into the private workspace directory of the application. The model can access them if the profile provides the relevant files. (You can change the profiles in thread settings, the one opened on the right-top in a thread view (the screen you talk to the model).)"
                                    )
                        } else {
                            tr(
                                    "The shared file could not be added to the private workspace directory of the application."
                            )
                        }
                Text(
                        message,
                        color = theme.bodyInk,
                        fontFamily = chatFontFamily(),
                        fontStyle = if (chatFontItalic()) FontStyle.Italic else null,
                        fontSize = if (theme.manuscript) 15.sp else 14.sp,
                        lineHeight = if (theme.manuscript) 25.sp else 22.sp
                )
                if (feedback.added.isNotEmpty()) {
                    Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                        feedback.added.forEach { name ->
                            val shape = RoundedCornerShape(if (theme.manuscript) 2.dp else 10.dp)
                            Row(
                                    Modifier.fillMaxWidth()
                                            .clip(shape)
                                            .background(
                                                    if (theme.manuscript) Color.Transparent
                                                    else theme.surface
                                            )
                                            .then(
                                                    if (theme.playful)
                                                            Modifier.border(
                                                                    1.dp,
                                                                    theme.line.copy(alpha = 0.8f),
                                                                    shape
                                                            )
                                                    else Modifier
                                            )
                                            .padding(horizontal = 12.dp, vertical = 10.dp),
                                    verticalAlignment = Alignment.CenterVertically
                            ) {
                                Text(
                                        when {
                                            theme.manuscript -> "\u2767"
                                            theme.playful -> "\u2740"
                                            else -> "\u2022"
                                        },
                                        color = theme.accent,
                                        fontFamily =
                                                if (theme.playful) theme.playfulFamily else null,
                                        fontSize = 13.sp,
                                        modifier = Modifier.padding(end = 10.dp)
                                )
                                Text(
                                        name,
                                        color = theme.ink,
                                        fontFamily =
                                                if (theme.playful) theme.playfulFamily else null,
                                        fontSize = 14.sp,
                                        fontWeight = FontWeight.Medium,
                                        maxLines = 1
                                )
                            }
                        }
                    }
                }
                if (feedback.failed.isNotEmpty()) {
                    Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
                        Text(
                                tr("Could not add:"),
                                color = theme.danger,
                                fontSize = 12.sp,
                                fontWeight = FontWeight.SemiBold
                        )
                        feedback.failed.forEach { reason ->
                            Text(reason, color = theme.muted, fontSize = 12.sp, lineHeight = 18.sp)
                        }
                    }
                }
            }
            SealButton(
                    tr("Continue"),
                    theme,
                    Modifier.fillMaxWidth().padding(horizontal = 20.dp, vertical = 16.dp)
            ) { onDone() }
        }
    }
}
