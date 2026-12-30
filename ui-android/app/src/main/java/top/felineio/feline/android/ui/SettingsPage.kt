package top.felineio.feline.android.ui

import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Check
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.font.FontStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.input.OffsetMapping
import androidx.compose.ui.text.input.PasswordVisualTransformation
import androidx.compose.ui.text.input.TransformedText
import androidx.compose.ui.text.input.VisualTransformation
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import top.felineio.feline.android.utils.*
import uniffi.feline_ffi.*

@OptIn(ExperimentalFoundationApi::class)
@Composable
internal fun SettingsScreen(
        theme: AppTheme,
        version: String,
        active: UInt,
        presets: List<ProviderPreset>,
        onActiveChange: (UInt) -> Unit,
        onSavePresets: (List<ProviderPreset>) -> Unit,
        onThemeSelected: (String) -> Unit,
        onDirtyChange: (Boolean) -> Unit,
        onDeleteAllThreads: () -> Unit,
        onExportDatabase: () -> Unit,
        onImportDatabase: () -> Unit,
        onOpenDatabaseTerminal: () -> Unit,
        onTestVoice: (SpeechSettings) -> Unit,
        onDone: () -> Unit
) {
    // The theme and the chosen provider are staged: editing only changes local copies until Done is
    // pressed (with the theme previewing live). Preset definitions themselves save immediately,
    // like
    // rules, so a half-edited provider is never applied by accident.
    val initialId = remember { theme.id }
    var selectedId by remember { mutableStateOf(theme.id) }
    val initialActive = remember {
        if (presets.isEmpty()) 0 else active.toInt().coerceIn(0, presets.lastIndex)
    }
    var selectedActive by remember { mutableStateOf(initialActive) }
    var savedActive by remember { mutableStateOf(active) }
    var editingPreset by remember { mutableStateOf<ProviderPreset?>(null) }
    var editingIsNew by remember { mutableStateOf(false) }
    var confirmDeleteAll by remember { mutableStateOf(false) }
    val dirty = selectedId != initialId || selectedActive.toUInt() != savedActive
    LaunchedEffect(dirty) { onDirtyChange(dirty) }
    Column(Modifier.fillMaxSize()) {
        Column(
                Modifier.weight(1f).verticalScroll(rememberScrollState()).padding(16.dp),
                verticalArrangement = Arrangement.spacedBy(14.dp)
        ) {
            SectionCard("Language", theme) {
                Text(
                        tr("Choose the language used by the interface."),
                        color = theme.muted,
                        fontSize = 12.sp,
                        lineHeight = 17.sp
                )
                LanguageChoice(theme)
            }
            SectionCard("Appearance", theme) {
                Text(
                        tr(
                                "Pick a palette. The app keeps this theme even when the system switches between light and dark."
                        ),
                        color = theme.muted,
                        fontSize = 12.sp,
                        lineHeight = 17.sp
                )
                ThemePicker(selectedId, { selectedId = it })
                Text(
                        tr(
                                "Script faces. Only the faces embedded in the app are offered — no system fonts."
                        ),
                        color = theme.muted,
                        fontSize = 12.sp,
                        lineHeight = 17.sp
                )
                FontChainChoice(theme)
                val settingsContext = LocalContext.current
                FontSizeChoice(
                        "Interface text size",
                        uiScale(),
                        { setUiScale(settingsContext, it) },
                        theme
                )
                FontSizeChoice(
                        "Chat text size",
                        chatScale(),
                        { setChatScale(settingsContext, it) },
                        theme
                )
            }
            SectionCard("Provider", theme) {
                Text(
                        tr(
                                "Each preset keeps its own endpoint, key, request limits and auto-compact settings. Choose one here; switching never asks you to retype anything."
                        ),
                        color = theme.muted,
                        fontSize = 12.sp,
                        lineHeight = 17.sp
                )
                if (presets.isEmpty()) {
                    Text(
                            tr("No provider presets yet. Add one to configure a connection."),
                            color = theme.muted,
                            fontSize = 12.sp,
                            lineHeight = 17.sp
                    )
                } else {
                    Text(
                            tr("Tap to use a preset; long-press to edit it."),
                            color = theme.muted,
                            fontSize = 11.sp,
                            lineHeight = 16.sp
                    )
                    Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                        presets.forEachIndexed { index, preset ->
                            val isSelected = index == selectedActive
                            Row(
                                    Modifier.fillMaxWidth()
                                            .clip(RoundedCornerShape(10.dp))
                                            .border(
                                                    1.dp,
                                                    if (isSelected) theme.accent else theme.line,
                                                    RoundedCornerShape(10.dp)
                                            )
                                            .combinedClickable(
                                                    onClick = { selectedActive = index },
                                                    onLongClick = {
                                                        editingIsNew = false
                                                        editingPreset = preset
                                                    }
                                            )
                                            .padding(horizontal = 12.dp, vertical = 10.dp),
                                    verticalAlignment = Alignment.CenterVertically
                            ) {
                                Icon(
                                        Icons.Default.Check,
                                        null,
                                        tint = if (isSelected) theme.accent else theme.line,
                                        modifier = Modifier.size(18.dp)
                                )
                                Spacer(Modifier.width(10.dp))
                                Column(Modifier.weight(1f)) {
                                    Text(
                                            preset.name.trim().ifBlank { tr("Untitled provider") },
                                            color = theme.ink,
                                            fontSize = 13.sp,
                                            fontWeight = FontWeight.Medium,
                                            maxLines = 1
                                    )
                                    Text(
                                            "${preset.model} · ${localizedApiKindLabel(preset.api)} · ${preset.baseUrl}",
                                            color = theme.muted,
                                            fontSize = 11.sp,
                                            maxLines = 1
                                    )
                                }
                            }
                        }
                    }
                }
                OutlinedButton(
                        onClick = {
                            editingIsNew = true
                            editingPreset = defaultPreset().copy(name = "")
                        }
                ) { Text(tr("Add provider")) }
            }
            SectionCard("Speech", theme) {
                SpeechCardBody(theme, onTestVoice)
            }
            SectionCard("Database", theme) {
                Text(
                        tr(
                                "These tools act directly on the app's database. They are meant for debugging; changes take effect at once and cannot be undone."
                        ),
                        color = theme.muted,
                        fontSize = 12.sp,
                        lineHeight = 17.sp
                )
                OutlinedButton(
                        onClick = onExportDatabase,
                        modifier = Modifier.fillMaxWidth()
                ) { Text(tr("Export database")) }
                OutlinedButton(
                        onClick = onImportDatabase,
                        modifier = Modifier.fillMaxWidth()
                ) { Text(tr("Import database")) }
                OutlinedButton(
                        onClick = { confirmDeleteAll = true },
                        modifier = Modifier.fillMaxWidth()
                ) { Text(tr("Delete all threads"), color = theme.danger) }
                OutlinedButton(
                        onClick = onOpenDatabaseTerminal,
                        modifier = Modifier.fillMaxWidth()
                ) { Text(tr("Database terminal")) }
            }
            UpdatesCard(theme)
            Text(
                    tr(
                            "Per-thread settings (instructions, rules, reply limits) stay in each chat. Open a chat and tap the gear to set them."
                    ),
                    color = theme.muted,
                    fontSize = 12.sp,
                    lineHeight = 17.sp
            )
            Text("Feline $version", color = theme.muted, fontSize = 11.sp, lineHeight = 16.sp)
        }
        SealButton(
                if (theme.manuscript) tr("Keep this palette") else tr("Done"),
                theme,
                modifier = Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 12.dp)
        ) {
            if (selectedId != initialId) onThemeSelected(selectedId)
            if (selectedActive.toUInt() != savedActive) {
                savedActive = selectedActive.toUInt()
                onActiveChange(savedActive)
            }
            onDirtyChange(false)
            onDone()
        }
    }
    if (confirmDeleteAll) {
        AlertDialog(
                onDismissRequest = { confirmDeleteAll = false },
                title = { Text(tr("Delete all threads?")) },
                text = {
                    Text(
                            tr(
                                    "This removes every conversation, including each message and its recorded usage, from the database. It cannot be undone."
                            )
                    )
                },
                confirmButton = {
                    TextButton(
                            onClick = {
                                confirmDeleteAll = false
                                onDeleteAllThreads()
                            }
                    ) { Text(tr("Delete"), color = theme.danger) }
                },
                dismissButton = {
                    TextButton(onClick = { confirmDeleteAll = false }) { Text(tr("Cancel")) }
                }
        )
    }
    val editing = editingPreset
    if (editing != null) {
        ProviderPresetEditor(
                preset = editing,
                theme = theme,
                onCancel = {
                    editingPreset = null
                    editingIsNew = false
                },
                onDelete =
                        if (editingIsNew) null
                        else {
                            {
                                val deletedIndex = presets.indexOfFirst { it.id == editing.id }
                                val remaining = presets.filterNot { it.id == editing.id }
                                onSavePresets(remaining)
                                val nextActive =
                                        when {
                                            remaining.isEmpty() -> 0
                                            deletedIndex < 0 ->
                                                    selectedActive.coerceIn(0, remaining.lastIndex)
                                            deletedIndex < selectedActive -> selectedActive - 1
                                            deletedIndex == selectedActive -> 0
                                            else -> selectedActive.coerceIn(0, remaining.lastIndex)
                                        }.coerceIn(
                                                0,
                                                if (remaining.isEmpty()) 0 else remaining.lastIndex
                                        )
                                selectedActive = nextActive
                                if (nextActive.toUInt() != savedActive) {
                                    savedActive = nextActive.toUInt()
                                    onActiveChange(savedActive)
                                }
                                editingPreset = null
                                editingIsNew = false
                            }
                        },
                onSave = { updated ->
                    if (editingIsNew) {
                        val appended = presets + updated
                        onSavePresets(appended)
                        selectedActive = appended.lastIndex
                        savedActive = selectedActive.toUInt()
                        onActiveChange(savedActive)
                    } else {
                        onSavePresets(presets.map { if (it.id == updated.id) updated else it })
                    }
                    editingPreset = null
                    editingIsNew = false
                }
        )
    }
}

