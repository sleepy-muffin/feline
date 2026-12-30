package top.felineio.feline.android.ui

import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.layout.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import top.felineio.feline.android.utils.*
import java.io.File
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.launch

/** What the update card is doing right now. */
private sealed interface UpdateStage {
    data object Idle : UpdateStage

    data object Checking : UpdateStage

    data object Current : UpdateStage

    data class Downloading(val done: Long, val total: Long) : UpdateStage

    data object Verifying : UpdateStage

    data object Installing : UpdateStage

    data object Asked : UpdateStage

    data class Failed(val message: String) : UpdateStage
}

/** True while a check or a download owns the card, so its buttons stay out of the way. */
private val UpdateStage.busy: Boolean
    get() =
            this is UpdateStage.Checking ||
                    this is UpdateStage.Downloading ||
                    this is UpdateStage.Verifying

/** The Update section of the application settings page. */
@Composable
internal fun UpdatesCard(theme: AppTheme) {
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    var release by remember { mutableStateOf(availableRelease) }
    var stage by remember { mutableStateOf<UpdateStage>(UpdateStage.Idle) }
    var downloaded by remember { mutableStateOf<File?>(null) }
    var checkOnLaunch by remember { mutableStateOf(checksOnLaunch(context)) }

    // The launch check may finish after this page is composed, or the page may open afterwards.
    LaunchedEffect(availableRelease) {
        val found = availableRelease
        if (found != null) release = found
    }

    // Returning from the unknown-sources screen: install at once when the permission was granted.
    val gate =
            rememberLauncherForActivityResult(ActivityResultContracts.StartActivityForResult()) {
                val apk = downloaded ?: return@rememberLauncherForActivityResult
                if (canInstallPackages(context)) {
                    stage = UpdateStage.Installing
                    installNow(context, apk)?.let { stage = UpdateStage.Failed(it) }
                } else {
                    stage = UpdateStage.Asked
                }
            }

    fun startInstall(apk: File) {
        downloaded = apk
        if (canInstallPackages(context)) {
            stage = UpdateStage.Installing
            installNow(context, apk)?.let { stage = UpdateStage.Failed(it) }
        } else {
            stage = UpdateStage.Asked
            runCatching { gate.launch(installPermissionIntent(context)) }.onFailure {
                stage = UpdateStage.Failed(it.message ?: tr("Could not start the installer."))
            }
        }
    }

    fun startDownload(file: UpdateFile, target: UpdateRelease) {
        scope.launch {
            stage = UpdateStage.Downloading(0L, file.size ?: 0L)
            try {
                val apk =
                        prepareUpdate(context, target) { progress ->
                            stage =
                                    when (progress) {
                                        is UpdateProgress.Downloading ->
                                                UpdateStage.Downloading(
                                                        progress.done,
                                                        progress.total
                                                )
                                        UpdateProgress.Verifying -> UpdateStage.Verifying
                                    }
                        }
                startInstall(apk)
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (failure: Exception) {
                stage = UpdateStage.Failed(failure.message ?: tr("Could not download the update."))
            }
        }
    }

    fun startCheck() {
        scope.launch {
            stage = UpdateStage.Checking
            when (val result = checkForUpdate(context)) {
                is UpdateCheck.Available -> {
                    release = result.release
                    availableRelease = result.release
                    stage = UpdateStage.Idle
                }
                is UpdateCheck.UpToDate -> {
                    release = null
                    availableRelease = null
                    stage = UpdateStage.Current
                }
                is UpdateCheck.Failed ->
                        stage =
                                UpdateStage.Failed(
                                        tr("Could not check for updates: %s", result.reason)
                                )
            }
        }
    }

    SectionCard("Update", theme) {
        Text(
                tr(
                        "Feline checks the download server for a newer release and offers to install it."
                ),
                color = theme.muted,
                fontSize = 12.sp,
                lineHeight = 17.sp
        )
        Row(
                Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(10.dp)
        ) {
            Switch(
                    checked = checkOnLaunch,
                    onCheckedChange = {
                        checkOnLaunch = it
                        setChecksOnLaunch(context, it)
                    }
            )
            Text(
                    tr("Check for updates on launch"),
                    color = theme.ink,
                    fontSize = 13.sp,
                    modifier = Modifier.weight(1f)
            )
        }
        val current = release
        if (current != null) {
            Text(
                    tr("A new release is available: %s", current.version),
                    color = theme.accent,
                    fontSize = 13.sp,
                    fontWeight = FontWeight.SemiBold
            )
            if (current.notes.isNotBlank()) {
                Text(current.notes, color = theme.muted, fontSize = 12.sp, lineHeight = 17.sp)
            }
        }
        when (val state = stage) {
            UpdateStage.Idle -> Unit
            UpdateStage.Checking -> UpdateLine(tr("Checking for updates…"), theme.muted)
            UpdateStage.Current -> UpdateLine(tr("You are up to date."), theme.muted)
            UpdateStage.Verifying -> UpdateLine(tr("Verifying the download…"), theme.muted)
            UpdateStage.Installing -> UpdateLine(tr("Installing…"), theme.muted)
            UpdateStage.Asked ->
                    UpdateLine(
                            tr("Allow Feline to install unknown apps, then tap Install again."),
                            theme.danger
                    )
            is UpdateStage.Failed -> UpdateLine(state.message, theme.danger)
            is UpdateStage.Downloading -> {
                val fraction =
                        if (state.total > 0L) {
                            (state.done.toFloat() / state.total.toFloat()).coerceIn(0f, 1f)
                        } else 0f
                LinearProgressIndicator(
                        progress = { fraction },
                        modifier = Modifier.fillMaxWidth(),
                        color = theme.accent,
                        trackColor = theme.line
                )
                UpdateLine(
                        tr("Downloading %s of %s", humanSize(state.done), humanSize(state.total)),
                        theme.muted
                )
            }
        }
        if (current != null && !stage.busy) {
            val file = fileForDevice(current)
            if (file == null) {
                UpdateLine(tr("No download matches this device."), theme.danger)
            } else {
                OutlinedButton(
                        onClick = { startDownload(file, current) },
                        modifier = Modifier.fillMaxWidth()
                ) { Text(tr("Download and install")) }
            }
        }
        if (!stage.busy && stage !is UpdateStage.Installing) {
            OutlinedButton(onClick = { startCheck() }, modifier = Modifier.fillMaxWidth()) {
                Text(tr("Check for updates"))
            }
        }
    }
}

/** One line of update status, in the given colour. */
@Composable
private fun UpdateLine(text: String, color: Color) {
    Text(text, color = color, fontSize = 12.sp, lineHeight = 17.sp)
}

/** Starts the system installer, returning a message when the intent cannot be resolved. */
private fun installNow(context: android.content.Context, apk: File): String? =
        runCatching { installApk(context, apk) }.exceptionOrNull()?.let {
            it.message ?: tr("Could not start the installer.")
        }
