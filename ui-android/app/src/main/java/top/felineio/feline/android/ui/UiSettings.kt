package top.felineio.feline.android.ui

import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.text.font.AndroidFont
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontLoadingStrategy
import androidx.compose.ui.text.font.FontStyle
import androidx.compose.ui.text.font.FontWeight
import top.felineio.feline.android.R

/**
 * The bundled faces. Each bundled file is wrapped in a `CustomFallbackBuilder` so Latin keeps its
 * own cut and unsupported glyphs fall back to the device's serif face; no CJK font is attached by
 * default, only the ones chosen in the face chain. Crucially there is one entry *per weight and
 * style*, so the real Garamond italic (and semibold) still applies to Latin text; only the fallback
 * glyphs (which have no italic anyway) are synthesised. Resolved once per process; null until
 * [prepareFontFamilies] runs, and below API 29.
 */
internal var cjkBook by mutableStateOf<FontFamily?>(null)
internal var cjkDisplay by mutableStateOf<FontFamily?>(null)

// The embedded faces available to the picker, keyed by id, plus their single-face Compose views
// for previews. Built once in [prepareFontFamilies] from bundled files only; no font from the
// device is ever offered. [rawFamilies] is kept in Android form so several can be chained into
// one fallback typeface.
internal var faceFams: Map<String, FontFamily> = emptyMap()
internal var rawFamilies: Map<String, android.graphics.fonts.FontFamily> = emptyMap()

// The user's ordered fallback chain: the first face is primary, later faces cover characters the
// earlier ones cannot draw. Held as state so a change redraws every reader of AppTheme.
internal var fontChain by mutableStateOf<List<String>>(emptyList())
internal var chainFamily by mutableStateOf<FontFamily?>(null)

// Reading sizes: the interface (lists, settings, titles) and the chat prose are scaled
// independently (1f = the app's native type size). Held as state so a change recomposes.
internal var uiScaleState by mutableStateOf(1f)
internal var chatScaleState by mutableStateOf(1f)

// The chat view's own face, chosen by the user. Kept apart from the theme on purpose: the theme
// never touches chat text. "follow" mirrors the script face, "default" the device's own face.
internal var chatFontSel by mutableStateOf("follow")

/** A pre-built [android.graphics.Typeface] exposed to Compose at a fixed weight and style. */
internal class TypefaceFont(
        private val typeface: android.graphics.Typeface,
        override val weight: FontWeight,
        override val style: FontStyle
) :
        AndroidFont(
                FontLoadingStrategy.Blocking,
                object : AndroidFont.TypefaceLoader {
                  override fun loadBlocking(
                          context: android.content.Context,
                          font: AndroidFont
                  ): android.graphics.Typeface = typeface

                  override suspend fun awaitLoad(
                          context: android.content.Context,
                          font: AndroidFont
                  ): android.graphics.Typeface = typeface
                }
        )