@Composable
internal fun LanguageChoice(theme: AppTheme) {
    val context = LocalContext.current
    var expanded by remember { mutableStateOf(false) }
    val followSystem = followSystemLanguage
    val current = appLanguage
    val shape = RoundedCornerShape(if (theme.manuscript) 2.dp else 10.dp)
    Box {
        Row(
                Modifier.fillMaxWidth()
                        .clip(shape)
                        .background(theme.surfaceHigh.copy(alpha = 0.45f))
                        .border(1.dp, theme.line.copy(alpha = 0.6f), shape)
                        .clickable { expanded = true }
                        .padding(horizontal = 12.dp, vertical = 10.dp),
                verticalAlignment = Alignment.CenterVertically
        ) {
            Text(
                    if (followSystem) tr("Follow the system") else current.label,
                    color = theme.ink,
                    fontSize = 13.sp,
                    maxLines = 1,
                    modifier = Modifier.weight(1f)
            )
            Text(if (expanded) "\u25B4" else "\u25BE", color = theme.muted, fontSize = 12.sp)
        }
        ScaledDropdownMenu(expanded = expanded, onDismissRequest = { expanded = false }) {
            LanguageOption(tr("Follow the system"), followSystem, theme) {
                setLanguage(context, null)
                expanded = false
            }
            AppLanguage.values().forEach { language ->
                LanguageOption(language.label, !followSystem && language == current, theme) {
                    setLanguage(context, language)
                    expanded = false
                }
            }
        }
    }
}

