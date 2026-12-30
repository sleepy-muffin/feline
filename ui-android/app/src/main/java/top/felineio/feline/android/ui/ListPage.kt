package top.felineio.feline.android.ui

import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Add
import androidx.compose.material.icons.filled.Folder
import androidx.compose.material.icons.filled.PushPin
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.font.FontStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import top.felineio.feline.android.utils.*
import uniffi.feline_ffi.*

@OptIn(ExperimentalFoundationApi::class)
@Composable
internal fun ColumnScope.ListPage(
        chats: List<Chat>,
        projects: List<Project>,
        theme: AppTheme,
        projectId: Long?,
        renameTarget: Project?,
        onRenameTargetChange: (Project?) -> Unit,
        onNewChat: () -> Unit,
        onOpenChat: (Chat) -> Unit,
        onOpenSession: (Chat) -> Unit,
        onTogglePin: (Chat) -> Unit,
        onDeleteChat: (Chat) -> Unit,
        onOpenProject: (Project) -> Unit,
        onMoveToProject: (Chat, Long) -> Unit,
        onCreateProject: (String) -> Project?,
        onRenameProject: (Project, String) -> Unit,
        onDeleteProject: (Project) -> Unit
) {
  // Dialog state for the two kinds of long-press: moving a chat, and editing a folder.
  var moveTarget by remember { mutableStateOf<Chat?>(null) }
  var deleteTarget by remember { mutableStateOf<Project?>(null) }
  // Root view lists ungrouped chats only; a project view lists its own chats.
  val scoped = chats.filter { if (projectId == null) it.projectId == 0L else it.projectId == projectId }

  if (theme.manuscript) {
    val shape = RoundedCornerShape(2.dp)
    Row(
            Modifier.fillMaxWidth()
                    .padding(horizontal = 16.dp, vertical = 12.dp)
                    .clip(shape)
                    .background(theme.accent.copy(alpha = 0.07f))
                    .border(1.dp, theme.accent.copy(alpha = 0.55f), shape)
                    .clickable { onNewChat() }
                    .padding(vertical = 12.dp),
            horizontalArrangement = Arrangement.Center,
            verticalAlignment = Alignment.CenterVertically
    ) {
      Text("\u2720", color = theme.accent.copy(alpha = 0.7f), fontSize = 12.sp)
      Text(
              tr("BEGIN A NEW PAGE"),
              color = theme.accent,
              fontFamily = theme.displayFamily,
              fontSize = 13.sp,
              letterSpacing = 1.4.sp,
              fontWeight = FontWeight.Normal,
              modifier = Modifier.padding(horizontal = 10.dp)
      )
      Text("\u2720", color = theme.accent.copy(alpha = 0.7f), fontSize = 12.sp)
    }
  } else if (theme.playful) {
    val shape = RoundedCornerShape(20.dp)
    Row(
            Modifier.fillMaxWidth()
                    .padding(horizontal = 16.dp, vertical = 12.dp)
                    .clip(shape)
                    .background(theme.accent.copy(alpha = 0.10f))
                    .border(1.dp, theme.accent.copy(alpha = 0.45f), shape)
                    .clickable { onNewChat() }
                    .padding(vertical = 12.dp),
            horizontalArrangement = Arrangement.Center,
            verticalAlignment = Alignment.CenterVertically
    ) {
      Text("\u2740", color = theme.accent, fontFamily = theme.playfulFamily, fontSize = 13.sp)
      Text(
              tr("Start a new story"),
              color = theme.accent,
              fontFamily = theme.playfulFamily,
              fontSize = 14.sp,
              modifier = Modifier.padding(horizontal = 8.dp)
      )
      Text("\u2740", color = theme.accent, fontFamily = theme.playfulFamily, fontSize = 13.sp)
    }
  } else {
    Button(
            onClick = onNewChat,
            modifier = Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 12.dp),
            shape = RoundedCornerShape(14.dp),
            colors =
                    ButtonDefaults.buttonColors(
                            containerColor = theme.accent,
                            contentColor = theme.accentInk
                    )
    ) {
      Icon(Icons.Default.Add, null)
      Spacer(Modifier.width(8.dp))
      Text(tr("New chat"))
    }
  }
  val nothingToShow = scoped.isEmpty() && (projectId != null || projects.isEmpty())
  if (nothingToShow) {
    Box(Modifier.weight(1f).fillMaxWidth(), contentAlignment = Alignment.Center) {
      Column(horizontalAlignment = Alignment.CenterHorizontally) {
        if (theme.playful) {
          Text(
                  "\u2740",
                  color = theme.accent.copy(alpha = 0.5f),
                  fontFamily = theme.playfulFamily,
                  fontSize = 28.sp,
                  modifier = Modifier.padding(bottom = 6.dp)
          )
        }
        Text(
                when {
                  projectId != null -> tr("This project is empty.")
                  theme.playful -> tr("No stories yet — the garden is waiting.")
                  else -> tr("Your chats will appear here.")
                },
                color = theme.muted,
                fontFamily = if (theme.playful) theme.playfulFamily else null,
                fontSize = 14.sp,
                textAlign = TextAlign.Center
        )
      }
    }
  } else {
    // Newest activity first, so a thread that just spoke returns to the top even before the next
    // reload; pinned threads still lead. Message times are whole seconds, so the id breaks ties.
    val ordered =
            scoped.sortedWith(
                    compareByDescending<Chat> { it.pinned }
                            .thenByDescending { it.lastAt ?: 0L }
                            .thenByDescending { it.id }
            )
    LazyColumn(
            Modifier.weight(1f).fillMaxWidth(),
            contentPadding = PaddingValues(horizontal = 16.dp, vertical = 4.dp),
            verticalArrangement = Arrangement.spacedBy(10.dp)
    ) {
      if (projectId == null) {
        items(projects, key = { "project-${it.id}" }) { project ->
          ProjectRow(
                  project = project,
                  count = chats.count { it.projectId == project.id },
                  theme = theme,
                  onOpen = { onOpenProject(project) },
                  onRename = { onRenameTargetChange(project) },
                  onDelete = { deleteTarget = project }
          )
        }
      }
      items(ordered, key = { it.id }) { chat ->
        var menuExpanded by remember { mutableStateOf(false) }
        val lastAt = chat.lastAt
        Box {
          Column(
                  Modifier.fillMaxWidth()
                          .clip(
                                  if (theme.manuscript) RoundedCornerShape(0.dp)
                                  else RoundedCornerShape(16.dp)
                          )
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
                          .then(
                                  if (theme.manuscript)
                                          Modifier.drawBehind {
                                            drawLine(
                                                    brush =
                                                            Brush.horizontalGradient(
                                                                    listOf(
                                                                            Color.Transparent,
                                                                            theme.line.copy(
                                                                                    alpha = 0.9f
                                                                            ),
                                                                            Color.Transparent
                                                                    ),
                                                                    startX = 0f,
                                                                    endX = size.width
                                                            ),
                                                    start = Offset(0f, size.height - 1f),
                                                    end = Offset(size.width, size.height - 1f),
                                                    strokeWidth = 2f
                                            )
                                          }
                                  else Modifier
                          )
                          .combinedClickable(
                                  onClick = { onOpenChat(chat) },
                                  onLongClick = { menuExpanded = true }
                          )
                          .padding(14.dp)
          ) {
            Row(verticalAlignment = Alignment.CenterVertically) {
              if (theme.manuscript) {
                Text(
                        "\u2767",
                        color =
                                if (chat.pinned) theme.accent
                                else theme.accent.copy(alpha = 0.55f),
                        fontSize = 13.sp,
                        modifier = Modifier.padding(end = 8.dp)
                )
              } else if (chat.pinned) {
                if (theme.playful) {
                  Text(
                          "\u2740",
                          color = theme.accent,
                          fontFamily = theme.playfulFamily,
                          fontSize = 13.sp,
                          modifier = Modifier.padding(end = 8.dp)
                  )
                } else {
                  Icon(
                          Icons.Default.PushPin,
                          contentDescription = tr("Pinned"),
                          tint = theme.accent,
                          modifier = Modifier.padding(end = 8.dp).size(14.dp)
                  )
                }
              }
              Text(
                      localizedDisplayTitle(chat),
                      color = theme.ink,
                      fontFamily =
                              when {
                                theme.manuscript -> theme.displayFamily
                                theme.playful -> theme.playfulFamily
                                else -> null
                              },
                      fontSize = if (theme.manuscript) 17.sp else 15.sp,
                      fontWeight = if (theme.manuscript) FontWeight.Normal else FontWeight.Medium,
                      maxLines = 1,
                      modifier = Modifier.weight(1f)
              )
              if (chat.turns.isNotEmpty() && lastAt != null) {
                Text(
                        formatInterval(nowEpochSeconds() - lastAt),
                        color = theme.muted,
                        fontSize = 11.sp,
                        fontStyle = if (theme.manuscript) FontStyle.Italic else null
                )
              }
            }
            val preview =
                    if (chat.turns.isEmpty()) tr("No messages yet")
                    else
                            chat.turns.lastOrNull { it.kind != 6L && it.foldedInto == null }?.text
                                    ?: liveSummary(chat)?.text?.replace('\n', ' ') ?: ""
            Text(
                    chatScriptFonts(AnnotatedString(preview)),
                    color = theme.muted,
                    fontFamily = chatFontFamily(),
                    fontStyle = if (chatFontItalic()) FontStyle.Italic else null,
                    fontSize = 12.sp,
                    maxLines = 1,
                    modifier = Modifier.padding(top = 4.dp)
            )
          }
          ScaledDropdownMenu(expanded = menuExpanded, onDismissRequest = { menuExpanded = false }) {
            DropdownMenuItem(
                    text = { Text(if (chat.pinned) tr("Unpin") else tr("Pin")) },
                    onClick = {
                      menuExpanded = false
                      onTogglePin(chat)
                    }
            )
            DropdownMenuItem(
                    text = { Text(tr("Thread settings")) },
                    onClick = {
                      menuExpanded = false
                      onOpenSession(chat)
                    }
            )
            DropdownMenuItem(
                    text = { Text(tr("Move to project")) },
                    onClick = {
                      menuExpanded = false
                      moveTarget = chat
                    }
            )
            DropdownMenuItem(
                    text = { Text(tr("Delete chat"), color = theme.danger) },
                    onClick = {
                      menuExpanded = false
                      onDeleteChat(chat)
                    }
            )
          }
        }
      }
    }
  }
  moveTarget?.let { chat ->
    MoveToProjectDialog(
            chat = chat,
            projects = projects,
            theme = theme,
            onDismiss = { moveTarget = null },
            onMove = { project ->
              moveTarget = null
              onMoveToProject(chat, project)
            },
            onCreate = { name ->
              moveTarget = null
              onCreateProject(name)?.let { project -> onMoveToProject(chat, project.id) }
            }
    )
  }
  renameTarget?.let { project ->
    var name by remember(project.id) { mutableStateOf(project.name) }
    AlertDialog(
            onDismissRequest = { onRenameTargetChange(null) },
            title = { Text(tr("Rename project")) },
            text = {
              OutlinedTextField(
                      value = name,
                      onValueChange = { name = it },
                      label = { Text(tr("Name")) },
                      singleLine = true
              )
            },
            confirmButton = {
              TextButton(
                      enabled = name.trim().isNotEmpty(),
                      onClick = {
                        onRenameProject(project, name.trim())
                        onRenameTargetChange(null)
                      }
              ) { Text(tr("Save")) }
            },
            dismissButton = {
              TextButton(onClick = { onRenameTargetChange(null) }) { Text(tr("Cancel")) }
            }
    )
  }
  deleteTarget?.let { project ->
    AlertDialog(
            onDismissRequest = { deleteTarget = null },
            title = { Text(tr("Delete project?")) },
            text = { Text(tr("Its chats are kept and return to the chat list.")) },
            confirmButton = {
              TextButton(
                      onClick = {
                        onDeleteProject(project)
                        deleteTarget = null
                      }
              ) { Text(tr("Delete"), color = theme.danger) }
            },
            dismissButton = {
              TextButton(onClick = { deleteTarget = null }) { Text(tr("Cancel")) }
            }
    )
  }
}

