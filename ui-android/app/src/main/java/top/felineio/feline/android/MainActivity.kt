package top.felineio.feline.android

import android.app.Activity
import android.content.ClipData
import android.content.Context
import android.content.Intent
import android.net.Uri
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.widget.Toast
import androidx.activity.ComponentActivity
import androidx.activity.compose.BackHandler
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.compose.setContent
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.animation.core.Animatable
import androidx.compose.animation.core.tween
import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material.icons.filled.MoreVert
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.toArgb
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalLifecycleOwner
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.text.withStyle
import androidx.compose.ui.unit.Density
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.core.content.FileProvider
import androidx.core.view.WindowCompat
import androidx.core.view.WindowInsetsCompat
import androidx.core.view.WindowInsetsControllerCompat
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.LifecycleEventObserver
import androidx.lifecycle.lifecycleScope
import top.felineio.feline.android.ui.*
import top.felineio.feline.android.utils.*
import java.io.File
import java.time.LocalDate
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicReference
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import uniffi.feline_ffi.*

class MainActivity : ComponentActivity() {
    private val sharedUris = mutableStateListOf<Uri>()
    private var browser: BrowserHost? = null

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        prepareLanguage(this)
        ensureLibraryFolders(this)
        if (savedInstanceState == null) collectShared(intent)
        val prefs = getSharedPreferences("composer", MODE_PRIVATE)
        // The model's browsing happens here, inside the app: a page it opens can be shown to
        // the reader when only a human can pass a bot check, and its cookies stay in our own
        // storage rather than in a system browser we cannot read.
        val host = BrowserHost(this)
        browser = host
        // A database the user imported is moved into place here, before anything opens it
        // (the staging and recovery rules live in utils/Files.kt).
        applyPendingDatabaseImport(filesDir)
        val openStore = {
            FelineStore.newWithBrowser(
                    File(filesDir, DATABASE_FILE).absolutePath,
                    File(filesDir, "feline.json").absolutePath,
                    host
            )
        }
        val firstAttempt = runCatching { openStore() }
        val store: FelineStore
        if (firstAttempt.isSuccess) {
            store = firstAttempt.getOrThrow()
        } else {
            // A database the user imported is tried first; when it cannot be opened, put
            // back the one it replaced so the app still starts.
            val retry =
                    if (restorePreviousDatabase(filesDir)) runCatching { openStore() }.getOrNull()
                    else null
            if (retry == null) {
                val message =
                        firstAttempt.exceptionOrNull()?.message
                                ?: tr("The database could not be opened.")
                setContent {
                    MaterialTheme {
                        Box(
                                Modifier.fillMaxSize().padding(24.dp),
                                contentAlignment = Alignment.Center
                        ) { Text(tr("Feline could not start: %s", message)) }
                    }
                }
                return
            }
            store = retry
            Toast.makeText(
                            this,
                            tr(
                                    "The imported database could not be opened; the previous one was restored."
                            ),
                            Toast.LENGTH_LONG
                    )
                    .show()
        }
        val initialChats = runCatching { store.loadChats() }.getOrDefault(emptyList())
        val initialProjects = runCatching { store.loadProjects() }.getOrDefault(emptyList())
        val initialRules = runCatching { store.loadRules() }.getOrDefault(emptyList())
        val initialPresets = runCatching { store.loadPresets() }.getOrDefault(emptyList())
        val savedActive = runCatching { store.loadActivePreset() }.getOrDefault(0u)
        val initialActive =
                if (initialPresets.isEmpty()) 0u
                else savedActive.toInt().coerceIn(0, initialPresets.size - 1).toUInt()
        if (initialPresets.isNotEmpty() && initialActive != savedActive) {
            runCatching { store.saveActivePreset(initialActive) }
        }
        setContent {
            prepareFontFamilies(LocalContext.current)
            var themeId by remember { mutableStateOf(themeById(prefs.getString("theme", null)).id) }
            val theme = themeById(themeId)
            SideEffect {
                val window = this@MainActivity.window
                // Draw under the system bars and hide the status bar: a manuscript page should
                // reach the
                // top edge, with no clock or notification icons ruling a line across the parchment.
                WindowCompat.setDecorFitsSystemWindows(window, false)
                window.statusBarColor = android.graphics.Color.TRANSPARENT
                window.navigationBarColor = theme.canvas.toArgb()
                WindowInsetsControllerCompat(window, window.decorView).apply {
                    isAppearanceLightStatusBars = !theme.dark
                    isAppearanceLightNavigationBars = !theme.dark
                    hide(WindowInsetsCompat.Type.statusBars())
                    systemBarsBehavior =
                            WindowInsetsControllerCompat.BEHAVIOR_SHOW_TRANSIENT_BARS_BY_SWIPE
                }
            }
            MaterialTheme(colorScheme = theme.colorScheme(), typography = theme.typography()) {
                val baseDensity = LocalDensity.current
                val scale = uiScale()
                CompositionLocalProvider(
                        LocalTextStyle provides MaterialTheme.typography.bodyLarge,
                        LocalDensity provides
                                Density(baseDensity.density, baseDensity.fontScale * scale)
                ) {
                    var active by remember { mutableStateOf(initialActive) }
                    ComposerScreen(
                            store = store,
                            browser = host,
                            initialChats = initialChats,
                            initialProjects = initialProjects,
                            initialRules = initialRules,
                            initialPresets = initialPresets,
                            active = active,
                            onActiveChange = { updated ->
                                active = updated
                                runCatching { store.saveActivePreset(updated) }
                            },
                            theme = theme,
                            onThemeChange = { id ->
                                themeId = id
                                prefs.edit().putString("theme", id).apply()
                            },
                            sharedUris = sharedUris,
                            onSharedConsumed = { consumed -> sharedUris.removeAll(consumed) }
                    )
                }
            }
        }
        if (checksOnLaunch(this)) {
            lifecycleScope.launch {
                val result = checkForUpdate(applicationContext)
                if (result is UpdateCheck.Available) {
                    availableRelease = result.release
                    if (announceOnce(this@MainActivity, result.release)) {
                        Toast.makeText(
                                        this@MainActivity,
                                        tr(
                                                "A new release of Feline is available: %s",
                                                result.release.version
                                        ),
                                        Toast.LENGTH_LONG
                                )
                                .show()
                    }
                }
            }
        }
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        setIntent(intent)
        collectShared(intent)
    }

    override fun onDestroy() {
        // The page is a live WebView; release it with the same lifetime as the activity.
        browser?.destroy()
        browser = null
        super.onDestroy()
    }

    private fun collectShared(intent: Intent?) {
        if (intent == null) return
        val uris = mutableListOf<Uri>()
        when (intent.action) {
            Intent.ACTION_SEND -> {
                @Suppress("DEPRECATION")
                (intent.getParcelableExtra(Intent.EXTRA_STREAM) as? Uri)?.let { uris.add(it) }
            }
            Intent.ACTION_SEND_MULTIPLE -> {
                @Suppress("DEPRECATION")
                val streams: ArrayList<Uri>? =
                        intent.getParcelableArrayListExtra(Intent.EXTRA_STREAM)
                if (streams != null) uris.addAll(streams)
            }
            else -> return
        }
        if (uris.isEmpty()) {
            val clip = intent.clipData
            if (clip != null) {
                for (index in 0 until clip.itemCount) {
                    clip.getItemAt(index).uri?.let { uris.add(it) }
                }
            }
        }
        if (uris.isNotEmpty()) sharedUris.addAll(uris)
    }
}

/**
 * Close Feline's process and start it again, so the store reopens the staged database. The launch
 * is handed to the system before the process exits, the way ProcessPhoenix does it.
 */
private fun restartFeline(context: Context) {
    val intent =
            Intent(context, MainActivity::class.java)
                    .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_CLEAR_TASK)
    context.startActivity(intent)
    (context as? Activity)?.finishAndRemoveTask()
    Runtime.getRuntime().exit(0)
}

internal data class DeleteTarget(val chatId: Long, val turnIndex: Int?)

/** A request to fork a conversation at one message, pending the reader's confirmation. */
internal data class BranchTarget(val chatId: Long, val turnIndex: Int)

/**
 * A request to rewrite one stored message. A null turnIndex targets the pending prompt; edits only
 * touch history and never generate.
 */