@Composable
private fun LanguageOption(label: String, selected: Boolean, theme: AppTheme, onClick: () -> Unit) {
    DropdownMenuItem(
            text = {
                Row(verticalAlignment = Alignment.CenterVertically) {
                    Text(label, color = theme.ink, fontSize = 14.sp, modifier = Modifier.weight(1f))
                    if (selected)
                            Icon(
                                    Icons.Default.Check,
                                    null,
                                    tint = theme.accent,
                                    modifier = Modifier.size(16.dp)
                            )
                }
            },
            onClick = onClick
    )
}

@Composable
internal fun FontSizeChoice(
        label: String,
        current: Float,
        onPick: (Float) -> Unit,
        theme: AppTheme
) {
    Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
        Text(
                tr(label).uppercase(),
                color = theme.muted,
                fontSize = 10.sp,
                letterSpacing = 1.sp,
                fontWeight = FontWeight.SemiBold
        )
        Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(6.dp)) {
            FontScaleOptions.forEach { option ->
                val selected = kotlin.math.abs(option.scale - current) < 0.001f
                val shape = RoundedCornerShape(if (theme.manuscript) 2.dp else 10.dp)
                Box(
                        Modifier.weight(1f)
                                .clip(shape)
                                .background(
                                        if (selected) theme.accent.copy(alpha = 0.12f)
                                        else Color.Transparent
                                )
                                .border(
                                        1.dp,
                                        if (selected) theme.accent
                                        else theme.line.copy(alpha = 0.6f),
                                        shape
                                )
                                .clickable { onPick(option.scale) }
                                .padding(vertical = 8.dp),
                        contentAlignment = Alignment.Center
                ) {
                    Text(
                            tr(option.label),
                            color = if (selected) theme.accent else theme.ink,
                            fontSize = 11.sp,
                            textAlign = TextAlign.Center,
                            maxLines = 1
                    )
                }
            }
        }
    }
}

