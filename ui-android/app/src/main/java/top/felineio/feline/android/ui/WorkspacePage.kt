package top.felineio.feline.android.ui

import android.widget.Toast
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.InsertDriveFile
import androidx.compose.material.icons.filled.Folder
import androidx.compose.material.icons.filled.MoreVert
import androidx.compose.material.icons.filled.Refresh
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.font.FontStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import top.felineio.feline.android.utils.*
import java.io.File
import java.text.DateFormat
import java.util.Date
import java.util.Locale
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext

private enum class NameAction {
  NEW_FOLDER,
  NEW_FILE,
  RENAME
}

private data class NameDialogState(
        val action: NameAction,
        val target: WorkspaceEntry?,
        val initial: String
)

private data class WorkspaceEdit(val relative: String, val name: String, val text: String)

private fun formatWorkspaceSize(bytes: Long): String =
        when {
          bytes < 1024L -> "$bytes B"
          bytes < 1024L * 1024L -> String.format(Locale.ROOT, "%.1f KB", bytes / 1024.0)
          else -> String.format(Locale.ROOT, "%.1f MB", bytes / (1024.0 * 1024.0))
        }

private fun formatWorkspaceTime(millis: Long): String =
        if (millis <= 0L) ""
        else DateFormat.getDateTimeInstance(DateFormat.SHORT, DateFormat.SHORT).format(Date(millis))

