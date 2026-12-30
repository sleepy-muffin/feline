package top.felineio.feline.android.ui

import android.view.View
import androidx.activity.compose.BackHandler
import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.Density
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties
import androidx.compose.ui.window.DialogWindowProvider
import androidx.core.view.ViewCompat
import androidx.core.view.WindowCompat
import androidx.core.view.WindowInsetsCompat
import androidx.core.view.WindowInsetsControllerCompat
import uniffi.feline_ffi.*

@Composable
internal fun InspectBlock(label: String, body: String, theme: AppTheme) {
  Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
    Text(label, color = theme.ink, fontSize = 12.sp, fontWeight = FontWeight.SemiBold)
    Text(body.ifBlank { "\u2014" }, color = theme.muted, fontSize = 12.sp, lineHeight = 17.sp)
  }
}

/**
 * A dialog is its own window, so Compose gives its content the device density rather than the
 * activity's interface-scaled one. Re-provide the interface text size here so the full-screen
 * editors scale with it like the rest of the app.
 */
@Composable
private fun InterfaceTextSize(content: @Composable () -> Unit) {
  val density = LocalDensity.current
  val scale = uiScale()
  CompositionLocalProvider(
          LocalDensity provides Density(density.density, density.fontScale * scale)
  ) { content() }
}