@Composable
internal fun FontChainChoice(theme: AppTheme) {
    val context = LocalContext.current
    var expanded by remember { mutableStateOf(false) }
    val selected = theme.fontChainIds
    val shape = RoundedCornerShape(if (theme.manuscript) 2.dp else 10.dp)
    Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
        Text(
                tr("FACES"),
                color = theme.muted,
                fontSize = 10.sp,
                letterSpacing = 1.sp,
                fontWeight = FontWeight.SemiBold
        )
        Box {
            Row(
                    Modifier.fillMaxWidth()
                            .clip(shape)
                            .background(theme.surfaceHigh.copy(alpha = 0.45f))
                            .border(1.dp, theme.line.copy(alpha = 0.6f), shape)
                            .clickable { expanded = true }
                            .padding(horizontal = 12.dp, vertical = 10.dp),
                    verticalAlignment = Alignment.CenterVertically
            ) {
                Text(
                        selected.joinToString(" → ") { tr(fontLabel(it)) }.ifBlank {
                            tr("Choose faces…")
                        },
                        color = if (selected.isEmpty()) theme.muted else theme.ink,
                        fontSize = 13.sp,
                        maxLines = 1,
                        modifier = Modifier.weight(1f)
                )
                Text(if (expanded) "\u25B4" else "\u25BE", color = theme.muted, fontSize = 12.sp)
            }
            ScaledDropdownMenu(expanded = expanded, onDismissRequest = { expanded = false }) {
                FontOptions.forEach { option ->
                    val index = selected.indexOf(option.id)
                    val checked = index >= 0
                    DropdownMenuItem(
                            text = {
                                Row(verticalAlignment = Alignment.CenterVertically) {
                                    Text(
                                            tr(option.label),
                                            color = theme.ink,
                                            fontFamily = previewFont(option.id),
                                            fontStyle =
                                                    if (isItalicLatinFace(option.id))
                                                            FontStyle.Italic
                                                    else null,
                                            fontSize = 15.sp,
                                            modifier = Modifier.weight(1f)
                                    )
                                    if (checked)
                                            Text(
                                                    "${index + 1}",
                                                    color = theme.accent,
                                                    fontSize = 11.sp,
                                                    fontWeight = FontWeight.SemiBold
                                            )
                                }
                            },
                            onClick = { toggleFontChain(context, option.id) },
                            leadingIcon = {
                                Checkbox(
                                        checked = checked,
                                        onCheckedChange = null,
                                        colors =
                                                CheckboxDefaults.colors(
                                                        checkedColor = theme.accent,
                                                        uncheckedColor = theme.muted,
                                                        checkmarkColor = theme.accentInk
                                                )
                                )
                            }
                    )
                }
            }
        }
        Text(
                tr(
                        "Tick as many faces as you like. The first sets the page; each later face fills in characters the ones before it cannot draw."
                ),
                color = theme.muted,
                fontSize = 11.sp,
                lineHeight = 16.sp
        )
    }
}