@OptIn(ExperimentalFoundationApi::class)
@Composable
internal fun ColumnScope.WorkspacePage(
        workspace: File,
        theme: AppTheme,
        onShareFile: (String) -> Unit,
        onDownloadFile: (String) -> Unit
) {
  val context = LocalContext.current
  val scope = rememberCoroutineScope()
  var currentDir by remember { mutableStateOf("") }
  var entries by remember { mutableStateOf<List<WorkspaceEntry>>(emptyList()) }
  var loading by remember { mutableStateOf(true) }
  var refreshKey by remember { mutableStateOf(0) }
  var error by remember { mutableStateOf<String?>(null) }
  var nameDialog by remember { mutableStateOf<NameDialogState?>(null) }
  var deleteTarget by remember { mutableStateOf<WorkspaceEntry?>(null) }
  var editing by remember { mutableStateOf<WorkspaceEdit?>(null) }

  fun toast(message: String) {
    Toast.makeText(context, message, Toast.LENGTH_SHORT).show()
  }

  fun refresh() {
    refreshKey++
  }

  fun goUp() {
    currentDir = currentDir.substringBeforeLast('/', "")
  }

  fun openEditor(entry: WorkspaceEntry) {
    scope.launch {
      val result = withContext(Dispatchers.IO) { readWorkspaceText(workspace, entry.relative) }
      result.fold(
              onSuccess = { text -> editing = WorkspaceEdit(entry.relative, entry.name, text) },
              onFailure = { toast(it.message ?: tr("Could not open this file.")) }
      )
    }
  }

  fun confirmName(state: NameDialogState, raw: String) {
    val name = raw.trim()
    if (!isValidWorkspaceName(name)) {
      toast(
              when (state.action) {
                NameAction.NEW_FOLDER -> tr("Could not create this folder.")
                NameAction.NEW_FILE -> tr("Could not create this file.")
                NameAction.RENAME -> tr("Could not rename this item.")
              }
      )
      return
    }
    val relative = joinWorkspaceRelative(currentDir, name)
    nameDialog = null
    when (state.action) {
      NameAction.NEW_FOLDER ->
              scope.launch {
                val result =
                        withContext(Dispatchers.IO) {
                          createWorkspaceFolder(workspace, relative)
                        }
                result.fold(
                        onSuccess = { refresh() },
                        onFailure = {
                          toast(it.message ?: tr("Could not create this folder."))
                        }
                )
              }
      NameAction.NEW_FILE ->
              scope.launch {
                val result =
                        withContext(Dispatchers.IO) {
                          createWorkspaceTextFile(workspace, relative)
                        }
                result.fold(
                        onSuccess = {
                          refresh()
                          editing = WorkspaceEdit(relative, name, "")
                        },
                        onFailure = { toast(it.message ?: tr("Could not create this file.")) }
                )
              }
      NameAction.RENAME -> {
        val target = state.target ?: return
        scope.launch {
          val result =
                  withContext(Dispatchers.IO) {
                    renameWorkspaceEntry(workspace, target.relative, name)
                  }
          result.fold(
                  onSuccess = { refresh() },
                  onFailure = { toast(it.message ?: tr("Could not rename this item.")) }
          )
        }
      }
    }
  }

  LaunchedEffect(workspace, currentDir, refreshKey) {
    loading = true
    val result = withContext(Dispatchers.IO) { listWorkspace(workspace, currentDir) }
    result.fold(
            onSuccess = {
              entries = it
              error = null
            },
            onFailure = {
              entries = emptyList()
              error = it.message ?: tr("Could not list the library.")
            }
    )
    loading = false
  }

  val addLauncher =
          rememberLauncherForActivityResult(ActivityResultContracts.OpenDocument()) { uri ->
            if (uri != null) {
              scope.launch {
                val result =
                        withContext(Dispatchers.IO) {
                          val dir = workspacePath(workspace, currentDir)
                          if (dir == null || !dir.isDirectory) {
                            Result.failure<File>(IllegalStateException(tr("Could not list the library.")))
                          } else {
                            copyUriToDirectory(context, uri, dir)
                          }
                        }
                result.fold(
                        onSuccess = { file ->
                          toast(tr("Added %s to the workspace", file.name))
                          refresh()
                        },
                        onFailure = { toast(it.message ?: tr("Could not add this file.")) }
                )
              }
            }
          }

  Column(Modifier.weight(1f).fillMaxWidth()) {
    Row(
            Modifier.fillMaxWidth()
                    .padding(start = 16.dp, end = 8.dp, top = 4.dp, bottom = 4.dp),
            verticalAlignment = Alignment.CenterVertically
    ) {
      if (currentDir.isNotEmpty()) {
        if (theme.manuscript) {
          ManuscriptButton(tr("Up"), theme, enabled = true) { goUp() }
        } else {
          TextButton(onClick = { goUp() }) { Text(tr("Up"), color = theme.accent) }
        }
        Spacer(Modifier.width(6.dp))
      }
      Text(
              "/" + currentDir,
              color = theme.muted,
              fontSize = 12.sp,
              maxLines = 1,
              overflow = TextOverflow.Ellipsis,
              modifier = Modifier.weight(1f)
      )
      IconButton(onClick = { refresh() }) {
        Icon(Icons.Default.Refresh, tr("Refresh"), tint = theme.muted)
      }
    }
    Row(
            Modifier.fillMaxWidth()
                    .horizontalScroll(rememberScrollState())
                    .padding(horizontal = 16.dp),
            horizontalArrangement = Arrangement.spacedBy(8.dp),
            verticalAlignment = Alignment.CenterVertically
    ) {
      WorkspaceAction(tr("Add file"), theme) { addLauncher.launch(arrayOf("*/*")) }
      WorkspaceAction(tr("New folder"), theme) {
        nameDialog = NameDialogState(NameAction.NEW_FOLDER, null, "")
      }
      WorkspaceAction(tr("New file"), theme) {
        nameDialog = NameDialogState(NameAction.NEW_FILE, null, "")
      }
    }
    error?.let { message ->
      Text(
              message,
              color = theme.danger,
              fontSize = 12.sp,
              modifier = Modifier.padding(horizontal = 16.dp, vertical = 6.dp)
      )
    }
    when {
      loading ->
              Box(Modifier.weight(1f).fillMaxWidth(), contentAlignment = Alignment.Center) {
                CircularProgressIndicator(color = theme.accent)
              }
      entries.isEmpty() ->
              Box(
                      Modifier.weight(1f).fillMaxWidth().padding(24.dp),
                      contentAlignment = Alignment.Center
              ) {
                Text(
                        tr("This folder is empty."),
                        color = theme.muted,
                        fontFamily = if (theme.playful) theme.playfulFamily else null,
                        fontSize = 14.sp,
                        textAlign = TextAlign.Center
                )
              }
      else ->
              LazyColumn(
                      Modifier.weight(1f).fillMaxWidth(),
                      contentPadding = PaddingValues(horizontal = 16.dp, vertical = 6.dp),
                      verticalArrangement =
                              Arrangement.spacedBy(if (theme.manuscript) 0.dp else 10.dp)
              ) {
                items(entries, key = { it.relative }) { entry ->
                  WorkspaceRow(
                          entry = entry,
                          theme = theme,
                          onOpen = { currentDir = entry.relative },
                          onEdit = { openEditor(entry) },
                          onRename = {
                            nameDialog = NameDialogState(NameAction.RENAME, entry, entry.name)
                          },
                          onDelete = { deleteTarget = entry },
                          onShare = { onShareFile(entry.relative) },
                          onDownload = { onDownloadFile(entry.relative) }
                  )
                }
              }
    }
  }

  nameDialog?.let { state ->
    WorkspaceNameDialog(
            state = state,
            theme = theme,
            onDismiss = { nameDialog = null },
            onConfirm = { value -> confirmName(state, value) }
    )
  }

  deleteTarget?.let { target ->
    AlertDialog(
            onDismissRequest = { deleteTarget = null },
            title = { Text(tr("Delete?")) },
            text = { Text(tr("This will be removed permanently. This cannot be undone.")) },
            confirmButton = {
              TextButton(
                      onClick = {
                        deleteTarget = null
                        scope.launch {
                          val result =
                                  withContext(Dispatchers.IO) {
                                    deleteWorkspaceEntry(workspace, target.relative)
                                  }
                          result.fold(
                                  onSuccess = { refresh() },
                                  onFailure = {
                                    toast(it.message ?: tr("Could not delete this item."))
                                  }
                          )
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

  editing?.let { edit ->
    FullScreenEditor(
            title = edit.name,
            initial = edit.text,
            theme = theme,
            onDismiss = { editing = null },
            onSave = { text ->
              scope.launch {
                val result =
                        withContext(Dispatchers.IO) {
                          writeWorkspaceText(workspace, edit.relative, text)
                        }
                result.fold(
                        onSuccess = {
                          editing = null
                          refresh()
                        },
                        onFailure = { toast(it.message ?: tr("Could not save this file.")) }
                )
              }
            }
    )
  }
}

@Composable
private fun WorkspaceAction(label: String, theme: AppTheme, onClick: () -> Unit) {
  if (theme.manuscript) {
    ManuscriptButton(label, theme, enabled = true, onClick = onClick)
  } else {
    OutlinedButton(
            onClick = onClick,
            shape = RoundedCornerShape(if (theme.playful) 18.dp else 14.dp),
            colors =
                    ButtonDefaults.outlinedButtonColors(
                            contentColor = if (theme.playful) theme.accent else theme.ink
                    ),
            border =
                    androidx.compose.foundation.BorderStroke(
                            1.dp,
                            if (theme.playful) theme.accent.copy(alpha = 0.4f) else theme.line
                    ),
            contentPadding = PaddingValues(horizontal = 12.dp, vertical = 8.dp)
    ) { Text(label, fontSize = 12.sp) }
  }
}

@OptIn(ExperimentalFoundationApi::class)
@Composable
private fun WorkspaceRow(
        entry: WorkspaceEntry,
        theme: AppTheme,
        onOpen: () -> Unit,
        onEdit: () -> Unit,
        onRename: () -> Unit,
        onDelete: () -> Unit,
        onShare: () -> Unit,
        onDownload: () -> Unit
) {
  var menuExpanded by remember { mutableStateOf(false) }
  val shape = if (theme.manuscript) RoundedCornerShape(0.dp) else RoundedCornerShape(16.dp)
  Column {
    Box(
            Modifier.fillMaxWidth()
                    .clip(shape)
                    .background(if (theme.manuscript) Color.Transparent else theme.surface)
                    .then(
                            if (theme.playful)
                                    Modifier.border(
                                            1.dp,
                                            theme.line.copy(alpha = 0.8f),
                                            RoundedCornerShape(16.dp)
                                    )
                            else Modifier
                    )
                    .combinedClickable(
                            onClick = {
                              when {
                                entry.isDirectory -> onOpen()
                                entry.editable -> onEdit()
                                else -> menuExpanded = true
                              }
                            },
                            onLongClick = { menuExpanded = true }
                    )
                    .padding(14.dp)
    ) {
      Row(verticalAlignment = Alignment.CenterVertically) {
        if (theme.manuscript) {
          Text(
                  if (entry.isDirectory) "\u2767" else "\u2022",
                  color = theme.accent.copy(alpha = 0.65f),
                  fontSize = 13.sp,
                  modifier = Modifier.padding(end = 8.dp)
          )
        } else {
          Icon(
                  if (entry.isDirectory) Icons.Default.Folder
                  else Icons.AutoMirrored.Filled.InsertDriveFile,
                  contentDescription = null,
                  tint = if (theme.playful) theme.accent else theme.muted,
                  modifier = Modifier.padding(end = 8.dp).size(16.dp)
          )
        }
        Column(Modifier.weight(1f)) {
          Text(
                  entry.name,
                  color = theme.ink,
                  fontFamily =
                          when {
                            theme.manuscript -> theme.displayFamily
                            theme.playful -> theme.playfulFamily
                            else -> null
                          },
                  fontSize = if (theme.manuscript) 16.sp else 14.sp,
                  fontWeight = if (theme.manuscript) FontWeight.Normal else FontWeight.Medium,
                  maxLines = 1,
                  overflow = TextOverflow.Ellipsis
          )
          Text(
                  if (entry.isDirectory) tr("Folder")
                  else
                          "${formatWorkspaceSize(entry.size)} · ${formatWorkspaceTime(entry.modifiedAt)}",
                  color = theme.muted,
                  fontSize = 11.sp,
                  fontStyle = if (theme.manuscript) FontStyle.Italic else null,
                  maxLines = 1,
                  overflow = TextOverflow.Ellipsis
          )
        }
        IconButton(onClick = { menuExpanded = true }, modifier = Modifier.size(32.dp)) {
          Icon(Icons.Default.MoreVert, tr("More"), tint = theme.muted)
        }
      }
      ScaledDropdownMenu(expanded = menuExpanded, onDismissRequest = { menuExpanded = false }) {
        if (entry.editable && !entry.isDirectory) {
          DropdownMenuItem(
                  text = { Text(tr("Edit")) },
                  onClick = {
                    menuExpanded = false
                    onEdit()
                  }
          )
        }
        if (!entry.isDirectory) {
          DropdownMenuItem(
                  text = { Text(tr("Share")) },
                  onClick = {
                    menuExpanded = false
                    onShare()
                  }
          )
          DropdownMenuItem(
                  text = { Text(tr("Download")) },
                  onClick = {
                    menuExpanded = false
                    onDownload()
                  }
          )
        }
        DropdownMenuItem(
                text = { Text(tr("Rename")) },
                onClick = {
                  menuExpanded = false
                  onRename()
                }
        )
        DropdownMenuItem(
                text = { Text(tr("Delete"), color = theme.danger) },
                onClick = {
                  menuExpanded = false
                  onDelete()
                }
        )
      }
    }
    if (theme.manuscript) FadingRule(theme, Modifier.fillMaxWidth(), fadeIn = true, alpha = 0.35f)
  }
}

@Composable
private fun WorkspaceNameDialog(
        state: NameDialogState,
        theme: AppTheme,
        onDismiss: () -> Unit,
        onConfirm: (String) -> Unit
) {
  var value by remember(state) { mutableStateOf(state.initial) }
  val title =
          when (state.action) {
            NameAction.NEW_FOLDER -> tr("New folder")
            NameAction.NEW_FILE -> tr("New file")
            NameAction.RENAME -> tr("Rename")
          }
  val confirmLabel = if (state.action == NameAction.RENAME) tr("Rename") else tr("Create")
  AlertDialog(
          onDismissRequest = onDismiss,
          title = { Text(title, color = theme.ink) },
          text = {
            OutlinedTextField(
                    value = value,
                    onValueChange = { value = it },
                    label = { Text(tr("Name")) },
                    singleLine = true,
                    colors = fieldColors(theme),
                    modifier = Modifier.fillMaxWidth()
            )
          },
          confirmButton = {
            TextButton(onClick = { onConfirm(value) }, enabled = value.isNotBlank()) {
              Text(confirmLabel, color = theme.accent)
            }
          },
          dismissButton = {
            TextButton(onClick = onDismiss) { Text(tr("Cancel"), color = theme.muted) }
          },
          containerColor = theme.surface,
          titleContentColor = theme.ink,
          textContentColor = theme.muted
  )
}
