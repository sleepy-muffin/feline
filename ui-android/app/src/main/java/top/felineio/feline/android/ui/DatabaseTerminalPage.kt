package top.felineio.feline.android.ui

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp

/**
 * A plain SQL console over the app's own database. Typing is free-form, Execute runs the whole
 * script in one go (the report is printed below), and everything is monospaced so columns line up
 * like a terminal. This is a debugging surface, so nothing here is guarded by the core beyond the
 * statement splitter.
 */
@Composable
internal fun DatabaseTerminalPage(theme: AppTheme, onExecute: (String) -> String) {
    var sql by remember { mutableStateOf("") }
    var result by remember { mutableStateOf("") }
    Column(
            Modifier.fillMaxSize().padding(16.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp)
    ) {
        Text(
                tr(
                        "Run SQL against the app's database. This is a debug tool: changes are applied immediately and cannot be undone."
                ),
                color = theme.muted,
                fontSize = 12.sp,
                lineHeight = 17.sp
        )
        OutlinedTextField(
                value = sql,
                onValueChange = { sql = it },
                modifier = Modifier.fillMaxWidth().heightIn(min = 120.dp),
                textStyle =
                        MaterialTheme.typography.bodySmall.copy(
                                color = theme.ink,
                                fontFamily = FontFamily.Monospace
                        ),
                minLines = 4,
                maxLines = 8,
                placeholder = {
                    Text(
                            tr("SELECT ..."),
                            color = theme.muted,
                            fontFamily = FontFamily.Monospace,
                            fontSize = 12.sp
                    )
                },
                shape = RoundedCornerShape(if (theme.manuscript) 2.dp else 13.dp),
                colors = fieldColors(theme)
        )
        Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.End) {
            Button(
                    onClick = { result = onExecute(sql) },
                    enabled = sql.isNotBlank(),
                    colors =
                            ButtonDefaults.buttonColors(
                                    containerColor = theme.accent,
                                    contentColor = theme.accentInk,
                                    disabledContainerColor = theme.surfaceHigh,
                                    disabledContentColor = theme.muted
                            )
            ) { Text(tr("Execute")) }
        }
        Box(
                Modifier.fillMaxWidth()
                        .weight(1f)
                        .clip(RoundedCornerShape(if (theme.manuscript) 2.dp else 12.dp))
                        .background(theme.surface)
                        .padding(12.dp)
        ) {
            SelectionContainer {
                Text(
                        result.ifBlank { tr("The result appears here.") },
                        color = if (result.isBlank()) theme.muted else theme.bodyInk,
                        fontFamily = FontFamily.Monospace,
                        fontSize = 12.sp,
                        lineHeight = 17.sp,
                        modifier = Modifier.fillMaxSize().verticalScroll(rememberScrollState())
                )
            }
        }
    }
}