@Composable
internal fun ThemePicker(selectedId: String, onSelected: (String) -> Unit) {
    Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
        AppThemes.chunked(2).forEach { pair ->
            Row(horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                pair.forEach { item ->
                    ThemeSwatch(
                            item,
                            item.id == selectedId,
                            { onSelected(item.id) },
                            Modifier.weight(1f)
                    )
                }
                if (pair.size == 1) Spacer(Modifier.weight(1f))
            }
        }
    }
}

@Composable
internal fun ThemeSwatch(
        item: AppTheme,
        selected: Boolean,
        onClick: () -> Unit,
        modifier: Modifier = Modifier
) {
    Column(
            modifier.clip(RoundedCornerShape(14.dp))
                    .background(item.canvas)
                    .border(
                            if (selected) 2.dp else 1.dp,
                            if (selected) item.accent else item.line,
                            RoundedCornerShape(14.dp)
                    )
                    .clickable(onClick = onClick)
                    .padding(10.dp),
            verticalArrangement = Arrangement.spacedBy(7.dp)
    ) {
        Row(horizontalArrangement = Arrangement.spacedBy(4.dp)) {
            Box(Modifier.size(15.dp).clip(CircleShape).background(item.accent))
            Box(Modifier.size(15.dp).clip(CircleShape).background(item.surfaceHigh))
            Box(Modifier.size(15.dp).clip(CircleShape).background(item.ink))
        }
        Row(verticalAlignment = Alignment.CenterVertically) {
            Text(
                    item.name,
                    color = item.ink,
                    fontSize = 12.sp,
                    fontWeight = FontWeight.SemiBold,
                    maxLines = 1,
                    modifier = Modifier.weight(1f)
            )
            if (selected)
                    Icon(
                            Icons.Default.Check,
                            null,
                            tint = item.accent,
                            modifier = Modifier.size(14.dp)
                    )
        }
        Text(if (item.dark) tr("Dark") else tr("Light"), color = item.muted, fontSize = 10.sp)
    }
}

@Composable
private fun SpeechCardBody(theme: AppTheme, onTestVoice: (SpeechSettings) -> Unit) {
    val context = LocalContext.current
    // Speech settings save on every change, unlike the theme: the card has no Done step, and a
    // half-typed endpoint is harmless until a message is actually read.
    var settings by remember { mutableStateOf(loadSpeechSettings(context)) }
    fun update(next: SpeechSettings) {
        settings = next
        saveSpeechSettings(context, next)
    }
    Text(
            tr(
                    "Messages are read with Gemini TTS. The key is kept in this app's private storage; each read is a billed request, and repeat reads of the same text are cached on this device."
            ),
            color = theme.muted,
            fontSize = 12.sp,
            lineHeight = 17.sp
    )
    SettingField(
            "API key",
            settings.apiKey,
            { update(settings.copy(apiKey = it)) },
            "Paste your API key",
            theme,
            secret = true
    )
    SettingField(
            "Base URL",
            settings.baseUrl,
            { update(settings.copy(baseUrl = it)) },
            SPEECH_DEFAULT_BASE_URL,
            theme
    )
    SettingField(
            "Model",
            settings.model,
            { update(settings.copy(model = it)) },
            SPEECH_DEFAULT_MODEL,
            theme
    )
    VoiceField(settings.voice, { update(settings.copy(voice = it)) }, theme)
    SettingField(
            "Style",
            settings.style,
            { update(settings.copy(style = it)) },
            "e.g. cheerful and friendly",
            theme
    )
    Text(
            tr("Reading a reply speaks it in the background. Tap the same message again to stop."),
            color = theme.muted,
            fontSize = 11.sp,
            lineHeight = 16.sp
    )
    OutlinedButton(onClick = { onTestVoice(settings) }, modifier = Modifier.fillMaxWidth()) {
        Text(tr("Test voice"))
    }
}