@OptIn(ExperimentalFoundationApi::class)
@Composable
private fun ProjectRow(
        project: Project,
        count: Int,
        theme: AppTheme,
        onOpen: () -> Unit,
        onRename: () -> Unit,
        onDelete: () -> Unit
) {
  var menuExpanded by remember { mutableStateOf(false) }
  Box {
    Row(
            Modifier.fillMaxWidth()
                    .clip(
                            if (theme.manuscript) RoundedCornerShape(0.dp)
                            else RoundedCornerShape(16.dp)
                    )
                    .background(if (theme.manuscript) Color.Transparent else theme.surface)
                    .then(
                            if (theme.playful)
                                    Modifier.border(
                                            1.dp,
                                            theme.accent.copy(alpha = 0.5f),
                                            RoundedCornerShape(16.dp)
                                    )
                            else Modifier
                    )
                    .then(
                            if (theme.manuscript)
                                    Modifier.drawBehind {
                                      drawLine(
                                              brush =
                                                      Brush.horizontalGradient(
                                                              listOf(
                                                                      Color.Transparent,
                                                                      theme.line.copy(alpha = 0.9f),
                                                                      Color.Transparent
                                                              ),
                                                              startX = 0f,
                                                              endX = size.width
                                                      ),
                                              start = Offset(0f, size.height - 1f),
                                              end = Offset(size.width, size.height - 1f),
                                              strokeWidth = 2f
                                      )
                                    }
                            else Modifier
                    )
                    .combinedClickable(onClick = onOpen, onLongClick = { menuExpanded = true })
                    .padding(14.dp),
            verticalAlignment = Alignment.CenterVertically
    ) {
      when {
        theme.manuscript ->
                Text(
                        "\u2756",
                        color = theme.accent,
                        fontSize = 13.sp,
                        modifier = Modifier.padding(end = 8.dp)
                )
        theme.playful ->
                Text(
                        "\u2740",
                        color = theme.accent,
                        fontFamily = theme.playfulFamily,
                        fontSize = 13.sp,
                        modifier = Modifier.padding(end = 8.dp)
                )
        else ->
                Icon(
                        Icons.Default.Folder,
                        contentDescription = tr("Project"),
                        tint = theme.accent,
                        modifier = Modifier.padding(end = 8.dp).size(16.dp)
                )
      }
      Text(
              project.name,
              color = theme.ink,
              fontFamily =
                      when {
                        theme.manuscript -> theme.displayFamily
                        theme.playful -> theme.playfulFamily
                        else -> null
                      },
              fontSize = if (theme.manuscript) 17.sp else 15.sp,
              fontWeight = if (theme.manuscript) FontWeight.Normal else FontWeight.Medium,
              maxLines = 1,
              modifier = Modifier.weight(1f)
      )
      Text(
              tr("%s chats", count),
              color = theme.muted,
              fontSize = 11.sp,
              fontStyle = if (theme.manuscript) FontStyle.Italic else null
      )
    }
    ScaledDropdownMenu(expanded = menuExpanded, onDismissRequest = { menuExpanded = false }) {
      DropdownMenuItem(
              text = { Text(tr("Rename project")) },
              onClick = {
                menuExpanded = false
                onRename()
              }
      )
      DropdownMenuItem(
              text = { Text(tr("Delete project"), color = theme.danger) },
              onClick = {
                menuExpanded = false
                onDelete()
              }
      )
    }
  }
}