internal fun prepareFontFamilies(context: android.content.Context) {
  if (cjkBook != null) return
  if (android.os.Build.VERSION.SDK_INT < 29) return
  val cache = context.cacheDir
  // Resolve every style with the device serif as fallback so CJK and other missing glyphs use the
  // system face instead of a bundled font.
  fun fallback(resId: Int, name: String): android.graphics.Typeface? =
          runCatching {
                    val file = java.io.File(cache, "cjk_$name.ttf")
                    if (!file.exists()) {
                      context.resources.openRawResource(resId).use { input ->
                        file.outputStream().use { output -> input.copyTo(output) }
                      }
                    }
                    val font = android.graphics.fonts.Font.Builder(file).build()
                    val family = android.graphics.fonts.FontFamily.Builder(font).build()
                    android.graphics.Typeface.CustomFallbackBuilder(family)
                            .setSystemFallback("serif")
                            .build()
                  }
                  .getOrNull()
  val regular = fallback(R.font.eb_garamond, "regular") ?: return
  val semibold = fallback(R.font.eb_garamond_semibold, "semibold") ?: return
  val italic = fallback(R.font.eb_garamond_italic, "italic") ?: return
  cjkBook =
          FontFamily(
                  TypefaceFont(regular, FontWeight.Normal, FontStyle.Normal),
                  TypefaceFont(semibold, FontWeight.SemiBold, FontStyle.Normal),
                  TypefaceFont(semibold, FontWeight.Bold, FontStyle.Normal),
                  TypefaceFont(italic, FontWeight.Normal, FontStyle.Italic)
          )
  cjkDisplay =
          fallback(R.font.unifraktur, "display")?.let {
            FontFamily(TypefaceFont(it, FontWeight.Normal, FontStyle.Normal))
          }
  // Build the registry of embedded faces. Only files shipped in the APK are exposed; the device's
  // own fonts are never listed or used. Raw Android families are kept so the selected faces can be
  // chained into a single typeface whose fallbacks fill in unsupported characters.
  fun rawFamily(resId: Int, name: String): android.graphics.fonts.FontFamily? =
          runCatching {
                    val file = java.io.File(cache, name)
                    if (!file.exists()) {
                      context.resources.openRawResource(resId).use { input ->
                        file.outputStream().use { output -> input.copyTo(output) }
                      }
                    }
                    val font = android.graphics.fonts.Font.Builder(file).build()
                    android.graphics.fonts.FontFamily.Builder(font).build()
                  }
                  .getOrNull()
  rawFamilies =
          listOfNotNull(
                          rawFamily(R.font.eb_garamond, "raw_garamond.ttf")?.let {
                            "garamond" to it
                          },
                          rawFamily(R.font.unifraktur, "raw_blackletter.ttf")?.let {
                            "blackletter" to it
                          },
                          rawFamily(R.font.patrick_hand, "raw_patrick.ttf")?.let { "patrick" to it }
                  )
                  .toMap()
  faceFams =
          rawFamilies.mapValues { (_, family) ->
            FontFamily(
                    TypefaceFont(
                            android.graphics.Typeface.CustomFallbackBuilder(family).build(),
                            FontWeight.Normal,
                            FontStyle.Normal
                    )
            )
          }

  val prefs = context.getSharedPreferences("composer", android.content.Context.MODE_PRIVATE)
  val storedChain = prefs.getString("font_chain", null)
  // Migrate the old three separate picks (English, Chinese, Japanese) into one ordered chain.
  // Only Latin faces remain bundled, so legacy CJK ids are simply dropped by the filter below.
  val migrated = listOf(prefs.getString("font_latin", "garamond") ?: "garamond")
  val requested =
          if (!storedChain.isNullOrBlank())
                  storedChain.split(",").map { it.trim() }.filter { it.isNotEmpty() }
          else migrated
  fontChain =
          requested.filter { rawFamilies.containsKey(it) }.distinct().ifEmpty {
            listOf("garamond").filter { rawFamilies.containsKey(it) }
          }
  chatFontSel = prefs.getString("font_chat", chatFontSel) ?: chatFontSel
  val legacyScale = prefs.getFloat("font_scale", 1f)
  uiScaleState = prefs.getFloat("ui_scale", legacyScale)
  chatScaleState = prefs.getFloat("chat_scale", legacyScale)
  applyFontSelections()
}

/** Builds one typeface from the ordered faces, so each fills in glyphs the earlier ones lack. */
internal fun buildChain(ids: List<String>): FontFamily? {
  val families = ids.mapNotNull { rawFamilies[it] }.take(5)
  if (families.isEmpty()) return null
  return runCatching {
            val builder = android.graphics.Typeface.CustomFallbackBuilder(families.first())
            families.drop(1).forEach { builder.addCustomFallback(it) }
            builder.setSystemFallback("serif")
            FontFamily(TypefaceFont(builder.build(), FontWeight.Normal, FontStyle.Normal))
          }
          .getOrNull()
}

/** Pushes the current font chain onto the reactive script role. */
internal fun applyFontSelections() {
  chainFamily = buildChain(fontChain)
}

/** Adds or removes a face from the chain, then applies and persists the new order. */
internal fun toggleFontChain(context: android.content.Context, id: String) {
  val next = fontChain.toMutableList()
  if (!next.remove(id)) next.add(id)
  fontChain = next
  context.getSharedPreferences("composer", android.content.Context.MODE_PRIVATE)
          .edit()
          .putString("font_chain", next.joinToString(","))
          .apply()
  applyFontSelections()
}