@Composable
private fun VoiceField(current: String, onPick: (String) -> Unit, theme: AppTheme) {
    var expanded by remember { mutableStateOf(false) }
    val shape = RoundedCornerShape(if (theme.manuscript) 2.dp else 10.dp)
    val label =
            SpeechVoices.firstOrNull { it.name == current }?.let { "${it.name} · ${it.character}" }
                    ?: current
    Column(verticalArrangement = Arrangement.spacedBy(5.dp)) {
        Text(tr("Voice"), color = theme.ink, fontSize = 12.sp, fontWeight = FontWeight.SemiBold)
        Box {
            Row(
                    Modifier.fillMaxWidth()
                            .clip(shape)
                            .background(theme.surfaceHigh.copy(alpha = 0.45f))
                            .border(1.dp, theme.line.copy(alpha = 0.6f), shape)
                            .clickable { expanded = true }
                            .padding(horizontal = 12.dp, vertical = 10.dp),
                    verticalAlignment = Alignment.CenterVertically
            ) {
                Text(
                        label,
                        color = theme.ink,
                        fontSize = 13.sp,
                        maxLines = 1,
                        modifier = Modifier.weight(1f)
                )
                Text(if (expanded) "\u25B4" else "\u25BE", color = theme.muted, fontSize = 12.sp)
            }
            ScaledDropdownMenu(expanded = expanded, onDismissRequest = { expanded = false }) {
                SpeechVoices.forEach { voice ->
                    DropdownMenuItem(
                            text = {
                                Row(verticalAlignment = Alignment.CenterVertically) {
                                    Text(
                                            "${voice.name} · ${voice.character}",
                                            color = theme.ink,
                                            fontSize = 14.sp,
                                            modifier = Modifier.weight(1f)
                                    )
                                    if (voice.name == current)
                                            Icon(
                                                    Icons.Default.Check,
                                                    null,
                                                    tint = theme.accent,
                                                    modifier = Modifier.size(16.dp)
                                            )
                                }
                            },
                            onClick = {
                                expanded = false
                                onPick(voice.name)
                            }
                    )
                }
            }
        }
    }
}

@Composable
internal fun SectionCard(
        title: String,
        theme: AppTheme,
        content: @Composable ColumnScope.() -> Unit
) {
    Column(
            Modifier.fillMaxWidth()
                    .clip(RoundedCornerShape(if (theme.manuscript) 2.dp else 18.dp))
                    .then(
                            if (theme.manuscript)
                                    Modifier.border(
                                            1.dp,
                                            theme.line.copy(alpha = 0.75f),
                                            RoundedCornerShape(2.dp)
                                    )
                            else Modifier.background(theme.surface)
                    )
                    .padding(16.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp)
    ) {
        Text(
                tr(title).uppercase(),
                color = theme.accent,
                fontSize = 11.sp,
                fontWeight = FontWeight.Bold,
                letterSpacing = 1.2.sp
        )
        content()
    }
}

@Composable
internal fun SettingField(
        label: String,
        value: String,
        onValue: (String) -> Unit,
        hint: String,
        theme: AppTheme,
        modifier: Modifier = Modifier,
        secret: Boolean = false,
        number: Boolean = false
) {
    Column(modifier, verticalArrangement = Arrangement.spacedBy(5.dp)) {
        Text(tr(label), color = theme.ink, fontSize = 12.sp, fontWeight = FontWeight.SemiBold)
        if (theme.manuscript) {
            UnderlineField(
                    value = value,
                    onValueChange = onValue,
                    hint = hint,
                    theme = theme,
                    keyboardOptions =
                            if (number) KeyboardOptions(keyboardType = KeyboardType.Number)
                            else KeyboardOptions.Default,
                    visualTransformation =
                            if (secret) PasswordVisualTransformation()
                            else VisualTransformation.None
            )
        } else
                OutlinedTextField(
                        value = value,
                        onValueChange = onValue,
                        modifier = Modifier.fillMaxWidth(),
                        singleLine = true,
                        placeholder = { Text(tr(hint), fontSize = 13.sp) },
                        keyboardOptions =
                                if (number) KeyboardOptions(keyboardType = KeyboardType.Number)
                                else KeyboardOptions.Default,
                        visualTransformation =
                                if (secret) PasswordVisualTransformation()
                                else VisualTransformation.None,
                        shape = RoundedCornerShape(13.dp),
                        colors = fieldColors(theme)
                )
    }
}

