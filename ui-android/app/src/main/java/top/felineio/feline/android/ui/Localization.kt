package top.felineio.feline.android.ui

import android.content.Context
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import java.util.Locale
import uniffi.feline_ffi.Chat
import uniffi.feline_ffi.apiKindLabel

internal enum class AppLanguage(val code: String, val label: String) {
  EN_US("en-US", "English (US)"),
  ZH_CN("zh-CN", "简体中文"),
  ZH_TW("zh-TW", "繁體中文"),
  JA_JP("ja-JP", "日本語"),
  DE_DE("de-DE", "Deutsch"),
  FR_FR("fr-FR", "Français")
}

internal var appLanguage by mutableStateOf(AppLanguage.EN_US)
internal var followSystemLanguage by mutableStateOf(true)

private fun systemLanguage(): AppLanguage {
  val locale = Locale.getDefault()
  return when (locale.language.lowercase(Locale.ROOT)) {
    "zh" ->
            if (locale.country.uppercase(Locale.ROOT) in setOf("TW", "HK", "MO"))
                    AppLanguage.ZH_TW
            else AppLanguage.ZH_CN
    "ja" -> AppLanguage.JA_JP
    "de" -> AppLanguage.DE_DE
    "fr" -> AppLanguage.FR_FR
    else -> AppLanguage.EN_US
  }
}

internal fun prepareLanguage(context: Context) {
  val stored =
          context.getSharedPreferences("composer", Context.MODE_PRIVATE)
                  .getString("language", null)
  val explicit = AppLanguage.values().firstOrNull { it.code == stored }
  if (explicit == null) {
    followSystemLanguage = true
    appLanguage = systemLanguage()
  } else {
    followSystemLanguage = false
    appLanguage = explicit
  }
}

internal fun setLanguage(context: Context, language: AppLanguage?) {
  if (language == null) {
    followSystemLanguage = true
    appLanguage = systemLanguage()
  } else {
    followSystemLanguage = false
    appLanguage = language
  }
  context.getSharedPreferences("composer", Context.MODE_PRIVATE)
          .edit()
          .putString("language", language?.code ?: "system")
          .apply()
}

internal fun tr(key: String, vararg args: Any): String {
  val template = Translations[appLanguage]?.get(key) ?: key
  if (args.isEmpty()) return template
  return String.format(Locale.ROOT, template, *args)
}

internal fun localizedDisplayTitle(chat: Chat): String =
        if (chat.title.isEmpty()) tr("Untitled") else chat.title

internal fun localizedPromptName(chat: Chat): String {
  val label = chat.promptLabel.trim()
  return if (label.isEmpty()) tr("You") else label
}

internal fun localizedAnswerName(chat: Chat, manuscript: Boolean, playful: Boolean): String {
  val label = chat.answerLabel.trim()
  if (label.isNotEmpty()) return label
  return when {
    manuscript -> tr("The Tale")
    playful -> tr("Your Companion")
    else -> tr("Assistant")
  }
}

internal fun localizedApiKindLabel(api: uniffi.feline_ffi.ApiKind): String = tr(apiKindLabel(api))