/**
 * The user's chosen face for the chat view. Never null, so chat text never falls back to a theme
 * face. Independent of the selected theme by design.
 */
internal fun chatFontFamily(): FontFamily =
        when (chatFontSel) {
          "default" -> FontFamily.Default
          "follow", "" -> chainFamily ?: FontFamily.Default
          else -> faceFams[chatFontSel] ?: chainFamily ?: FontFamily.Default
        }

/** True when the chosen chat face is one that is always set italic, e.g. a script-only cut. */
internal fun chatFontItalic(): Boolean =
        when (chatFontSel) {
          "default" -> false
          "follow", "" -> fontChain.firstOrNull() in ItalicLatinFaces
          else -> chatFontSel in ItalicLatinFaces
        }

/** The selected chat face id, so the picker can show the current choice. */
internal fun chatFontId(): String = chatFontSel

/** Current interface size multiplier. Read in composition so a change recomposes the tree. */
internal fun uiScale(): Float = uiScaleState

/** Current chat prose size multiplier. Read in composition so a change recomposes the tree. */
internal fun chatScale(): Float = chatScaleState

/** Persists a new interface size and applies it immediately. */
internal fun setUiScale(context: android.content.Context, scale: Float) {
  context.getSharedPreferences("composer", android.content.Context.MODE_PRIVATE)
          .edit()
          .putFloat("ui_scale", scale)
          .apply()
  uiScaleState = scale
}

/** Persists a new chat prose size and applies it immediately. */
internal fun setChatScale(context: android.content.Context, scale: Float) {
  context.getSharedPreferences("composer", android.content.Context.MODE_PRIVATE)
          .edit()
          .putFloat("chat_scale", scale)
          .apply()
  chatScaleState = scale
}

/** One selectable reading size: a multiplier and the name shown in the picker. */
internal data class FontScaleOption(val scale: Float, val label: String)

/** Reading sizes offered in Appearance. All scale every piece of text in the app. */
internal val FontScaleOptions: List<FontScaleOption> =
        listOf(
                FontScaleOption(0.85f, "Small"),
                FontScaleOption(1f, "Normal"),
                FontScaleOption(1.15f, "Large"),
                FontScaleOption(1.3f, "Larger"),
                FontScaleOption(1.5f, "Largest")
        )

/** The embedded face for a picker option, for previewing the label in its own type. */
internal fun previewFont(id: String): FontFamily? = faceFams[id]

/**
 * Latin faces with no upright cut: they are always set italic, whatever the text asks for. Empty
 * today, since every bundled face has a cut of its own; the hook stays for a script-only face.
 */
internal val ItalicLatinFaces: Set<String> = emptySet()

/** True when [id] names a Latin face that must always be rendered italic. */
internal fun isItalicLatinFace(id: String): Boolean = id in ItalicLatinFaces

/** One selectable embedded face: an id and the name shown in the picker. */
internal data class FontOption(val id: String, val label: String)

/** Embedded Latin faces. Each label previews in its own type. */
internal val LatinFontOptions: List<FontOption> =
        listOf(
                FontOption("patrick", "Patrick Hand"),
                FontOption("garamond", "Garamond"),
                FontOption("blackletter", "Blackletter")
        )

/** Every embedded face, in the order shown by the single multi-select picker. */
internal val FontOptions: List<FontOption> = LatinFontOptions

/** The name shown for a face id, falling back to the raw id if it is unknown. */
internal fun fontLabel(id: String): String = FontOptions.firstOrNull { it.id == id }?.label ?: id

/** Chat-view faces: follow the script face, the device's own, then the embedded Latin faces. */
internal val ChatFontOptions: List<FontOption> =
        listOf(
                FontOption("follow", "Follow script face"),
                FontOption("default", "Device default")
        ) + LatinFontOptions

/** Reads the stored theme id, or null before the user has picked one. */
internal fun storedThemeId(context: android.content.Context): String? =
        context.getSharedPreferences("composer", android.content.Context.MODE_PRIVATE)
                .getString("theme", null)