@OptIn(ExperimentalFoundationApi::class)
@Composable
internal fun FullScreenEditor(
        title: String,
        initial: String,
        theme: AppTheme,
        onDismiss: () -> Unit,
        onSave: (String) -> Unit,
        onDirtyChange: (Boolean) -> Unit = {},
        // Optional destructive action shown in the header (e.g. deleting a rule). The
        // editor guards it behind its own confirmation, so callers only supply the final removal.
        onDelete: (() -> Unit)? = null,
        actions: @Composable (MutableState<String>) -> Unit = {}
) {
  val textState = remember(initial) { mutableStateOf(initial) }
  var confirmDiscard by remember { mutableStateOf(false) }
  var confirmDelete by remember { mutableStateOf(false) }
  val hasChanges = textState.value != initial
  LaunchedEffect(hasChanges) { onDirtyChange(hasChanges) }
  fun requestClose() {
    if (hasChanges) confirmDiscard = true else onDismiss()
  }
  // System back inside the editor follows the same discard guard as the Cancel button.
  BackHandler { requestClose() }
  Dialog(
          onDismissRequest = { requestClose() },
          properties =
                  DialogProperties(usePlatformDefaultWidth = false, decorFitsSystemWindows = false)
  ) {
    // The editor gets its own window so it covers the whole screen wherever it is opened from: the
    // instructions editor is nested inside the scrolling settings page, and a plain Box there could
    // only ever fill the space below the header.
    //
    // That window is separate from the activity's, so it inherits neither the hidden status bar nor
    // the keyboard inset: Compose hands a dialog no IME inset at all, and the system pans the whole
    // window instead of resizing it. Configure the dialog window itself and turn its insets into
    // padding, otherwise the keyboard covers the last lines of the page.
    //
    // LocalView inside a Dialog is Compose's DialogLayout, which is the DialogWindowProvider for
    // this window, so the window can be reached from here without plumbing.
    val dialogView = LocalView.current
    val density = LocalDensity.current
    var imeBottomPx by remember { mutableIntStateOf(0) }
    var topInsetPx by remember { mutableIntStateOf(0) }
    DisposableEffect(dialogView, theme.dark) {
      val window = dialogView.findDialogWindow()
      val decor = window?.decorView ?: dialogView.rootView
      if (window != null) {
        // The window manager lays a dialog out inside the parent window's content area, which
        // starts
        // below the status bar even while the bar is hidden. That left a dimmed strip of the
        // activity
        // showing at the top; a full-bleed window must ignore those decorations.
        val attrs = window.attributes
        attrs.flags = attrs.flags or android.view.WindowManager.LayoutParams.FLAG_LAYOUT_IN_SCREEN
        if (android.os.Build.VERSION.SDK_INT >= android.os.Build.VERSION_CODES.R) {
          // Stop the window manager from shrinking the dialog around system bars, which otherwise
          // leaves the top of the screen to the activity behind.
          attrs.fitInsetsTypes = 0
          attrs.layoutInDisplayCutoutMode =
                  android.view.WindowManager.LayoutParams.LAYOUT_IN_DISPLAY_CUTOUT_MODE_ALWAYS
        }
        window.attributes = attrs
        // Edge to edge, so bars and the keyboard arrive as insets rather than resizing the window.
        WindowCompat.setDecorFitsSystemWindows(window, false)
        window.setSoftInputMode(android.view.WindowManager.LayoutParams.SOFT_INPUT_ADJUST_NOTHING)
        window.statusBarColor = android.graphics.Color.TRANSPARENT
        WindowCompat.getInsetsController(window, decor)?.apply {
          isAppearanceLightStatusBars = !theme.dark
          hide(WindowInsetsCompat.Type.statusBars())
          systemBarsBehavior = WindowInsetsControllerCompat.BEHAVIOR_SHOW_TRANSIENT_BARS_BY_SWIPE
        }
      }
      val listener =
              View.OnApplyWindowInsetsListener { v, insets ->
                val compat = WindowInsetsCompat.toWindowInsetsCompat(insets, v)
                topInsetPx =
                        maxOf(
                                compat.getInsets(WindowInsetsCompat.Type.systemBars()).top,
                                compat.getInsets(WindowInsetsCompat.Type.displayCutout()).top
                        )
                imeBottomPx =
                        maxOf(
                                compat.getInsets(WindowInsetsCompat.Type.ime()).bottom,
                                compat.getInsets(WindowInsetsCompat.Type.navigationBars()).bottom
                        )
                insets
              }
      decor.setOnApplyWindowInsetsListener(listener)
      ViewCompat.requestApplyInsets(decor)
      onDispose { decor.setOnApplyWindowInsetsListener(null) }
    }
    InterfaceTextSize {
      Surface(modifier = Modifier.fillMaxSize().background(theme.canvas), color = theme.canvas) {
        Column(
                Modifier.fillMaxSize()
                        .padding(
                                top = with(density) { topInsetPx.toDp() },
                                bottom = with(density) { imeBottomPx.toDp() }
                        )
        ) {
          Row(
                  Modifier.fillMaxWidth()
                          .padding(start = 8.dp, end = 8.dp, top = 8.dp, bottom = 4.dp),
                  verticalAlignment = Alignment.CenterVertically
          ) {
            // Same back control as the chat and session pages: a manicule on the manuscript theme.
            if (theme.manuscript) {
              Box(
                      Modifier.size(48.dp).clickable { requestClose() },
                      contentAlignment = Alignment.Center
              ) { Text("\u261C", color = theme.ink, fontSize = 22.sp) }
              Spacer(Modifier.width(4.dp))
            } else {
              IconButton(onClick = { requestClose() }) {
                Icon(Icons.AutoMirrored.Filled.ArrowBack, tr("Back"), tint = theme.ink)
              }
            }
            Text(
                    title,
                    color = theme.ink,
                    fontFamily = theme.displayFamily,
                    fontSize = 17.sp,
                    fontWeight = FontWeight.SemiBold,
                    letterSpacing = 0.4.sp,
                    maxLines = 1,
                    modifier = Modifier.weight(1f)
            )
            if (onDelete != null) {
              TextButton(onClick = { confirmDelete = true }) {
                Text(tr("Delete"), color = theme.muted)
              }
              Spacer(Modifier.width(4.dp))
            }
            TextButton(onClick = { onSave(textState.value) }) {
              Text(tr("Save"), color = theme.accent)
            }
          }
          // A single hairline is all that separates the title from the writing surface.
          Box(Modifier.fillMaxWidth().height(1.dp).background(theme.line))
          actions(textState)
          // Borderless: the page itself is the text field, so no box, no outline, no inner padding.
          // The writing surface scrolls as a whole page rather than letting the field scroll
          // itself:
          // a BasicTextField with its own internal scrollbar re-centres on the cursor (or the start
          // of a
          // selection) after every drag, which is the jerk. An unbounded field inside a vertical
          // scroll
          // keeps the drag where the finger left it, and grow-into-view still reaches the cursor on
          // typing.
          val editorScroll = rememberScrollState()
          Box(Modifier.weight(1f).fillMaxWidth().verticalScroll(editorScroll)) {
            BasicTextField(
                    value = textState.value,
                    onValueChange = { textState.value = it },
                    modifier =
                            Modifier.fillMaxWidth()
                                    .padding(
                                            start = 16.dp,
                                            end = 16.dp,
                                            top = 10.dp,
                                            bottom = 24.dp
                                    ),
                    textStyle =
                            TextStyle(
                                    color = theme.bodyInk,
                                    fontSize = 15.sp,
                                    lineHeight = 24.sp,
                                    fontFamily = theme.fontFamily
                            ),
                    cursorBrush = SolidColor(theme.accent)
            )
          }
        }
      }
    }
  }
  if (confirmDiscard) {
    DiscardChangesDialog(
            theme,
            onDiscard = {
              confirmDiscard = false
              onDismiss()
            },
            onKeepEditing = { confirmDiscard = false }
    )
  }
  if (confirmDelete) {
    AlertDialog(
            onDismissRequest = { confirmDelete = false },
            title = { Text(tr("Delete?")) },
            text = {
              Text(tr("This will be removed permanently. This cannot be undone."))
            },
            confirmButton = {
              TextButton(
                      onClick = {
                        confirmDelete = false
                        onDelete?.invoke()
                      }
              ) { Text(tr("Delete")) }
            },
            dismissButton = {
              TextButton(onClick = { confirmDelete = false }) { Text(tr("Cancel")) }
            }
    )
  }
}