/** A label with one hairline under the text: a line to write on, not a box to sit in. */

/** A label with one hairline under the text: a line to write on, not a box to sit in. */
@Composable
internal fun UnderlineField(
        value: String,
        onValueChange: (String) -> Unit,
        hint: String,
        theme: AppTheme,
        modifier: Modifier = Modifier,
        maxLines: Int = 1,
        readOnly: Boolean = false,
        italic: Boolean = false,
        script: Boolean = false,
        chat: Boolean = false,
        keyboardOptions: KeyboardOptions = KeyboardOptions.Default,
        visualTransformation: VisualTransformation = VisualTransformation.None
) {
    val bodyFamily =
            when {
                chat -> chatFontFamily()
                script -> theme.scriptFamily
                else -> theme.fontFamily
            }
    val bodyItalic =
            if (chat) italic || chatFontItalic() else italic || (script && theme.scriptItalic)
    val transform =
            when {
                chat -> chatScriptTransformation()
                !script -> visualTransformation
                else ->
                        VisualTransformation { text ->
                            val localized = theme.localizedFonts(text)
                            if (visualTransformation == VisualTransformation.None)
                                    TransformedText(localized, OffsetMapping.Identity)
                            else visualTransformation.filter(localized)
                        }
            }
    Column(modifier.fillMaxWidth()) {
        BasicTextField(
                value = value,
                onValueChange = onValueChange,
                readOnly = readOnly,
                textStyle =
                        MaterialTheme.typography.bodyMedium.copy(
                                color = theme.ink,
                                fontSize = 15.sp,
                                lineHeight = 24.sp,
                                fontFamily = bodyFamily,
                                fontStyle = if (bodyItalic) FontStyle.Italic else null
                        ),
                cursorBrush = SolidColor(theme.accent),
                singleLine = maxLines == 1,
                maxLines = maxLines,
                keyboardOptions = keyboardOptions,
                visualTransformation = transform,
                decorationBox = { inner ->
                    Box(Modifier.fillMaxWidth()) {
                        if (value.isEmpty())
                                Text(
                                        tr(hint),
                                        color = theme.muted.copy(alpha = 0.85f),
                                        fontFamily = bodyFamily,
                                        fontSize = 15.sp,
                                        fontStyle = if (bodyItalic) FontStyle.Italic else null
                                )
                        inner()
                    }
                },
                modifier = Modifier.fillMaxWidth().padding(vertical = 5.dp)
        )
        FadingRule(theme, Modifier.fillMaxWidth(), fadeIn = true, alpha = 0.85f)
    }
}

@Composable
internal fun fieldColors(theme: AppTheme) =
        OutlinedTextFieldDefaults.colors(
                focusedBorderColor = theme.accent,
                unfocusedBorderColor = theme.line,
                focusedTextColor = theme.ink,
                unfocusedTextColor = theme.ink,
                cursorColor = theme.accent,
                focusedPlaceholderColor = theme.muted,
                unfocusedPlaceholderColor = theme.muted,
                focusedContainerColor = Color.Transparent,
                unfocusedContainerColor = Color.Transparent
        )

@Composable
internal fun filterChipColors(theme: AppTheme) =
        FilterChipDefaults.filterChipColors(
                containerColor = theme.surfaceHigh,
                labelColor = theme.ink,
                iconColor = theme.ink,
                selectedContainerColor = theme.accent,
                selectedLabelColor = theme.accentInk,
                selectedLeadingIconColor = theme.accentInk
        )
