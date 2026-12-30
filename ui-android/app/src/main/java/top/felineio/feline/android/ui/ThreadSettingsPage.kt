package top.felineio.feline.android.ui

import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Check
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import uniffi.feline_ffi.*

@OptIn(ExperimentalFoundationApi::class)
@Composable
internal fun ThreadSettingsScreen(
        chat: Chat,
        theme: AppTheme,
        presets: List<ProviderPreset>,
        activePresetName: String,
        rules: List<Rule>,
        onSaveRules: (List<Rule>) -> Unit,
        onDirtyChange: (Boolean) -> Unit,
        onSave: (Chat) -> Unit
) {
  var title by remember(chat.id) { mutableStateOf(chat.title) }
  var instructions by remember(chat.id) { mutableStateOf(chat.instructions) }
  var summaryInstructions by remember(chat.id) { mutableStateOf(chat.summaryInstructions) }
  var promptLabel by remember(chat.id) { mutableStateOf(chat.promptLabel) }
  var answerLabel by remember(chat.id) { mutableStateOf(chat.answerLabel) }
  var maxWordsText by
          remember(chat.id) { mutableStateOf(chat.maxWords.coerceIn(0, 100000).toString()) }
  var maxParagraphsText by
          remember(chat.id) { mutableStateOf(chat.maxParagraphs.coerceIn(0, 1000).toString()) }
  var selectedRuleIds by remember(chat.id) { mutableStateOf(chat.ruleIds) }
  // A binding to a preset that no longer exists is treated as unselected right away, so opening
  // the page never reports an unsaved change by itself.
  val storedPresetId =
          chat.presetId.takeIf { id -> id.isNotEmpty() && presets.any { it.id == id } } ?: ""
  var selectedPresetId by remember(chat.id) { mutableStateOf(storedPresetId) }
  // Android's tool profiles: Automatic and Restricted are the same door here, so the page
  // offers one "Workspace tools" choice (saved as Automatic) beside Minimal.
  var selectedProfile by remember(chat.id) { mutableStateOf(chat.profile) }
  // The full-screen rule editor mirrors the instructions editor. A null [editingRuleId] means we
  // are
  // composing a brand-new rule; the rule is only written to the store when the editor is saved.
  var editingRuleId by remember { mutableStateOf<String?>(null) }
  var editingName by remember { mutableStateOf("") }
  var editingContent by remember { mutableStateOf("") }
  var ruleEditorOpen by remember { mutableStateOf(false) }
  fun openRuleEditor(rule: Rule?) {
    editingRuleId = rule?.id
    editingName = rule?.name.orEmpty()
    editingContent = rule?.content.orEmpty()
    ruleEditorOpen = true
  }

  var editInstructions by remember(chat.id) { mutableStateOf(false) }
  // Unsaved state reported up so the shared header back button can offer to discard changes.
  var instructionsEditorDirty by remember(chat.id) { mutableStateOf(false) }
  var editSummaryInstructions by remember(chat.id) { mutableStateOf(false) }
  var summaryEditorDirty by remember(chat.id) { mutableStateOf(false) }
  val fieldsDirty =
          title != chat.title ||
                  instructions != chat.instructions ||
                  summaryInstructions != chat.summaryInstructions ||
                  promptLabel != chat.promptLabel ||
                  answerLabel != chat.answerLabel ||
                  maxWordsText != chat.maxWords.coerceIn(0, 100000).toString() ||
                  maxParagraphsText != chat.maxParagraphs.coerceIn(0, 1000).toString() ||
                  selectedRuleIds != chat.ruleIds ||
                  selectedPresetId != storedPresetId ||
                  selectedProfile != chat.profile
  val dirty = fieldsDirty || instructionsEditorDirty || summaryEditorDirty
  LaunchedEffect(dirty) { onDirtyChange(dirty) }

  Box(Modifier.fillMaxSize()) {
    Column(Modifier.fillMaxSize()) {
      Column(
              Modifier.weight(1f).verticalScroll(rememberScrollState()).padding(16.dp),
              verticalArrangement = Arrangement.spacedBy(14.dp)
      ) {
        SectionCard("Session", theme) {
          SettingField("Title", title, { title = it }, "Untitled", theme)
          SettingField(
                  "Your label in the transcript",
                  promptLabel,
                  { promptLabel = it },
                  "You",
                  theme
          )
          SettingField(
                  "Reply label in the transcript",
                  answerLabel,
                  { answerLabel = it },
                  if (theme.manuscript) "The Tale" else "Assistant",
                  theme
          )
          Row(verticalAlignment = Alignment.CenterVertically) {
            Text(
                    tr("Custom instructions"),
                    color = theme.ink,
                    fontSize = 12.sp,
                    fontWeight = FontWeight.SemiBold,
                    modifier = Modifier.weight(1f)
            )
            OutlinedButton(onClick = { editInstructions = true }) { Text(tr("Edit")) }
          }
          Text(
                  tr("Included with every reply request in this session. Summaries use their own instructions."),
                  color = theme.muted,
                  fontSize = 11.sp,
                  lineHeight = 16.sp
          )
          Text(
                  tr("Write {{you}} in instructions or rules to insert your label above; inside a rule, {{rule_title}} inserts its title."),
                  color = theme.muted,
                  fontSize = 11.sp,
                  lineHeight = 16.sp
          )
          Row(verticalAlignment = Alignment.CenterVertically) {
            Text(
                    tr("Summarization instructions"),
                    color = theme.ink,
                    fontSize = 12.sp,
                    fontWeight = FontWeight.SemiBold,
                    modifier = Modifier.weight(1f)
            )
            OutlinedButton(onClick = { editSummaryInstructions = true }) { Text(tr("Edit")) }
          }
          Text(
                  tr("The system note used when compacting this session. It is appended to the summary request together with the custom instructions above. Leave it blank to use the built-in default."),
                  color = theme.muted,
                  fontSize = 11.sp,
                  lineHeight = 16.sp
          )
        }
        SectionCard("Provider", theme) {
          Text(
                  tr("A bound preset supplies the endpoint, key, budgets and auto-compact settings for this session only; if the preset is deleted later, the session falls back to the active one."),
                  color = theme.muted,
                  fontSize = 11.sp,
                  lineHeight = 16.sp
          )
          Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
            ProviderChoiceRow(
                    title = tr("Use active preset"),
                    subtitle =
                            activePresetName.ifBlank {
                              tr("Follow the provider chosen in app settings")
                            },
                    selected = selectedPresetId.isEmpty(),
                    theme = theme,
                    onClick = { selectedPresetId = "" }
            )
            presets.forEach { preset ->
              ProviderChoiceRow(
                      title = preset.name.trim().ifBlank { tr("Untitled provider") },
                      subtitle =
                              "${preset.model} · ${localizedApiKindLabel(preset.api)} · ${preset.baseUrl}",
                      selected = preset.id == selectedPresetId,
                      theme = theme,
                      onClick = { selectedPresetId = preset.id }
              )
            }
          }
        }
        SectionCard("Tools", theme) {
          Text(
                  tr("The tool profile decides what the model may use. On Android, Automatic and Restricted are the same for now: both run commands in the app's workspace. Minimal withholds every tool."),
                  color = theme.muted,
                  fontSize = 11.sp,
                  lineHeight = 16.sp
          )
          Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
            ProviderChoiceRow(
                    title = tr("Workspace tools"),
                    subtitle = tr("Automatic and Restricted share this door on Android"),
                    selected = selectedProfile != Profile.MINIMAL,
                    theme = theme,
                    onClick = { selectedProfile = Profile.AUTOMATIC }
            )
            ProviderChoiceRow(
                    title = tr("Minimal"),
                    subtitle = tr("No tools are offered to the model"),
                    selected = selectedProfile == Profile.MINIMAL,
                    theme = theme,
                    onClick = { selectedProfile = Profile.MINIMAL }
            )
          }
        }
        SectionCard("Rules", theme) {
          if (rules.isEmpty()) {
            Text(
                    tr("No rules yet. Add one to reuse a rule across sessions."),
                    color = theme.muted,
                    fontSize = 12.sp,
                    lineHeight = 17.sp
            )
          } else {
            Text(
                    tr("Tap a rule to attach it to this session; long-press to edit it. Attached rules are placed at the very top of the system prompt, above the custom instructions."),
                    color = theme.muted,
                    fontSize = 11.sp,
                    lineHeight = 16.sp
            )
            Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
              rules.forEach { rule ->
                val isSelected = rule.id in selectedRuleIds
                Row(
                        Modifier.fillMaxWidth()
                                .clip(RoundedCornerShape(10.dp))
                                .border(
                                        1.dp,
                                        if (isSelected) theme.accent else theme.line,
                                        RoundedCornerShape(10.dp)
                                )
                                .combinedClickable(
                                        onClick = {
                                          selectedRuleIds =
                                                  if (isSelected) selectedRuleIds - rule.id
                                                  else selectedRuleIds + rule.id
                                        },
                                        onLongClick = { openRuleEditor(rule) }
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
                            rule.name.trim().ifBlank { tr("Untitled rule") },
                            color = theme.ink,
                            fontSize = 13.sp,
                            fontWeight = FontWeight.Medium
                    )
                    if (rule.content.isNotBlank()) {
                      Text(
                              rule.content.trim().lineSequence().firstOrNull().orEmpty(),
                              color = theme.muted,
                              fontSize = 11.sp,
                              maxLines = 1
                      )
                    }
                  }
                }
              }
            }
          }
          OutlinedButton(onClick = { openRuleEditor(null) }) { Text(tr("Add rule")) }
        }
        SectionCard("Reply limit", theme) {
          Row(horizontalArrangement = Arrangement.spacedBy(10.dp)) {
            SettingField(
                    "Max words",
                    maxWordsText,
                    { maxWordsText = it },
                    "0",
                    theme,
                    Modifier.weight(1f),
                    number = true
            )
            SettingField(
                    "Max paragraphs",
                    maxParagraphsText,
                    { maxParagraphsText = it },
                    "0",
                    theme,
                    Modifier.weight(1f),
                    number = true
            )
          }
          Text(
                  tr("Stops a reply once it reaches either ceiling, words or blank-line-separated paragraphs, and keeps everything already streamed, just like the stop button. Leave 0 for no limit."),
                  color = theme.muted,
                  fontSize = 11.sp,
                  lineHeight = 16.sp
          )
        }
      }
      SealButton(
              if (theme.manuscript) tr("Keep this thread") else tr("Save"),
              theme,
              Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 12.dp)
      ) {
        val maxWords =
                maxWordsText.toLongOrNull()?.coerceIn(0L, 100000L)
                        ?: chat.maxWords.coerceIn(0L, 100000L)
        val maxParagraphs =
                maxParagraphsText.toLongOrNull()?.coerceIn(0L, 1000L)
                        ?: chat.maxParagraphs.coerceIn(0L, 1000L)
        onSave(
                chat.copy(
                        title = title.trim(),
                        instructions = instructions.trim(),
                        summaryInstructions = summaryInstructions.trim(),
                        promptLabel = promptLabel.trim(),
                        answerLabel = answerLabel.trim(),
                        maxWords = maxWords,
                        maxParagraphs = maxParagraphs,
                        ruleIds = selectedRuleIds.filter { id -> rules.any { it.id == id } },
                        presetId =
                                selectedPresetId.takeIf { id ->
                                  id.isNotEmpty() && presets.any { it.id == id }
                                }
                                        ?: "",
                        profile = selectedProfile
                )
        )
      }
    }
    if (editInstructions) {
      FullScreenEditor(
              title = tr("Custom instructions"),
              initial = instructions,
              theme = theme,
              onDismiss = {
                editInstructions = false
                instructionsEditorDirty = false
              },
              onSave = { text ->
                instructions = text
                editInstructions = false
                instructionsEditorDirty = false
              },
              onDirtyChange = { instructionsEditorDirty = it }
      )
    }
    if (editSummaryInstructions) {
      FullScreenEditor(
              title = tr("Summarization instructions"),
              initial = summaryInstructions.trim().ifBlank { noneSummarySystem() },
              theme = theme,
              onDismiss = {
                editSummaryInstructions = false
                summaryEditorDirty = false
              },
              onSave = { text ->
                summaryInstructions = text
                editSummaryInstructions = false
                summaryEditorDirty = false
              },
              onDirtyChange = { summaryEditorDirty = it }
      )
    }
    if (ruleEditorOpen) {
      FullScreenEditor(
              title = if (editingRuleId == null) tr("New rule") else tr("Rule"),
              initial = editingContent,
              theme = theme,
              onDismiss = { ruleEditorOpen = false },
              onSave = { content ->
                val name = editingName.trim()
                val body = content.trim()
                val id = editingRuleId
                val updated =
                        if (id == null) {
                          rules + freshRule(editingName.trim()).copy(content = body)
                        } else {
                          rules.map {
                            if (it.id == id) it.copy(name = name, content = body) else it
                          }
                        }
                onSaveRules(updated)
                ruleEditorOpen = false
              },
              onDelete =
                      if (editingRuleId == null) null
                      else {
                        {
                          val id = editingRuleId
                          if (id != null) {
                            onSaveRules(rules.filter { it.id != id })
                            selectedRuleIds = selectedRuleIds.filter { ruleId -> ruleId != id }
                          }
                          ruleEditorOpen = false
                        }
                      },
              actions = {
                OutlinedTextField(
                        value = editingName,
                        onValueChange = { editingName = it },
                        label = { Text(tr("Name")) },
                        singleLine = true,
                        modifier =
                                Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 8.dp)
                )
              }
      )
    }
  }
}

/** One tappable provider preset row, styled like the chooser in the app settings page. */
@Composable
private fun ProviderChoiceRow(
        title: String,
        subtitle: String,
        selected: Boolean,
        theme: AppTheme,
        onClick: () -> Unit
) {
  Row(
          Modifier.fillMaxWidth()
                  .clip(RoundedCornerShape(10.dp))
                  .border(
                          1.dp,
                          if (selected) theme.accent else theme.line,
                          RoundedCornerShape(10.dp)
                  )
                  .clickable(onClick = onClick)
                  .padding(horizontal = 12.dp, vertical = 10.dp),
          verticalAlignment = Alignment.CenterVertically
  ) {
    Icon(
            Icons.Default.Check,
            null,
            tint = if (selected) theme.accent else theme.line,
            modifier = Modifier.size(18.dp)
    )
    Spacer(Modifier.width(10.dp))
    Column(Modifier.weight(1f)) {
      Text(title, color = theme.ink, fontSize = 13.sp, fontWeight = FontWeight.Medium, maxLines = 1)
      Text(subtitle, color = theme.muted, fontSize = 11.sp, maxLines = 1)
    }
  }
}