/**
 * Full-screen editor for one provider preset, using the same full-window treatment as the text
 * editor so the keyboard and status bar never cut the form short.
 */
@Composable
internal fun ProviderPresetEditor(
        preset: ProviderPreset,
        theme: AppTheme,
        onCancel: () -> Unit,
        onSave: (ProviderPreset) -> Unit,
        onDelete: (() -> Unit)?
) {
  var name by remember(preset) { mutableStateOf(preset.name) }
  var baseUrl by remember(preset) { mutableStateOf(preset.baseUrl) }
  var model by remember(preset) { mutableStateOf(preset.model) }
  var apiKey by remember(preset) { mutableStateOf(preset.apiKey) }
  var acceptInvalidCerts by remember(preset) { mutableStateOf(preset.acceptInvalidCerts) }
  var supportsVision by remember(preset) { mutableStateOf(preset.supportsVision) }
  var requestTimeoutText by remember(preset) { mutableStateOf(preset.requestTimeout.toString()) }
  var maxInputTokensText by remember(preset) { mutableStateOf(preset.maxInputTokens.toString()) }
  var responseBudgetText by remember(preset) { mutableStateOf(preset.responseBudget.toString()) }
  var autoCompactThresholdText by
          remember(preset) { mutableStateOf(preset.autoCompactThreshold.toString()) }
  var autoCompactPreserveText by
          remember(preset) { mutableStateOf(preset.autoCompactPreserve.toString()) }
  var autoCompactBudgetText by
          remember(preset) { mutableStateOf(preset.autoCompactBudget.toString()) }
  var retryTimesText by remember(preset) { mutableStateOf(preset.retryTimes.toString()) }
  var retryIntervalText by remember(preset) { mutableStateOf(preset.retryInterval.toString()) }
  var reasoningEffort by remember(preset) { mutableStateOf(preset.effort) }
  var autoCompactReasoningEffort by
          remember(preset) { mutableStateOf(preset.autoCompactReasoningEffort) }
  var api by remember(preset) { mutableStateOf(preset.api) }
  var confirmDelete by remember { mutableStateOf(false) }

  fun save() {
    onSave(
            preset.copy(
                    name = name.trim().ifBlank { tr("Untitled provider") },
                    baseUrl = baseUrl.trim().ifBlank { "https://api.openai.com/v1" },
                    model = model.trim().ifBlank { "gpt-4o-mini" },
                    apiKey = apiKey.trim(),
                    acceptInvalidCerts = acceptInvalidCerts,
                    supportsVision = supportsVision,
                    requestTimeout = requestTimeoutText.toLongOrNull()?.coerceIn(5L, 3600L)
                                    ?: preset.requestTimeout,
                    maxInputTokens = maxInputTokensText.toLongOrNull()?.coerceIn(100L, 2_000_000L)
                                    ?: preset.maxInputTokens,
                    responseBudget = responseBudgetText.toLongOrNull()?.coerceIn(0L, 128_000L)
                                    ?: preset.responseBudget,
                    autoCompactThreshold =
                            autoCompactThresholdText.toLongOrNull()?.coerceIn(0L, 2_000_000L)
                                    ?: preset.autoCompactThreshold,
                    autoCompactPreserve =
                            autoCompactPreserveText.toLongOrNull()?.coerceIn(0L, 2_000_000L)
                                    ?: preset.autoCompactPreserve,
                    autoCompactBudget =
                            autoCompactBudgetText.toLongOrNull()?.coerceIn(1L, 2_000_000L)
                                    ?: preset.autoCompactBudget,
                    retryTimes = retryTimesText.toIntOrNull()?.coerceIn(0, 20)?.toUInt()
                                    ?: preset.retryTimes,
                    retryInterval = retryIntervalText.toFloatOrNull()?.coerceIn(0f, 600f)
                                    ?: preset.retryInterval,
                    effort = reasoningEffort,
                    autoCompactReasoningEffort = autoCompactReasoningEffort,
                    api = api
            )
    )
  }

  BackHandler { onCancel() }
  Dialog(
          onDismissRequest = onCancel,
          properties =
                  DialogProperties(usePlatformDefaultWidth = false, decorFitsSystemWindows = false)
  ) {
    val dialogView = LocalView.current
    val density = LocalDensity.current
    var imeBottomPx by remember { mutableIntStateOf(0) }
    var topInsetPx by remember { mutableIntStateOf(0) }
    DisposableEffect(dialogView, theme.dark) {
      val window = dialogView.findDialogWindow()
      val decor = window?.decorView ?: dialogView.rootView
      if (window != null) {
        val attrs = window.attributes
        attrs.flags = attrs.flags or android.view.WindowManager.LayoutParams.FLAG_LAYOUT_IN_SCREEN
        if (android.os.Build.VERSION.SDK_INT >= android.os.Build.VERSION_CODES.R) {
          attrs.fitInsetsTypes = 0
          attrs.layoutInDisplayCutoutMode =
                  android.view.WindowManager.LayoutParams.LAYOUT_IN_DISPLAY_CUTOUT_MODE_ALWAYS
        }
        window.attributes = attrs
        WindowCompat.setDecorFitsSystemWindows(window, false)
        window.setSoftInputMode(android.view.WindowManager.LayoutParams.SOFT_INPUT_ADJUST_NOTHING)
        window.statusBarColor = android.graphics.Color.TRANSPARENT
        WindowCompat.getInsetsController(window, decor)?.apply {
          isAppearanceLightStatusBars = !theme.dark
          hide(WindowInsetsCompat.Type.statusBars())
          systemBarsBehavior = WindowInsetsControllerCompat.BEHAVIOR_SHOW_TRANSIENT_BARS_BY_SWIPE
        }
      }
      val listener =
              View.OnApplyWindowInsetsListener { v, insets ->
                val compat = WindowInsetsCompat.toWindowInsetsCompat(insets, v)
                topInsetPx =
                        maxOf(
                                compat.getInsets(WindowInsetsCompat.Type.systemBars()).top,
                                compat.getInsets(WindowInsetsCompat.Type.displayCutout()).top
                        )
                imeBottomPx =
                        maxOf(
                                compat.getInsets(WindowInsetsCompat.Type.ime()).bottom,
                                compat.getInsets(WindowInsetsCompat.Type.navigationBars()).bottom
                        )
                insets
              }
      decor.setOnApplyWindowInsetsListener(listener)
      ViewCompat.requestApplyInsets(decor)
      onDispose { decor.setOnApplyWindowInsetsListener(null) }
    }
    InterfaceTextSize {
      Surface(modifier = Modifier.fillMaxSize().background(theme.canvas), color = theme.canvas) {
        Column(
                Modifier.fillMaxSize()
                        .padding(
                                top = with(density) { topInsetPx.toDp() },
                                bottom = with(density) { imeBottomPx.toDp() }
                        )
        ) {
          Row(
                  Modifier.fillMaxWidth()
                          .padding(start = 8.dp, end = 8.dp, top = 8.dp, bottom = 4.dp),
                  verticalAlignment = Alignment.CenterVertically
          ) {
            if (theme.manuscript) {
              Box(
                      Modifier.size(48.dp).clickable { onCancel() },
                      contentAlignment = Alignment.Center
              ) { Text("\u261C", color = theme.ink, fontSize = 22.sp) }
              Spacer(Modifier.width(4.dp))
            } else {
              IconButton(onClick = onCancel) {
                Icon(Icons.AutoMirrored.Filled.ArrowBack, tr("Back"), tint = theme.ink)
              }
            }
            Text(
                    tr("Provider preset"),
                    color = theme.ink,
                    fontFamily = theme.displayFamily,
                    fontSize = 17.sp,
                    fontWeight = FontWeight.SemiBold,
                    letterSpacing = 0.4.sp,
                    maxLines = 1,
                    modifier = Modifier.weight(1f)
            )
            if (onDelete != null) {
              TextButton(onClick = { confirmDelete = true }) {
                Text(tr("Delete"), color = theme.muted)
              }
              Spacer(Modifier.width(4.dp))
            }
            TextButton(onClick = { save() }) { Text(tr("Save"), color = theme.accent) }
          }
          Box(Modifier.fillMaxWidth().height(1.dp).background(theme.line))
          Column(
                  Modifier.weight(1f)
                          .fillMaxWidth()
                          .verticalScroll(rememberScrollState())
                          .padding(16.dp),
                  verticalArrangement = Arrangement.spacedBy(10.dp)
          ) {
            SettingField("Name", name, { name = it }, "e.g. OpenAI", theme)
            SettingField("Base URL", baseUrl, { baseUrl = it }, "https://api.openai.com/v1", theme)
            SettingField("Model", model, { model = it }, "gpt-4o-mini", theme)
            Text(
                    tr("API"),
                    color = theme.muted,
                    fontSize = 10.sp,
                    letterSpacing = 1.sp,
                    fontWeight = FontWeight.SemiBold
            )
            Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
              ApiKind.values().forEach { kind ->
                FilterChip(
                        selected = api == kind,
                        onClick = { api = kind },
                        label = { Text(localizedApiKindLabel(kind)) },
                        leadingIcon = null,
                        colors = filterChipColors(theme)
                )
              }
            }
            Text(
                    tr("Chat Completions uses /chat/completions; Responses uses the newer /responses endpoint."),
                    color = theme.muted,
                    fontSize = 11.sp,
                    lineHeight = 16.sp
            )
            SettingField(
                    "API key",
                    apiKey,
                    { apiKey = it },
                    "Paste your API key",
                    theme,
                    secret = true
            )
            Row(verticalAlignment = Alignment.CenterVertically) {
              Column(Modifier.weight(1f)) {
                Text(
                        tr("Allow self-signed certificates"),
                        color = theme.ink,
                        fontSize = 13.sp,
                        fontWeight = FontWeight.SemiBold
                )
                Text(
                        tr("Disables certificate and hostname verification. Use only with trusted endpoints."),
                        color = theme.muted,
                        fontSize = 11.sp,
                        lineHeight = 15.sp
                )
              }
              Switch(checked = acceptInvalidCerts, onCheckedChange = { acceptInvalidCerts = it })
            }
            Row(verticalAlignment = Alignment.CenterVertically) {
              Column(Modifier.weight(1f)) {
                Text(
                        tr("Reads pictures"),
                        color = theme.ink,
                        fontSize = 13.sp,
                        fontWeight = FontWeight.SemiBold
                )
                Text(
                        tr(
                                "Offers the picture inspector to models that accept image input. Leave off for text-only models."
                        ),
                        color = theme.muted,
                        fontSize = 11.sp,
                        lineHeight = 15.sp
                )
              }
              Switch(checked = supportsVision, onCheckedChange = { supportsVision = it })
            }
            SettingField(
                    "Request timeout (seconds)",
                    requestTimeoutText,
                    { requestTimeoutText = it },
                    "180",
                    theme,
                    number = true
            )
            Row(horizontalArrangement = Arrangement.spacedBy(10.dp)) {
              SettingField(
                      "Max input tokens",
                      maxInputTokensText,
                      { maxInputTokensText = it },
                      "200000",
                      theme,
                      Modifier.weight(1f),
                      number = true
              )
              SettingField(
                      "Response budget",
                      responseBudgetText,
                      { responseBudgetText = it },
                      "0",
                      theme,
                      Modifier.weight(1f),
                      number = true
              )
            }
            Text(
                    tr("A request is refused when its estimated input crosses the max input limit. The response budget caps one reply; set 0 to let the provider decide."),
                    color = theme.muted,
                    fontSize = 11.sp,
                    lineHeight = 16.sp
            )
            Text(
                    tr("REASONING"),
                    color = theme.muted,
                    fontSize = 10.sp,
                    letterSpacing = 1.sp,
                    fontWeight = FontWeight.SemiBold
            )
            Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
              listOf("none" to "None", "low" to "Low", "high" to "High").forEach { (value, label) ->
                FilterChip(
                        selected = reasoningEffort == value,
                        onClick = { reasoningEffort = value },
                        label = { Text(tr(label)) },
                        leadingIcon = null,
                        colors = filterChipColors(theme)
                )
              }
            }
            Text(
                    tr("How hard the model thinks before replying for this provider. Summaries never ask for reasoning."),
                    color = theme.muted,
                    fontSize = 11.sp,
                    lineHeight = 16.sp
            )
            Row(horizontalArrangement = Arrangement.spacedBy(10.dp)) {
              SettingField(
                      "Auto compact threshold",
                      autoCompactThresholdText,
                      { autoCompactThresholdText = it },
                      "100000",
                      theme,
                      Modifier.weight(1f),
                      number = true
              )
              SettingField(
                      "Auto compact preserve",
                      autoCompactPreserveText,
                      { autoCompactPreserveText = it },
                      "4000",
                      theme,
                      Modifier.weight(1f),
                      number = true
              )
            }
            Row(horizontalArrangement = Arrangement.spacedBy(10.dp)) {
              SettingField(
                      "Auto compact budget",
                      autoCompactBudgetText,
                      { autoCompactBudgetText = it },
                      "4000",
                      theme,
                      Modifier.weight(1f),
                      number = true
              )
              SettingField(
                      "Retry times",
                      retryTimesText,
                      { retryTimesText = it },
                      "2",
                      theme,
                      Modifier.weight(1f),
                      number = true
              )
            }
            SettingField(
                    "Retry interval (seconds)",
                    retryIntervalText,
                    { retryIntervalText = it },
                    "3",
                    theme,
                    number = true
            )
            Text(
                    tr("Auto compact triggers when the measured context reaches the threshold in tokens; 0 turns it off. The preserve amount keeps the newest messages verbatim and the budget caps the summary request."),
                    color = theme.muted,
                    fontSize = 11.sp,
                    lineHeight = 16.sp
            )
            Text(
                    tr("AUTO COMPACT REASONING"),
                    color = theme.muted,
                    fontSize = 10.sp,
                    letterSpacing = 1.sp,
                    fontWeight = FontWeight.SemiBold
            )
            Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
              listOf("none" to "None", "low" to "Low", "high" to "High").forEach { (value, label) ->
                FilterChip(
                        selected = autoCompactReasoningEffort == value,
                        onClick = { autoCompactReasoningEffort = value },
                        label = { Text(tr(label)) },
                        leadingIcon = null,
                        colors = filterChipColors(theme)
                )
              }
            }
            Text(
                    tr("Reasoning effort used while writing the compact summary. Summaries can stay low even when replies think harder."),
                    color = theme.muted,
                    fontSize = 11.sp,
                    lineHeight = 16.sp
            )
            Text(
                    tr("The key is saved in this app's private storage on this device. Use HTTPS endpoints."),
                    color = theme.muted,
                    fontSize = 11.sp,
                    lineHeight = 16.sp
            )
          }
        }
      }
    }
  }
  if (confirmDelete) {
    AlertDialog(
            onDismissRequest = { confirmDelete = false },
            title = { Text(tr("Delete?")) },
            text = {
              Text(tr("This will be removed permanently. This cannot be undone."))
            },
            confirmButton = {
              TextButton(
                      onClick = {
                        confirmDelete = false
                        onDelete?.invoke()
                      }
              ) { Text(tr("Delete")) }
            },
            dismissButton = {
              TextButton(onClick = { confirmDelete = false }) { Text(tr("Cancel")) }
            }
    )
  }
}

/**
 * Compose's Dialog content lives in a DialogLayout, which is the window provider for the dialog's
 * own window. Climb to it so the window can be reached from inside the dialog content.
 */
private fun View.findDialogWindow(): android.view.Window? {
  if (this is DialogWindowProvider) return window
  var parent: android.view.ViewParent? = this.parent
  while (parent != null) {
    if (parent is DialogWindowProvider) return parent.window
    parent = parent.parent
  }
  return null
}

/** Shared confirmation shown before throwing away unsaved edits on any page. */
@Composable
internal fun DiscardChangesDialog(
        theme: AppTheme,
        onDiscard: () -> Unit,
        onKeepEditing: () -> Unit
) {
  AlertDialog(
          onDismissRequest = onKeepEditing,
          title = { Text(tr("Discard changes?")) },
          text = {
            Text(tr("You have unsaved changes. If you leave now they will be lost."))
          },
          confirmButton = {
            TextButton(onClick = onDiscard) { Text(tr("Discard"), color = theme.danger) }
          },
          dismissButton = {
            TextButton(onClick = onKeepEditing) { Text(tr("Keep editing")) }
          },
          containerColor = theme.surface,
          titleContentColor = theme.ink,
          textContentColor = theme.muted
  )
}