@Composable
private fun MoveToProjectDialog(
        chat: Chat,
        projects: List<Project>,
        theme: AppTheme,
        onDismiss: () -> Unit,
        onMove: (Long) -> Unit,
        onCreate: (String) -> Unit
) {
  var newName by remember(chat.id) { mutableStateOf("") }
  AlertDialog(
          onDismissRequest = onDismiss,
          title = { Text(tr("Move to project")) },
          text = {
            Column(
                    Modifier.heightIn(max = 360.dp)
                            .verticalScroll(rememberScrollState())
            ) {
              Row(verticalAlignment = Alignment.CenterVertically) {
                OutlinedTextField(
                        value = newName,
                        onValueChange = { newName = it },
                        label = { Text(tr("Project name")) },
                        singleLine = true,
                        modifier = Modifier.weight(1f)
                )
                Spacer(Modifier.width(8.dp))
                Button(
                        enabled = newName.trim().isNotEmpty(),
                        onClick = { onCreate(newName.trim()) }
                ) { Text(tr("Create")) }
              }
              Spacer(Modifier.height(8.dp))
              ProjectChoice(
                      label = tr("No project"),
                      selected = chat.projectId == 0L,
                      theme = theme,
                      onClick = { onMove(0) }
              )
              HorizontalDivider(color = theme.line.copy(alpha = 0.6f))
              projects.forEach { project ->
                ProjectChoice(
                        label = project.name,
                        selected = chat.projectId == project.id,
                        theme = theme,
                        onClick = { onMove(project.id) }
                )
              }
            }
          },
          confirmButton = {
            TextButton(onClick = onDismiss) { Text(tr("Cancel")) }
          }
  )
}

@Composable
private fun ProjectChoice(
        label: String,
        selected: Boolean,
        theme: AppTheme,
        onClick: () -> Unit
) {
  Row(
          Modifier.fillMaxWidth()
                  .clip(RoundedCornerShape(8.dp))
                  .clickable(onClick = onClick)
                  .padding(horizontal = 10.dp, vertical = 12.dp),
          verticalAlignment = Alignment.CenterVertically
  ) {
    Text(
            label,
            color = if (selected) theme.accent else theme.ink,
            fontWeight = if (selected) FontWeight.Medium else FontWeight.Normal,
            modifier = Modifier.weight(1f)
    )
    if (selected) {
      Text("\u2713", color = theme.accent, fontSize = 14.sp)
    }
  }
}