internal data class EditTarget(
        val chatId: Long,
        val turnIndex: Int?,
        val title: String,
        val initial: String
)

/** The exact request and any reasoning from the last reply, kept in memory for inspection. */
internal data class LastRequest(
        val prompt: String = "",
        val system: String = "",
        val reasoning: String = "",
        val requestBody: String = ""
)

/** A reply, reasoning block or tool traffic shown live while a turn streams in. */
internal sealed interface LiveRow {
    data class Prompt(val text: String) : LiveRow

    data class Reasoning(val text: String) : LiveRow

    data class Text(val text: String) : LiveRow

    data class Compaction(val text: String) : LiveRow

    /**
     * A tool call or its result. A result may carry the pictures it produced (a `view_picture`
     * capture); the turn stores them before it reports the result, so they are attached here
     * instead of waiting for the transcript to reload.
     */
    data class Tool(
        val name: String,
        val text: String,
        val isResult: Boolean,
        val pictures: List<Picture> = emptyList()
    ) : LiveRow
}

internal enum class Page {
    LIST,
    CHAT,
    SETTINGS,
    SESSION,
    PROJECT,
    WORKSPACE,
    TERMINAL
}

@OptIn(ExperimentalFoundationApi::class)
@Composable
internal fun ComposerScreen(
        store: FelineStore,
        browser: BrowserHost,
        initialChats: List<Chat>,
        initialProjects: List<Project>,
        initialRules: List<Rule>,
        initialPresets: List<ProviderPreset>,
        active: UInt,
        onActiveChange: (UInt) -> Unit,
        theme: AppTheme,
        onThemeChange: (String) -> Unit,
        sharedUris: List<Uri> = emptyList(),
        onSharedConsumed: (List<Uri>) -> Unit = {}
) {
    val chats = remember { mutableStateListOf<Chat>().apply { addAll(initialChats) } }
    val projects = remember { mutableStateListOf<Project>().apply { addAll(initialProjects) } }
    val rules = remember { mutableStateListOf<Rule>().apply { addAll(initialRules) } }
    val presets = remember { mutableStateListOf<ProviderPreset>().apply { addAll(initialPresets) } }
    var currentId by remember { mutableStateOf<Long?>(null) }
    // Which project view is open; also the folder a new chat joins while it is showing.
    var currentProjectId by remember { mutableStateOf<Long?>(null) }
    var page by remember { mutableStateOf(Page.LIST) }
    var prompt by remember { mutableStateOf("") }
    var busy by remember { mutableStateOf(false) }
    var steerPending by remember { mutableStateOf(false) }
    val cancelRequested = remember { AtomicBoolean(false) }
    val pendingSteer = remember { AtomicReference<String?>(null) }
    var compacting by remember { mutableStateOf(false) }
    var status by remember { mutableStateOf<String?>(null) }
    var livePrompt by remember { mutableStateOf("") }
    var liveUsage by remember { mutableStateOf<Triple<Long, Long, Long>?>(null) }
    val liveRows = remember { mutableStateListOf<LiveRow>() }
    // Pictures live in the database, not in `Chat`: the transcript reloads them on demand so
    // megabytes of JPEG never travel back into Rust on a save or a send.
    var pictures by remember { mutableStateOf<List<Picture>>(emptyList()) }
    // Attached files are only references to files already in `Attachments/`: the queue lives in
    // memory like the draft, so no save, no send and no database ever carries file bytes.
    var attachments by remember { mutableStateOf<List<AttachmentItem>>(emptyList()) }
    var attachmentsOpen by remember { mutableStateOf(false) }
    var error by remember { mutableStateOf<String?>(null) }
    var deleteTarget by remember { mutableStateOf<DeleteTarget?>(null) }
    var branchTarget by remember { mutableStateOf<BranchTarget?>(null) }
    var deleteChatId by remember { mutableStateOf<Long?>(null) }
    var renameTarget by remember { mutableStateOf<Project?>(null) }
    var inspectOpen by remember { mutableStateOf(false) }
    var editingMessage by remember { mutableStateOf<EditTarget?>(null) }
    // Pages with editable forms report their dirty state here so back/close can offer to discard.
    var sessionDirty by remember { mutableStateOf(false) }
    var settingsDirty by remember { mutableStateOf(false) }
    var discardPromptPage by remember { mutableStateOf<Page?>(null) }
    var sharedFeedback by remember { mutableStateOf<SharedFeedback?>(null) }
    val scope = rememberCoroutineScope()
    val context = LocalContext.current
    val workspace = remember { File(context.filesDir, "workspace") }
    // Reading a reply aloud lives with this screen: leaving the chat, sending a prompt, or putting
    // the phone away ends it, and its settings sit in the same `composer` preferences as the theme
    // and the fonts. The player owns no service and no core state.
    val speech = remember { SpeechPlayer(context) }
    var speakingTurnId by remember { mutableStateOf<Long?>(null) }
    var speechPreparing by remember { mutableStateOf(false) }
    var speechError by remember { mutableStateOf<String?>(null) }
    LaunchedEffect(sharedUris.toList()) {
        if (sharedUris.isEmpty()) return@LaunchedEffect
        val batch = sharedUris.toList()
        val added = mutableListOf<String>()
        val failed = mutableListOf<String>()
        withContext(Dispatchers.IO) {
            batch.forEach { uri ->
                copyUriToDirectory(context, uri, workspace)
                        .fold(
                                onSuccess = { added.add(it.name) },
                                onFailure = {
                                    failed.add(it.message ?: tr("Could not add this file."))
                                }
                        )
            }
        }
        onSharedConsumed(batch)
        sharedFeedback = SharedFeedback(added, failed)
    }
    val lastRequests = remember { mutableStateMapOf<Long, LastRequest>() }
    val lastRequestBodies = remember { ConcurrentHashMap<Long, String>() }
    val streamingChatId = remember { AtomicReference<Long?>(null) }
    LaunchedEffect(store) {
        store.setLogCallback(
                object : LogCallback {
                    override fun onLog(entry: LogEntry) {
                        val chatId = streamingChatId.get() ?: return
                        lastRequestBodies[chatId] = entry.request
                    }
                }
        )
    }
    fun toast(message: String, duration: Int = Toast.LENGTH_SHORT) {
        Toast.makeText(context, message, duration).show()
    }

    // A sheet laid out above an open keyboard is shorter than it should be, so the composer puts
    // the keyboard away before raising the attachment sheet.
    fun putKeyboardDown() {
        val window = (context as? Activity)?.window ?: return
        WindowInsetsControllerCompat(window, window.decorView)
                .hide(WindowInsetsCompat.Type.ime())
    }

    // A reading's "Preparing speech…" line is ours to clear: streaming may have put its own
    // status there meanwhile, and that one must survive.
    fun clearSpeechStatus(preparing: String) {
        if (!speechPreparing) return
        speechPreparing = false
        if (status == preparing) status = null
    }

    fun stopSpeech() {
        speech.stop()
        speakingTurnId = null
        clearSpeechStatus(tr("Preparing speech…"))
    }

    fun readOut(turn: Turn) {
        if (speakingTurnId == turn.id) {
            stopSpeech()
            return
        }
        if (speech.busy) {
            toast(tr("There's an on-going tts request."))
            return
        }
        stopSpeech()
        val settings = loadSpeechSettings(context)
        if (!settings.configured) {
            toast(tr("Add a Gemini API key in Settings to read messages aloud."))
            return
        }
        val preparing = tr("Preparing speech…")
        speakingTurnId = turn.id
        speechPreparing = true
        status = preparing
        speech.play(
                settings = settings,
                text = turn.text,
                nothingToRead = tr("Nothing to read aloud in this message."),
                onStarted = { clearSpeechStatus(preparing) },
                onFinished = {
                    speakingTurnId = null
                    clearSpeechStatus(preparing)
                },
                onEmpty = { message ->
                    speakingTurnId = null
                    clearSpeechStatus(preparing)
                    toast(message)
                },
                onError = { message ->
                    speakingTurnId = null
                    clearSpeechStatus(preparing)
                    speechError = message
                }
        )
    }

    // The settings card speaks a sample line with whatever is on screen unsaved-safe: its fields
    // save on every keystroke, so the trial uses the settings it is showing.
    fun playSpeechSample(settings: SpeechSettings) {
        if (speech.busy) {
            toast(tr("There's an on-going tts request."))
            return
        }
        if (!settings.configured) {
            toast(tr("Add a Gemini API key in Settings to read messages aloud."))
            return
        }
        speech.stop()
        speech.play(
                settings = settings,
                text = tr("Sample line for the voice test."),
                nothingToRead = tr("Nothing to read aloud in this message."),
                onStarted = {},
                onFinished = {},
                onEmpty = { message -> toast(message) },
                onError = { message -> speechError = message }
        )
    }

    // One launcher serves both entries in the sheet: its input names the types offered, and every
    // chosen file is copied into `Attachments/` whatever it is, so a queued row always points at a
    // real workspace path.
    val attachmentPicker =
            rememberLauncherForActivityResult(ActivityResultContracts.OpenMultipleDocuments()) {
                    uris ->
                if (uris.isEmpty()) return@rememberLauncherForActivityResult
                scope.launch {
                    val added = mutableListOf<AttachmentItem>()
                    val failed = mutableListOf<String>()
                    withContext(Dispatchers.IO) {
                        uris.forEach { uri ->
                            copyUriToDirectory(context, uri, File(workspace, ATTACHMENTS_FOLDER))
                                    .fold(
                                            onSuccess = { added.add(attachmentItem(workspace, it)) },
                                            onFailure = {
                                                failed.add(
                                                        it.message
                                                                ?: tr("Could not add this file.")
                                                )
                                            }
                                    )
                        }
                    }
                    if (added.isNotEmpty()) attachments = attachments + added
                    failed.firstOrNull()?.let { toast(it) }
                }
            }
    val pendingDownload = remember { AtomicReference<String?>(null) }
    val exportLauncher =
            rememberLauncherForActivityResult(ActivityResultContracts.CreateDocument("*/*")) { uri
                ->
                val relative = pendingDownload.getAndSet(null)
                if (uri != null && relative != null) {
                    scope.launch {
                        val result =
                                withContext(Dispatchers.IO) {
                                    val source =
                                            workspaceFile(workspace, relative)
                                                    ?: error(
                                                            tr(
                                                                    "The file is no longer in the workspace."
                                                            )
                                                    )
                                    copyFileToUri(context, source, uri)
                                }
                        result.onSuccess { toast(tr("Exported %s", relative)) }.onFailure {
                            toast(it.message ?: tr("Could not export this file."))
                        }
                    }
                }
            }

    // A picked file that passed the core's check, waiting for the import confirmation. The pair
    // is the cached copy and the one-line summary the dialog shows.
    var pendingDatabaseImport by remember { mutableStateOf<Pair<File, String>?>(null) }
    val databaseExportLauncher =
            rememberLauncherForActivityResult(ActivityResultContracts.CreateDocument("application/octet-stream")) { uri ->
                if (uri == null) return@rememberLauncherForActivityResult
                scope.launch {
                    val result =
                            withContext(Dispatchers.IO) {
                                runCatching {
                                    // A fresh name every time: the snapshot path must not
                                    // exist, and core will not delete a file it did not
                                    // create, so nothing pre-existing is ever touched.
                                    val snapshot =
                                            File(
                                                    context.cacheDir,
                                                    "feline-export-${System.currentTimeMillis()}.db"
                                            )
                                    try {
                                        store.exportDatabase(snapshot.absolutePath)
                                        copyFileToUri(context, snapshot, uri).getOrThrow()
                                    } finally {
                                        snapshot.delete()
                                    }
                                }
                            }
                    result.onSuccess { toast(tr("The database was exported.")) }.onFailure {
                        toast(it.message ?: tr("Could not export the database."))
                    }
                }
            }
    val databaseImportLauncher =
            rememberLauncherForActivityResult(ActivityResultContracts.OpenDocument()) { uri ->
                if (uri == null) return@rememberLauncherForActivityResult
                scope.launch {
                    val result =
                            withContext(Dispatchers.IO) {
                                runCatching {
                                    val candidate = File(context.cacheDir, "feline-import.db")
                                    if (candidate.exists() && !candidate.delete()) {
                                        error(tr("That file cannot be imported."))
                                    }
                                    copyUriToFile(context, uri, candidate).getOrThrow()
                                    candidate to store.inspectDatabase(candidate.absolutePath)
                                }
                            }
                    result.onSuccess { pendingDatabaseImport = it }.onFailure {
                        toast(it.message ?: tr("That file cannot be imported."))
                    }
                }
            }
    val pendingImport = pendingDatabaseImport
    if (pendingImport != null) {
        val (importFile, importSummary) = pendingImport
        fun discardImport() {
            pendingDatabaseImport = null
            importFile.delete()
        }
        AlertDialog(
                onDismissRequest = { discardImport() },
                title = { Text(tr("Import database?")) },
                text = {
                    Text(
                            tr(
                                    "Importing replaces every conversation, preset and rule in the app's database with this file (%s). Feline will close and restart to load it. This cannot be undone.",
                                    importSummary
                            )
                    )
                },
                confirmButton = {
                    TextButton(
                            onClick = {
                                pendingDatabaseImport = null
                                scope.launch {
                                    val staged =
                                            withContext(Dispatchers.IO) {
                                                runCatching {
                                                    stageDatabaseImport(context.filesDir, importFile)
                                                            .getOrThrow()
                                                    importFile.delete()
                                                }
                                            }
                                    staged.onSuccess { restartFeline(context) }.onFailure {
                                        importFile.delete()
                                        toast(it.message ?: tr("Could not import the database."))
                                    }
                                }
                            }
                    ) { Text(tr("Import"), color = theme.danger) }
                },
                dismissButton = {
                    TextButton(onClick = { discardImport() }) { Text(tr("Cancel")) }
                }
        )
    }

    fun exportFile(relative: String) {
        if (workspaceFile(workspace, relative) == null) {
            toast(tr("That file is no longer in the workspace."))
            return
        }
        pendingDownload.set(relative)
        exportLauncher.launch(relative.substringAfterLast('/').ifBlank { "download" })
    }

    fun shareFile(relative: String) {
        val source = workspaceFile(workspace, relative)
        if (source == null) {
            toast(tr("That file is no longer in the workspace."))
            return
        }
        runCatching {
            val uri =
                    FileProvider.getUriForFile(
                            context,
                            "${context.packageName}.fileprovider",
                            source
                    )
            val mime = context.contentResolver.getType(uri) ?: "application/octet-stream"
            val send =
                    Intent(Intent.ACTION_SEND).apply {
                        type = mime
                        putExtra(Intent.EXTRA_STREAM, uri)
                        clipData = ClipData.newRawUri(source.name, uri)
                        addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
                    }
            val chooser = Intent.createChooser(send, tr("Share %s", source.name))
            chooser.addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
            context.startActivity(chooser)
        }
                .onFailure { toast(it.message ?: tr("Could not share this file.")) }
    }

    fun persist(chat: Chat) {
        val index = chats.indexOfFirst { it.id == chat.id }
        if (index >= 0) chats[index] = chat
        runCatching { store.saveChat(chat) }.onFailure {
            error = it.message ?: tr("Could not save this conversation.")
        }
    }

    fun refreshProjects() {
        runCatching { store.loadProjects() }.onSuccess { loaded ->
            projects.clear()
            projects.addAll(loaded)
        }
    }

    fun moveChatToProject(chat: Chat, projectId: Long) {
        persist(chat.copy(projectId = projectId))
        // A move changes which folder leads the list, so re-read the order.
        refreshProjects()
    }

    fun createProject(name: String): Project? {
        val created =
                runCatching { store.createProject(name) }
                        .onFailure { error = it.message ?: tr("Could not create the project.") }
                        .getOrNull() ?: return null
        refreshProjects()
        return projects.firstOrNull { it.id == created }
                ?: Project(id = created, name = name, lastAt = null)
    }

    fun renameProject(project: Project, name: String) {
        runCatching { store.renameProject(project.id, name) }
                .onSuccess { refreshProjects() }
                .onFailure { error = it.message ?: tr("Could not rename the project.") }
    }

    fun deleteProject(project: Project) {
        runCatching { store.deleteProject(project.id) }
                .onSuccess {
                    // The store ungrouped the chats; mirror it in memory so they return to the
                    // root list even before the next reload.
                    for (index in chats.indices) {
                        if (chats[index].projectId == project.id) {
                            chats[index] = chats[index].copy(projectId = 0)
                        }
                    }
                    if (currentProjectId == project.id) {
                        currentProjectId = null
                        page = Page.LIST
                    }
                    refreshProjects()
                }
                .onFailure { error = it.message ?: tr("Could not delete the project.") }
    }

    fun branchChat(chat: Chat, turnIndex: Int) {
        val turn = chat.turns.getOrNull(turnIndex) ?: return
        // A prompt is cut out of the history and waits in the composer to be rewritten. A reply
        // stays in the branch (forks after it, not before), and the composer is left alone: there
        // is nothing to rewrite in text that is already an answer.
        val keepTurn = turn.kind != 1L
        val cut = if (keepTurn) turnIndex + 1 else turnIndex
        val branch = store.branchFrom(chat.id, cut.toLong()) ?: return
        chats.add(0, branch)
        currentId = branch.id
        page = Page.CHAT
        if (!keepTurn) {
            prompt = turn.text
        }
        error = null
        toast(tr("Branched into a new session"))
    }

    fun sendMessage(chat: Chat) {
        if (busy || (prompt.isBlank() && attachments.isEmpty())) return
        val session = effectivePreset(chat, presets.toList(), active)
        if (session == null || session.apiKey.isBlank()) {
            currentId = chat.id
            page = Page.SESSION
            return
        }

        // The typed part and the attachment paths travel together, but only the typed part comes
        // back to the composer if the turn fails: the queue still holds the files.
        val typed = prompt.trim()
        val block = attachmentsBlock(attachments)
        val sent =
                when {
                    block.isEmpty() -> typed
                    typed.isEmpty() -> block
                    else -> "$typed\n\n$block"
                }
        val chatId = chat.id
        // A sent prompt takes the floor: reading aloud would talk over the new turn.
        stopSpeech()
        streamingChatId.set(chatId)
        prompt = ""
        error = null
        status = null
        compacting = false
        livePrompt = ""
        liveUsage = null
        liveRows.clear()
        cancelRequested.set(false)
        steerPending = false
        pendingSteer.set(null)
        busy = true
        var sawPrompt = false
        val handler = Handler(Looper.getMainLooper())
        scope.launch {
            val outcome =
                    withContext(Dispatchers.IO) {
                        // A turn writes a tool result's row and its pictures before it reports the
                        // result, so marking the newest picture already on disk lets a live row keep
                        // only the pictures this stream produced. A failed read leaves the mark
                        // unknown (`null`), and live rows then wait for the end-of-turn reload instead
                        // of guessing.
                        val loaded = runCatching { store.loadPictures(chatId) }
                        val pictureMark =
                                AtomicReference(
                                        loaded.getOrNull()
                                                ?.let { pictures -> pictures.maxOfOrNull { it.id } ?: 0L }
                                )
                        runCatching {
                            store.sendMessage(
                                    chatId = chat.id,
                                    workspace = workspace.absolutePath,
                                    prompt = sent,
                                    callback =
                                            object : TurnCallback {
                                                override fun onDelta(delta: String): Boolean {
                                                    handler.post {
                                                        compacting = false
                                                        status = null
                                                        val last = liveRows.lastOrNull()
                                                        if (last is LiveRow.Text) {
                                                            liveRows[liveRows.lastIndex] =
                                                                    last.copy(
                                                                            text = last.text + delta
                                                                    )
                                                        } else {
                                                            liveRows.add(LiveRow.Text(delta))
                                                        }
                                                    }
                                                    return !cancelRequested.get()
                                                }

                                                override fun onReasoning(delta: String) {
                                                    handler.post {
                                                        compacting = false
                                                        status = null
                                                        val last = liveRows.lastOrNull()
                                                        if (last is LiveRow.Reasoning) {
                                                            liveRows[liveRows.lastIndex] =
                                                                    last.copy(
                                                                            text = last.text + delta
                                                                    )
                                                        } else {
                                                            liveRows.add(LiveRow.Reasoning(delta))
                                                        }
                                                    }
                                                }

                                                override fun onCompactionDelta(delta: String) {
                                                    handler.post {
                                                        compacting = true
                                                        status = tr("Compacting conversation…")
                                                        val last = liveRows.lastOrNull()
                                                        if (last is LiveRow.Compaction) {
                                                            liveRows[liveRows.lastIndex] =
                                                                    last.copy(
                                                                            text = last.text + delta
                                                                    )
                                                        } else {
                                                            liveRows.add(LiveRow.Compaction(delta))
                                                        }
                                                    }
                                                }

                                                override fun onUsage(
                                                        inputTokens: Long,
                                                        outputTokens: Long
                                                ) {
                                                    handler.post {
                                                        liveUsage =
                                                                Triple(
                                                                        chatId,
                                                                        inputTokens,
                                                                        outputTokens
                                                                )
                                                    }
                                                }

                                                override fun onStatus(message: String) {
                                                    handler.post { status = message }
                                                }

                                                override fun onPromptAdded(prompt: String) {
                                                    val first = !sawPrompt
                                                    sawPrompt = true
                                                    handler.post {
                                                        if (first) {
                                                            livePrompt = prompt
                                                        } else {
                                                            liveRows.add(LiveRow.Prompt(prompt))
                                                        }
                                                    }
                                                }

                                                override fun onToolCall(
                                                        callId: String,
                                                        name: String,
                                                        arguments: String
                                                ) {
                                                    handler.post {
                                                        compacting = false
                                                        liveRows.add(
                                                                LiveRow.Tool(name, arguments, false)
                                                        )
                                                    }
                                                }

                                                override fun onToolResult(
                                                        callId: String,
                                                        name: String,
                                                        output: String
                                                ) {
                                                    // A `view_picture` result is the only one that stores
                                                    // pictures, and it does so before it is reported, so
                                                    // the live row can show the capture while the turn is
                                                    // still streaming. Other results skip the read.
                                                    val added =
                                                            if (name == VIEW_PICTURE_TOOL)
                                                                    streamedPictures(
                                                                            store,
                                                                            chatId,
                                                                            pictureMark
                                                                    )
                                                            else emptyList()
                                                    handler.post {
                                                        compacting = false
                                                        liveRows.add(
                                                                LiveRow.Tool(
                                                                        name,
                                                                        output,
                                                                        true,
                                                                        added
                                                                )
                                                        )
                                                        if (name == PRESENT_FILE_TOOL &&
                                                                        !output.trim()
                                                                                .startsWith(
                                                                                        "Error:"
                                                                                )
                                                        ) {
                                                            toast(
                                                                    tr(
                                                                            "File ready: %s",
                                                                            output.trim()
                                                                    )
                                                            )
                                                        }
                                                    }
                                                }

                                                override fun cancelled(): Boolean =
                                                        cancelRequested.get()

                                                override fun takeSteer(): String? {
                                                    val text =
                                                            pendingSteer.getAndSet(null)
                                                                    ?: return null
                                                    handler.post {
                                                        prompt = ""
                                                        steerPending = false
                                                    }
                                                    return text
                                                }
                                            }
                            )
                        }
                    }
            outcome.fold(
                    onSuccess = { result ->
                        val index = chats.indexOfFirst { it.id == chatId }
                        if (index >= 0) chats[index] = result.chat
                        // The files were sent, so the queue is spent. A failed turn keeps it.
                        attachments = emptyList()
                        lastRequests[chatId] =
                                LastRequest(
                                        result.lastPrompt,
                                        result.lastSystem,
                                        result.lastReasoning,
                                        lastRequestBodies[chatId].orEmpty()
                                )
                        error = result.error
                        status = null
                        compacting = false
                        livePrompt = ""
                        liveUsage = null
                        liveRows.clear()
                        if (result.chat.pendingPrompt.isNotBlank()) {
                            if (prompt.isBlank()) prompt = result.chat.pendingPrompt
                            val cleared = result.chat.copy(pendingPrompt = "")
                            val clearedIndex = chats.indexOfFirst { it.id == chatId }
                            if (clearedIndex >= 0) chats[clearedIndex] = cleared
                            runCatching { store.saveChat(cleared) }
                        }
                    },
                    onFailure = { failure ->
                        error = failure.message ?: tr("Something went wrong.")
                        if (prompt.isBlank()) prompt = typed
                        status = null
                        compacting = false
                        livePrompt = ""
                        liveUsage = null
                        liveRows.clear()
                    }
            )
            busy = false
            cancelRequested.set(false)
            steerPending = false
            pendingSteer.set(null)
            streamingChatId.set(null)
        }
    }

    fun cancelStream() {
        if (busy) cancelRequested.set(true)
    }

    fun steerStream() {
        if (!busy || steerPending || prompt.isBlank()) return
        pendingSteer.set(prompt)
        steerPending = true
    }

    fun cancelSteer() {
        if (pendingSteer.getAndSet(null) != null) steerPending = false
    }

    // Clear every conversation through the interface instead of the debug terminal: the core
    // owns the three deletes, their order and the space reclaim, and the UI only reports the
    // outcome.
    fun deleteAllThreads() {
        val failure = runCatching { store.deleteAllThreads() }.exceptionOrNull()
        if (failure != null) {
            toast(failure.message ?: tr("Could not clear the database."))
            return
        }
        chats.clear()
        currentId = null
        currentProjectId = null
        projects.clear()
        lastRequests.clear()
        lastRequestBodies.clear()
        settingsDirty = false
        page = Page.LIST
    }

    val current = chats.firstOrNull { it.id == currentId }
    // Projects rank themselves by their latest message, so reload them whenever a list is shown.
    // A project view whose folder disappeared falls back to the root list.
    LaunchedEffect(page, currentProjectId) {
        if (page == Page.LIST || page == Page.PROJECT) {
            if (page == Page.PROJECT && projects.none { it.id == currentProjectId }) {
                currentProjectId = null
                page = Page.LIST
            } else {
                refreshProjects()
            }
        }
    }
    val pictureKey = current?.let { it.id to it.turns.size }
    LaunchedEffect(pictureKey) {
        val chat = current
        if (chat == null) {
            pictures = emptyList()
            return@LaunchedEffect
        }
        pictures =
                withContext(Dispatchers.IO) {
                    runCatching { store.loadPictures(chat.id) }.getOrDefault(emptyList())
                }
    }
    // Shared by the system back button and the header arrow so both views unwind the same way.
    fun goBack() {
        page =
                when (page) {
                    Page.CHAT -> if (currentProjectId != null) Page.PROJECT else Page.LIST
                    Page.SESSION -> if (current != null) Page.CHAT else Page.LIST
                    Page.TERMINAL -> Page.SETTINGS
                    Page.PROJECT -> {
                        currentProjectId = null
                        Page.LIST
                    }
                    else -> Page.LIST
                }
    }
    // Guarded back: pages with unsaved edits ask before discarding. Settings and session screens
    // push
    // their dirty state up (and editors inside a screen count as dirty too), so the header arrow
    // and
    // the system back button behave identically.
    fun attemptBack() {
        if (busy) return
        val dirty =
                when (page) {
                    Page.SESSION -> sessionDirty
                    Page.SETTINGS -> settingsDirty
                    else -> false
                }
        if (dirty) discardPromptPage = page else goBack()
    }
    // System back walks back through the app's own views instead of closing it. While a reply is
    // streaming the press is consumed but does not navigate, matching the disabled back arrow.
    BackHandler(enabled = page != Page.LIST && sharedFeedback == null) { attemptBack() }
    BackHandler(enabled = sharedFeedback != null) { sharedFeedback = null }
    val chatListState = rememberLazyListState()
    // The transcript follows its bottom edge only while the reader is parked there: streaming
    // content keeps it pinned to the bottom, but scrolling away disarms the follow so arriving
    // text leaves the view where it is. A scroll gesture disarms it at once and stopping the
    // gesture back at the bottom re-arms it.
    var stickToBottom by remember { mutableStateOf(true) }
    // True while our own follow or jump scroll runs. `scrollToEnd` passes through a frame where the
    // last item's top is aligned first (legitimately away from the bottom), and the listener below
    // used to read that as the reader leaving and disarm the follow for good, leaving the viewport
    // on a message header. Our scrolls must not rewrite the reader's intent.
    var autoScrolling by remember { mutableStateOf(false) }
    LaunchedEffect(chatListState) {
        snapshotFlow { chatListState.isScrollInProgress }.collect { scrolling ->
            if (autoScrolling) return@collect
            // A gesture disarms the follow at once. When a scroll ends, follow resumes only if
            // the reader is back at the bottom — it must never disarm merely because the list can
            // still scroll forward, since a streaming reply grows under a programmatic follow and
            // makes `canScrollForward` briefly true with no gesture behind it.
            if (scrolling) stickToBottom = false
            else if (!chatListState.canScrollForward) stickToBottom = true
        }
    }
    // Every programmatic scroll goes through here so the listener above can tell it apart from a
    // gesture. It deliberately does not reconcile `stickToBottom` against `canScrollForward`
    // afterwards: while a reply streams the content keeps growing, so the list can look "not at the
    // bottom" the instant a follow ends without the reader having touched it. Whether the reader
    // wants to follow is decided by their own gestures alone.
    suspend fun followToEnd() {
        autoScrolling = true
        try {
            chatListState.scrollToEnd()
        } finally {
            autoScrolling = false
        }
    }
    // A reading must not outlive the screen that started it: putting the app away stops it, and
    // disposing the chat releases the player for good.
    val lifecycleOwner = LocalLifecycleOwner.current
    DisposableEffect(lifecycleOwner, speech) {
        val observer =
                LifecycleEventObserver { _, event ->
                    if (event == Lifecycle.Event.ON_STOP) speech.stop()
                }
        lifecycleOwner.lifecycle.addObserver(observer)
        onDispose {
            lifecycleOwner.lifecycle.removeObserver(observer)
            speech.release()
        }
    }
    LaunchedEffect(currentId, page) {
        if (page == Page.CHAT && current != null) {
            stickToBottom = true
            kotlinx.coroutines.yield()
            followToEnd()
        }
    }
    // Changing screen or thread ends whatever was being read.
    LaunchedEffect(currentId, page) { stopSpeech() }
    // One effect owns following for both stored rows and the live stream: finishing a reply
    // replaces every live row with stored turns in the same frame, and two independent scroll
    // effects (an animated one for turns and an instant one for live rows) used to cancel each
    // other and jerk the viewport.
    LaunchedEffect(
            page,
            currentId,
            current?.turns?.size,
            current?.pendingPrompt,
            current?.turns?.count { it.foldedInto != null },
            livePrompt.length,
            liveRows.size,
            liveRows.lastOrNull()?.visibleLength() ?: 0,
            pictures.size,
            busy,
            compacting
    ) {
        if (page != Page.CHAT ||
                        current == null ||
                        !stickToBottom ||
                        chatListState.isScrollInProgress
        ) {
            return@LaunchedEffect
        }
        kotlinx.coroutines.yield()
        if (stickToBottom && !chatListState.isScrollInProgress) followToEnd()
    }
    val title =
            when (page) {
                Page.LIST -> tr("Chats")
                Page.SETTINGS -> tr("Settings")
                Page.SESSION -> tr("Thread settings")
                Page.PROJECT ->
                        projects.firstOrNull { it.id == currentProjectId }?.name ?: tr("Project")
                Page.WORKSPACE -> tr("Library")
                Page.TERMINAL -> tr("Database terminal")
                Page.CHAT -> current?.let { localizedDisplayTitle(it) } ?: tr("Untitled")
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
                        // Union, not stacked padding: while the keyboard is up its inset already
                        // covers
                        // the nav-bar area, so adding navigationBarsPadding() on top left a
                        // nav-bar-tall
                        // blank gap between the input and the keyboard.
                        .windowInsetsPadding(WindowInsets.navigationBars.union(WindowInsets.ime))
        ) {
            Row(
                    Modifier.fillMaxWidth().height(60.dp).padding(horizontal = 8.dp),
                    verticalAlignment = Alignment.CenterVertically
            ) {
                if (page != Page.LIST) {
                    if (theme.manuscript) {
                        Box(
                                Modifier.size(48.dp).clickable { attemptBack() },
                                contentAlignment = Alignment.Center
                        ) { Text("\u261C", color = theme.ink, fontSize = 22.sp) }
                    } else if (theme.playful) {
                        Box(
                                Modifier.size(48.dp).clickable { attemptBack() },
                                contentAlignment = Alignment.Center
                        ) {
                            Text(
                                    "\u2039",
                                    color = theme.accent,
                                    fontFamily = theme.playfulFamily,
                                    fontSize = 30.sp
                            )
                        }
                    } else {
                        IconButton(onClick = { attemptBack() }) {
                            Icon(Icons.AutoMirrored.Filled.ArrowBack, tr("Back"), tint = theme.ink)
                        }
                    }
                } else {
                    Spacer(Modifier.width(12.dp))
                }
                Column(Modifier.weight(1f)) {
                    Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
                        if (theme.playful) {
                            Text(
                                    "\u2740",
                                    color = theme.accent.copy(alpha = 0.8f),
                                    fontFamily = theme.playfulFamily,
                                    fontSize = 14.sp
                            )
                            Spacer(Modifier.width(7.dp))
                        }
                        Text(
                                title,
                                color = theme.ink,
                                fontFamily =
                                        if (theme.manuscript || theme.playful) theme.displayFamily
                                        else null,
                                fontSize =
                                        if (theme.manuscript) 22.sp
                                        else if (theme.playful) 21.sp else 19.sp,
                                fontWeight =
                                        if (theme.playful) FontWeight.Normal
                                        else FontWeight.SemiBold,
                                maxLines = 1,
                                overflow = TextOverflow.Ellipsis,
                                modifier = Modifier.weight(1f, fill = false)
                        )
                    }
                    if (page == Page.CHAT && current != null) {
                        val session = effectivePreset(current, presets.toList(), active)
                        val live = liveUsage?.takeIf { it.first == current.id }
                        val stored = lastUsage(current)
                        val inputTokens = live?.second ?: stored?.inputTokens
                        val outputTokens = live?.third ?: stored?.outputTokens
                        val usage =
                                if (inputTokens != null &&
                                                outputTokens != null &&
                                                (inputTokens > 0 || outputTokens > 0)
                                )
                                        tr("%s in / %s out", inputTokens, outputTokens)
                                else null
                        // Flash the usage for a moment whenever a request reports fresh numbers. A
                        // chat switch resets the memory first, so opening a thread does not look
                        // like an update.
                        val flash = remember(current.id) { Animatable(0f) }
                        var previousUsage by
                                remember(current.id) {
                                    mutableStateOf<Pair<Long?, Long?>?>(null)
                                }
                        LaunchedEffect(current.id, inputTokens, outputTokens) {
                            val now = inputTokens to outputTokens
                            val before = previousUsage
                            if (before != null && before != now) {
                                flash.snapTo(1f)
                                flash.animateTo(0f, tween(durationMillis = 450))
                            }
                            previousUsage = now
                        }
                        val auto =
                                if (session == null || session.autoCompactThreshold <= 0L)
                                        tr("Compact off")
                                else
                                        tr(
                                                "Compact %s",
                                                groupDigits(session.autoCompactThreshold)
                                        )
                        val idlePage =
                                (theme.manuscript || theme.playful) && current.turns.isEmpty()
                        // One line, one size. The usage used to sit on the right in its own badge,
                        // which pushed it a couple of pixels below the text beside it. Usage leads
                        // when there is one; the compact threshold is the quiet tail.
                        val subtitle = buildAnnotatedString {
                            var first = true
                            fun part(text: String, highlight: Boolean) {
                                if (!first) append(" · ")
                                first = false
                                if (highlight) {
                                    val wash = 0.18f * flash.value
                                    if (wash > 0.01f) {
                                        withStyle(
                                                SpanStyle(
                                                        background =
                                                                theme.accent.copy(alpha = wash)
                                                )
                                        ) { append(text) }
                                        return
                                    }
                                }
                                append(text)
                            }
                            if (idlePage) {
                                val line =
                                        if (theme.playful) tr("a quiet page")
                                        else tr("a blank page")
                                part(line, false)
                            } else if (status != null) {
                                part(status!!, false)
                            }
                            if (usage != null) part(usage, true)
                            if (!idlePage && status == null) part(auto, false)
                        }
                        Text(
                                subtitle,
                                color = theme.muted,
                                fontSize = 11.sp,
                                maxLines = 1,
                                overflow = TextOverflow.Ellipsis
                        )
                    }
                }
                if (page == Page.CHAT && current != null) {
                    var menuOpen by remember(current.id) { mutableStateOf(false) }
                    Box {
                        if (theme.manuscript) {
                            ManuscriptButton(
                                    tr("Menu"),
                                    theme,
                                    enabled = true,
                                    onClick = { menuOpen = true }
                            )
                        } else {
                            IconButton(onClick = { menuOpen = true }) {
                                Icon(
                                        Icons.Default.MoreVert,
                                        tr("Menu"),
                                        tint = if (theme.playful) theme.accent else theme.muted
                                )
                            }
                        }
                        ScaledDropdownMenu(
                                expanded = menuOpen,
                                onDismissRequest = { menuOpen = false }
                        ) {
                            DropdownMenuItem(
                                    text = { Text(tr("Last request")) },
                                    onClick = {
                                        menuOpen = false
                                        inspectOpen = true
                                    }
                            )
                            DropdownMenuItem(
                                    text = { Text(tr("Show the browser")) },
                                    enabled = browser.hasPage,
                                    onClick = {
                                        menuOpen = false
                                        browser.show()
                                    }
                            )
                            DropdownMenuItem(
                                    text = { Text(tr("Thread settings")) },
                                    enabled = !busy,
                                    onClick = {
                                        menuOpen = false
                                        sessionDirty = false
                                        page = Page.SESSION
                                    }
                            )
                        }
                    }
                    if (theme.manuscript) Spacer(Modifier.width(6.dp))
                } else if (page == Page.LIST || page == Page.PROJECT) {
                    // The list views used to end in Library and Settings buttons; those moved
                    // into this header menu, mirroring the chat view's Menu.
                    var listMenuOpen by remember(page) { mutableStateOf(false) }
                    Box {
                        if (theme.manuscript) {
                            ManuscriptButton(
                                    tr("Menu"),
                                    theme,
                                    enabled = true,
                                    onClick = { listMenuOpen = true }
                            )
                        } else {
                            IconButton(onClick = { listMenuOpen = true }) {
                                Icon(
                                        Icons.Default.MoreVert,
                                        tr("Menu"),
                                        tint = if (theme.playful) theme.accent else theme.muted
                                )
                            }
                        }
                        ScaledDropdownMenu(
                                expanded = listMenuOpen,
                                onDismissRequest = { listMenuOpen = false }
                        ) {
                            if (page == Page.PROJECT) {
                                val project = projects.firstOrNull { it.id == currentProjectId }
                                DropdownMenuItem(
                                        text = {
                                            Text(
                                                    tr("Rename project"),
                                                    color =
                                                            if (project == null) theme.muted
                                                            else theme.ink
                                            )
                                        },
                                        enabled = project != null,
                                        onClick = {
                                            listMenuOpen = false
                                            renameTarget = project
                                        }
                                )
                            } else {
                                DropdownMenuItem(
                                        text = { Text(tr("Library")) },
                                        onClick = {
                                            listMenuOpen = false
                                            page = Page.WORKSPACE
                                        }
                                )
                                DropdownMenuItem(
                                        text = { Text(tr("Settings")) },
                                        onClick = {
                                            listMenuOpen = false
                                            settingsDirty = false
                                            page = Page.SETTINGS
                                        }
                                )
                            }
                        }
                    }
                    if (theme.manuscript) Spacer(Modifier.width(6.dp))
                }
            }
            if (theme.manuscript) OrnamentRule(theme, Modifier.padding(top = 2.dp))
            else if (theme.playful) BlossomRule(theme, Modifier.padding(top = 2.dp))
            else HorizontalDivider(color = theme.accent.copy(alpha = 0.35f))
            when (page) {
                Page.LIST, Page.PROJECT ->
                        ListPage(
                                chats = chats,
                                projects = projects,
                                theme = theme,
                                projectId = if (page == Page.PROJECT) currentProjectId else null,
                                renameTarget = renameTarget,
                                onRenameTargetChange = { renameTarget = it },
                                onNewChat = {
                                    // A brand-new session starts from clean defaults; inside a
                                    // project view it is born into that folder.
                                    val chat =
                                            freshChat().copy(
                                                    projectId =
                                                            if (page == Page.PROJECT)
                                                                    currentProjectId ?: 0L
                                                            else 0L
                                            )
                                    chats.add(0, chat)
                                    currentId = chat.id
                                    page = Page.CHAT
                                    runCatching { store.saveChat(chat) }.onFailure {
                                        error = it.message ?: tr("Could not create a new chat.")
                                    }
                                },
                                onOpenChat = { chat ->
                                    currentId = chat.id
                                    page = Page.CHAT
                                    error = null
                                },
                                onOpenSession = { chat ->
                                    currentId = chat.id
                                    sessionDirty = false
                                    page = Page.SESSION
                                    error = null
                                },
                                onTogglePin = { chat -> persist(chat.copy(pinned = !chat.pinned)) },
                                onDeleteChat = { deleteChatId = it.id },
                                onOpenProject = { project ->
                                    currentProjectId = project.id
                                    page = Page.PROJECT
                                    error = null
                                },
                                onMoveToProject = { chat, id -> moveChatToProject(chat, id) },
                                onCreateProject = { name -> createProject(name) },
                                onRenameProject = { project, name ->
                                    renameProject(project, name)
                                },
                                onDeleteProject = { project -> deleteProject(project) }
                        )
                Page.SETTINGS ->
                        SettingsScreen(
                                theme = theme,
                                version = BuildConfig.APP_VERSION,
                                active = active,
                                presets = presets.toList(),
                                onActiveChange = onActiveChange,
                                onSavePresets = { updated ->
                                    presets.clear()
                                    presets.addAll(updated)
                                    runCatching { store.savePresets(updated) }.onFailure {
                                        error =
                                                it.message
                                                        ?: tr(
                                                                "Could not save the provider presets."
                                                        )
                                    }
                                },
                                onThemeSelected = onThemeChange,
                                onDirtyChange = { settingsDirty = it },
                                onDeleteAllThreads = { deleteAllThreads() },
                                onExportDatabase = {
                                    databaseExportLauncher.launch(
                                            "feline-${BuildConfig.APP_VERSION}-${LocalDate.now()}.db"
                                    )
                                },
                                onImportDatabase = {
                                    if (busy) {
                                        toast(
                                                tr(
                                                        "Stop the running turn before importing a database."
                                                )
                                        )
                                    } else {
                                        databaseImportLauncher.launch(arrayOf("*/*"))
                                    }
                                },
                                onOpenDatabaseTerminal = {
                                    settingsDirty = false
                                    page = Page.TERMINAL
                                },
                                onTestVoice = { settings -> playSpeechSample(settings) },
                                onDone = { page = Page.LIST }
                        )
                Page.TERMINAL ->
                        DatabaseTerminalPage(theme) { sql ->
                            runCatching { store.dbTerminal(sql) }.getOrElse {
                                it.message ?: tr("Could not run the query.")
                            }
                        }
                Page.SESSION -> {
                    val chat = current
                    if (chat == null) {
                        page = Page.LIST
                    } else {
                        ThreadSettingsScreen(
                                chat,
                                theme,
                                presets = presets.toList(),
                                activePresetName =
                                        (presets.getOrNull(active.toInt())
                                                        ?: presets.firstOrNull())
                                                ?.name
                                                ?.trim()
                                                ?.ifBlank { tr("Untitled provider") }
                                                .orEmpty(),
                                rules = rules.toList(),
                                onSaveRules = { updated ->
                                    rules.clear()
                                    rules.addAll(updated)
                                    runCatching { store.saveRules(updated) }.onFailure {
                                        error = it.message ?: tr("Could not save the rules.")
                                    }
                                },
                                onSave = { updated ->
                                    persist(updated)
                                    sessionDirty = false
                                    goBack()
                                },
                                onDirtyChange = { sessionDirty = it }
                        )
                    }
                }
                Page.WORKSPACE ->
                        WorkspacePage(
                                workspace,
                                theme,
                                onShareFile = { relative -> shareFile(relative) },
                                onDownloadFile = { relative -> exportFile(relative) }
                        )
                Page.CHAT ->
                        ChatPage(
                                current,
                                theme,
                                chatListState,
                                prompt,
                                onPromptChange = { if (!steerPending) prompt = it },
                                busy,
                                steerPending,
                                compacting,
                                error,
                                livePrompt = livePrompt,
                                liveRows = liveRows,
                                pictures = pictures,
                                attachmentCount = attachments.size,
                                onMissing = { page = Page.LIST },
                                onSend = { sendMessage(it) },
                                onCancel = { cancelStream() },
                                onSteer = { steerStream() },
                                onCancelSteer = { cancelSteer() },
                                onBranch = { chat, index -> branchTarget = BranchTarget(chat.id, index) },
                                onEdit = { editingMessage = it },
                                onDelete = { deleteTarget = it },
                                onInspect = { inspectOpen = true },
                                onSetTurnText = { index, text ->
                                    val idx = chats.indexOfFirst { it.id == current?.id }
                                    if (!busy && idx >= 0 && index in chats[idx].turns.indices) {
                                        val c = chats[idx]
                                        val turns = c.turns.toMutableList()
                                        val message = turns[index].copy(text = text)
                                        turns[index] = message
                                        chats[idx] = c.copy(turns = turns)
                                        runCatching { store.updateMessage(message.id, text) }
                                                .onFailure {
                                                    error =
                                                            it.message
                                                                    ?: tr(
                                                                            "Could not save this message."
                                                                    )
                                                }
                                    }
                                },
                                onSetPendingPrompt = { text ->
                                    val idx = chats.indexOfFirst { it.id == current?.id }
                                    if (!busy && idx >= 0) {
                                        persist(chats[idx].copy(pendingPrompt = text))
                                    }
                                },
                                onPickFile = {
                                    if (!busy) {
                                        putKeyboardDown()
                                        attachmentsOpen = true
                                    }
                                },
                                onDownloadFile = { relative -> exportFile(relative) },
                                onShareFile = { relative -> shareFile(relative) },
                                onReadOut = { turn -> readOut(turn) },
                                speakingTurnId = speakingTurnId
                        )
            }
        }
        BrowserSheet(browser, theme)
        if (attachmentsOpen) {
            AttachmentSheet(
                    items = attachments,
                    workspace = workspace,
                    theme = theme,
                    onAddPictures = { attachmentPicker.launch(arrayOf("image/*")) },
                    onAddFiles = { attachmentPicker.launch(arrayOf("*/*")) },
                    onRemove = { item -> attachments = attachments - item },
                    onDismiss = { attachmentsOpen = false }
            )
        }
        // A failed or timed-out speech request is reported in a dialog: it is worth reading, and a
        // toast vanishes before it can be read.
        speechError?.let { message ->
            AlertDialog(
                    onDismissRequest = { speechError = null },
                    title = { Text(tr("Speech")) },
                    text = { Text(message) },
                    confirmButton = {
                        TextButton(onClick = { speechError = null }) {
                            Text(tr("OK"), color = theme.accent)
                        }
                    },
                    containerColor = theme.surface,
                    titleContentColor = theme.ink,
                    textContentColor = theme.muted
            )
        }
        sharedFeedback?.let { feedback ->
            SharedFeedbackPage(feedback, theme) { sharedFeedback = null }
        }
        if (inspectOpen) {
            val inspected = current
            val inspectedUsage = inspected?.let { lastUsage(it) }
            val lastRequest = inspected?.let { lastRequests[it.id] }
            AlertDialog(
                    onDismissRequest = { inspectOpen = false },
                    title = { Text(tr("Last request")) },
                    text = {
                        SelectionContainer {
                            Column(
                                    Modifier.verticalScroll(rememberScrollState()),
                                    verticalArrangement = Arrangement.spacedBy(12.dp)
                            ) {
                                Text(
                                        tr(
                                                "%s in / %s out",
                                                inspectedUsage?.inputTokens ?: 0,
                                                inspectedUsage?.outputTokens ?: 0
                                        ),
                                        color = theme.muted,
                                        fontSize = 12.sp
                                )
                                if (inspectedUsage != null) {
                                    Text(
                                            tr(
                                                    "Messages %s",
                                                    "[${inspectedUsage.messageIds.joinToString(", ")}]"
                                            ),
                                            color = theme.muted,
                                            fontSize = 11.sp
                                    )
                                }
                                if (inspected != null) {
                                    InspectBlock(
                                            tr("System prompt"),
                                            lastRequest?.system.orEmpty(),
                                            theme
                                    )
                                    InspectBlock(
                                            tr("Request body"),
                                            lastRequest?.requestBody.orEmpty(),
                                            theme
                                    )
                                    InspectBlock(
                                            tr("Reasoning"),
                                            when {
                                                lastRequest == null ->
                                                        tr(
                                                                "No request has been sent in this session yet."
                                                        )
                                                else ->
                                                        lastRequest.reasoning.ifBlank {
                                                            tr("No reasoning text was returned.")
                                                        }
                                            },
                                            theme
                                    )
                                }
                            }
                        }
                    },
                    confirmButton = {
                        TextButton(onClick = { inspectOpen = false }) { Text(tr("Close")) }
                    }
            )
        }
        editingMessage?.let { target ->
            FullScreenEditor(
                    title = target.title,
                    initial = target.initial,
                    theme = theme,
                    onDismiss = { editingMessage = null },
                    onSave = { text ->
                        val idx = chats.indexOfFirst { it.id == target.chatId }
                        if (idx >= 0) {
                            val c = chats[idx]
                            when {
                                target.turnIndex == null -> persist(c.copy(pendingPrompt = text))
                                target.turnIndex in c.turns.indices -> {
                                    val turns = c.turns.toMutableList()
                                    val message = turns[target.turnIndex].copy(text = text)
                                    turns[target.turnIndex] = message
                                    chats[idx] = c.copy(turns = turns)
                                    runCatching { store.updateMessage(message.id, text) }
                                            .onFailure {
                                                error =
                                                        it.message
                                                                ?: tr(
                                                                        "Could not save this message."
                                                                )
                                            }
                                }
                            }
                        }
                        editingMessage = null
                    },
                    actions = { state ->
                        var formatMenu by remember { mutableStateOf(false) }
                        Box {
                            TextButton(onClick = { formatMenu = true }) {
                                Text(tr("Format message"))
                            }
                            ScaledDropdownMenu(
                                    expanded = formatMenu,
                                    onDismissRequest = { formatMenu = false }
                            ) {
                                DropdownMenuItem(
                                        text = { Text(tr("Italicize text outside quotes")) },
                                        onClick = {
                                            state.value = italicizeOutsideQuotes(state.value)
                                            formatMenu = false
                                        }
                                )
                                DropdownMenuItem(
                                        text = { Text(tr("Remove quotes")) },
                                        onClick = {
                                            state.value = removeQuotes(state.value)
                                            formatMenu = false
                                        }
                                )
                            }
                        }
                    }
            )
        }

        discardPromptPage?.let {
            DiscardChangesDialog(
                    theme,
                    onDiscard = {
                        discardPromptPage = null
                        sessionDirty = false
                        settingsDirty = false
                        goBack()
                    },
                    onKeepEditing = { discardPromptPage = null }
            )
        }

        deleteChatId?.let { targetId ->
            val targetChat = chats.firstOrNull { it.id == targetId }
            AlertDialog(
                    onDismissRequest = { deleteChatId = null },
                    title = { Text(tr("Delete chat?")) },
                    text = {
                        val title = targetChat?.let { localizedDisplayTitle(it) } ?: tr("This chat")
                        Text(
                                tr(
                                        "\"%s\" and all of its messages will be removed. This cannot be undone.",
                                        title
                                )
                        )
                    },
                    confirmButton = {
                        TextButton(
                                onClick = {
                                    deleteChatId = null
                                    chats.removeAll { it.id == targetId }
                                    if (currentId == targetId) currentId = null
                                    runCatching { store.deleteChat(targetId) }.onFailure {
                                        error = it.message ?: tr("Could not delete this chat.")
                                    }
                                }
                        ) { Text(tr("Delete"), color = theme.danger) }
                    },
                    dismissButton = {
                        TextButton(onClick = { deleteChatId = null }) { Text(tr("Cancel")) }
                    },
                    containerColor = theme.surface,
                    titleContentColor = theme.ink,
                    textContentColor = theme.muted
            )
        }

        deleteTarget?.let { target ->
            val targetChat = chats.firstOrNull { it.id == target.chatId }
            val following =
                    target.turnIndex?.let { index ->
                        ((targetChat?.turns?.size ?: 0) - index - 1).coerceAtLeast(0)
                    }
                            ?: 0
            AlertDialog(
                    onDismissRequest = { deleteTarget = null },
                    title = { Text(tr("Delete message?")) },
                    text = {
                        Text(
                                buildString {
                                    if (following > 0) {
                                        append(
                                                if (following == 1)
                                                        tr(
                                                                "This removes this message and the %s message after it.\n\n",
                                                                following
                                                        )
                                                else
                                                        tr(
                                                                "This removes this message and the %s messages after it.\n\n",
                                                                following
                                                        )
                                        )
                                    } else {
                                        append(tr("This removes the message.\n\n"))
                                    }
                                    append(
                                            tr(
                                                    "A summary is an ordinary message, so it is deleted the same way as any other — and only when it is at or after the message you remove."
                                            )
                                    )
                                }
                        )
                    },
                    confirmButton = {
                        TextButton(
                                onClick = {
                                    deleteTarget = null
                                    val chatIndex = chats.indexOfFirst { it.id == target.chatId }
                                    if (chatIndex >= 0) {
                                        val chat = chats[chatIndex]
                                        when {
                                            target.turnIndex == null ->
                                                    persist(chat.copy(pendingPrompt = ""))
                                            target.turnIndex in chat.turns.indices -> {
                                                // A summary is just a message. Deleting anything
                                                // removes it
                                                // and everything after it.
                                                val message = chat.turns[target.turnIndex]
                                                val trimmed = chat.turns.take(target.turnIndex)
                                                val keptIds = trimmed.map { it.id }.toHashSet()
                                                chats[chatIndex] =
                                                        chat.copy(
                                                                turns = trimmed,
                                                                usages =
                                                                        chat.usages.filter {
                                                                            it.userMessageId in
                                                                                    keptIds
                                                                        }
                                                        )
                                                runCatching {
                                                    store.deleteMessagesFrom(chat.id, message.id)
                                                }
                                                        .onFailure {
                                                            error =
                                                                    it.message
                                                                            ?: tr(
                                                                                    "Could not delete the message."
                                                                            )
                                                        }
                                            }
                                        }
                                    }
                                }
                        ) { Text(tr("Delete"), color = theme.danger) }
                    },
                    dismissButton = {
                        TextButton(onClick = { deleteTarget = null }) { Text(tr("Cancel")) }
                    },
                    containerColor = theme.surface,
                    titleContentColor = theme.ink,
                    textContentColor = theme.muted
            )
        }

        branchTarget?.let { target ->
            val targetChat = chats.firstOrNull { it.id == target.chatId }
            val turn = targetChat?.turns?.getOrNull(target.turnIndex)
            if (targetChat != null && turn != null) {
                val isPrompt = turn.kind == 1L
                AlertDialog(
                        onDismissRequest = { branchTarget = null },
                        title = { Text(tr("Branch from here?")) },
                        text = {
                            Text(
                                    if (isPrompt)
                                            tr(
                                                    "This opens a new session from here, without this prompt. The original stays as it is."
                                            ) +
                                                    "\n\n" +
                                                    tr(
                                                            "The prompt waits in the composer, ready to rewrite or resend."
                                                    )
                                    else
                                            tr(
                                                    "This opens a new session that continues from this reply. The original stays as it is."
                                            )
                            )
                        },
                        confirmButton = {
                            TextButton(
                                    onClick = {
                                        branchTarget = null
                                        branchChat(targetChat, target.turnIndex)
                                    }
                            ) { Text(tr("Branch"), color = theme.accent) }
                        },
                        dismissButton = {
                            TextButton(onClick = { branchTarget = null }) { Text(tr("Cancel")) }
                        },
                        containerColor = theme.surface,
                        titleContentColor = theme.ink,
                        textContentColor = theme.muted
                )
            }
        }
    }
}

/**
 * The parchment itself: age stains and a double rule frame, drawn behind the whole page for
 * manuscript palettes so the app reads as a bound book rather than a screen.
 */
