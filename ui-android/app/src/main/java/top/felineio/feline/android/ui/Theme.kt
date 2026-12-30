package top.felineio.feline.android.ui

import androidx.compose.material3.ColorScheme
import androidx.compose.material3.Typography
import androidx.compose.material3.darkColorScheme
import androidx.compose.material3.lightColorScheme
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.lerp
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.Font
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.OffsetMapping
import androidx.compose.ui.text.input.TransformedText
import androidx.compose.ui.text.input.VisualTransformation
import androidx.compose.ui.unit.TextUnit
import androidx.compose.ui.unit.sp
import top.felineio.feline.android.R

/**
 * The book face: EB Garamond, an old-style serif with a calligraphic italic (SIL Open Font
 * License). Bundled so manuscript palettes read like printed type instead of the system's anonymous
 * serif.
 */
private val BookFamily: FontFamily =
        FontFamily(
                Font(R.font.eb_garamond, FontWeight.Normal, FontStyle.Normal),
                Font(R.font.eb_garamond_semibold, FontWeight.SemiBold, FontStyle.Normal),
                Font(R.font.eb_garamond_semibold, FontWeight.Bold, FontStyle.Normal),
                Font(R.font.eb_garamond_italic, FontWeight.Normal, FontStyle.Italic)
        )

/** Blackletter for titles and rubrics: the blackletter of a medieval European codex. */
private val DisplayFamily: FontFamily =
        FontFamily(Font(R.font.unifraktur, FontWeight.Normal, FontStyle.Normal))

/**
 * A bundled warm handwriting face for the playful palettes (Patrick Hand, SIL OFL). It is always
 * available, so the cute themes keep their friendly look even before the CJK fallback is prepared.
 */
private val PlayfulFamily: FontFamily =
        FontFamily(Font(R.font.patrick_hand, FontWeight.Normal, FontStyle.Normal))

data class AppTheme(
        val id: String,
        val name: String,
        val dark: Boolean,
        val serif: Boolean,
        val canvas: Color,
        val surface: Color,
        val surfaceHigh: Color,
        val ink: Color,
        val muted: Color,
        val line: Color,
        val accent: Color,
        val accentInk: Color,
        val danger: Color,
        /** Warm palettes get a faint amber cast in the prose instead of a greyish cream. */
        val warm: Boolean = false,
        /**
         * Every palette is a medieval one: the conversation prints as a page of an old book, with
         * rubricated labels, no bubbles, drop caps and ornaments. There is no plain app look to
         * fall back to, so this is kept only as a readable name for that single appearance.
         */
        val manuscript: Boolean = true,
        /**
         * A bright, playful palette (Sakura) that prints in a warm handwriting face instead of the
         * book faces. It opts out of the parchment look and uses the ordinary rounded chat bubbles.
         */
        val playful: Boolean = false,
        /**
         * The dim variants print on a true black canvas. Monospace runs sit on absolute black
         * there, instead of a sunken tint that would still glow against the void.
         */
        val dim: Boolean = false
) {
    val fontFamily: FontFamily
        get() =
                when {
                    playful -> playfulFamily
                    serif -> cjkBook ?: BookFamily
                    else -> FontFamily.Default
                }

    /**
     * The display face for titles: the blackletter used for rubrics and capitals on medieval pages,
     * the playful face on Sakura pages, and the device face on modern Catppuccin pages.
     */
    val displayFamily: FontFamily
        get() =
                when {
                    playful -> playfulFamily
                    manuscript -> cjkDisplay ?: DisplayFamily
                    else -> FontFamily.Default
                }

    /**
     * The face chain chosen in Settings, used for roleplay prose and chat. The first selected face
     * is primary; later ones are Android fallbacks for characters it cannot draw.
     */
    val scriptFamily: FontFamily
        get() = if (playful) playfulFamily else chainFamily ?: BookFamily

    /**
     * The friendly handwritten face for playful palettes. Prefers the embedded Patrick Hand (with
     * its CJK fallback, once built) and otherwise the bundled file, so it is never a book face.
     */
    val playfulFamily: FontFamily
        get() = faceFams["patrick"] ?: PlayfulFamily

    /** The ordered face chain currently chosen in Settings. */
    val fontChainIds: List<String>
        get() = fontChain

    /**
     * A picked face may have no upright cut (a script-only hand, say), so every run set in it is
     * drawn italic: emphasis, plain prose and labels alike. Only the primary face matters here.
     */
    val scriptItalic: Boolean
        get() = fontChain.firstOrNull() in ItalicLatinFaces

    /**
     * The regular body tone for long-form reading. Rather than pushing [ink] toward pure white or
     * black (which glares on a dark page), it is softened toward [canvas], keeping prose calm over
     * long sessions. Bold text shares this tone; italics use [italicInk] instead.
     */
    val bodyInk: Color
        get() {
            val base = lerp(ink, canvas, if (dark) 0.20f else 0.10f)
            if (!warm) return base
            val glow = if (dark) Color(0xFFFFC98A) else Color(0xFF5C3318)
            return lerp(base, glow, if (dark) 0.12f else 0.10f)
        }

    /** User prompts sit a little quieter than the assistant's prose. */
    val promptInk: Color
        get() = lerp(bodyInk, muted, 0.45f)

    /** Italics are an accent: softer than the prose, but still readable. */
    val italicInk: Color
        get() = lerp(muted, canvas, if (dark) 0.07f else 0.04f)

    /** The chat prose size; monospace runs (tool traffic and code) sit one notch below it. */
    val chatTextSize: TextUnit
        get() = if (manuscript) 15.sp else 14.sp

    /** Monospace text at 0.9 of the chat prose size, so code never shouts over the page. */
    val monoTextSize: TextUnit
        get() = chatTextSize * 0.9f

    /** Monospace line height, tight enough to read as a block of code. */
    val monoLineHeight: TextUnit
        get() = monoTextSize * 1.4f

    /** Tool calls and results are reference traffic, so they sit lower still: 0.75 of the prose. */
    val toolTextSize: TextUnit
        get() = chatTextSize * 0.75f

    /** Line height for tool traffic, keeping the small block readable. */
    val toolLineHeight: TextUnit
        get() = toolTextSize * 1.4f

    /**
     * The slip behind monospace runs: a raised tint on a bright page, a sunken one on a dark page,
     * and absolute black on the dim variants whose canvas already is black.
     */
    val codeSurface: Color
        get() = if (dim) Color.Black else surfaceHigh

    fun colorScheme(): ColorScheme {
        val base =
                if (dark) {
                    darkColorScheme(
                            primary = accent,
                            onPrimary = accentInk,
                            primaryContainer = surfaceHigh,
                            onPrimaryContainer = ink,
                            secondary = accent,
                            onSecondary = accentInk,
                            secondaryContainer = surfaceHigh,
                            onSecondaryContainer = ink,
                            background = canvas,
                            onBackground = ink,
                            surface = surface,
                            onSurface = ink,
                            surfaceVariant = surfaceHigh,
                            onSurfaceVariant = muted,
                            surfaceContainerLowest = canvas,
                            surfaceContainerLow = surface,
                            surfaceContainer = surface,
                            surfaceContainerHigh = surfaceHigh,
                            surfaceContainerHighest = surfaceHigh,
                            surfaceTint = accent,
                            inverseSurface = ink,
                            inverseOnSurface = canvas,
                            inversePrimary = accent,
                            outline = line,
                            outlineVariant = line,
                            error = danger,
                            onError = Color.White
                    )
                } else {
                    lightColorScheme(
                            primary = accent,
                            onPrimary = accentInk,
                            primaryContainer = surfaceHigh,
                            onPrimaryContainer = ink,
                            secondary = accent,
                            onSecondary = accentInk,
                            secondaryContainer = surfaceHigh,
                            onSecondaryContainer = ink,
                            background = canvas,
                            onBackground = ink,
                            surface = surface,
                            onSurface = ink,
                            surfaceVariant = surfaceHigh,
                            onSurfaceVariant = muted,
                            surfaceContainerLowest = canvas,
                            surfaceContainerLow = surface,
                            surfaceContainer = surface,
                            surfaceContainerHigh = surfaceHigh,
                            surfaceContainerHighest = surfaceHigh,
                            surfaceTint = accent,
                            inverseSurface = ink,
                            inverseOnSurface = canvas,
                            inversePrimary = accent,
                            outline = line,
                            outlineVariant = line,
                            error = danger,
                            onError = Color.White
                    )
                }
        return base
    }

    fun typography(): Typography {
        val face =
                when {
                    playful -> playfulFamily
                    serif -> cjkBook ?: BookFamily
                    else -> return Typography()
                }
        val base = Typography()
        fun TextStyle.withFont() = copy(fontFamily = face)
        return Typography(
                displayLarge = base.displayLarge.withFont(),
                displayMedium = base.displayMedium.withFont(),
                displaySmall = base.displaySmall.withFont(),
                headlineLarge = base.headlineLarge.withFont(),
                headlineMedium = base.headlineMedium.withFont(),
                headlineSmall = base.headlineSmall.withFont(),
                titleLarge = base.titleLarge.withFont(),
                titleMedium = base.titleMedium.withFont(),
                titleSmall = base.titleSmall.withFont(),
                bodyLarge = base.bodyLarge.withFont(),
                bodyMedium = base.bodyMedium.withFont(),
                bodySmall = base.bodySmall.withFont(),
                labelLarge = base.labelLarge.withFont(),
                labelMedium = base.labelMedium.withFont(),
                labelSmall = base.labelSmall.withFont()
        )
    }
}

/**
 * Themes are explicit: the app never follows the system light/dark setting. The Catppuccin palettes
 * come first so Latte is the default; they print as a modern app without manuscript ornaments. The
 * medieval palettes use a serif face to match the roleplay mood.
 */
val AppThemes: List<AppTheme> =
        listOf(
                AppTheme(
                        id = "catppuccin-latte",
                        name = "Latte",
                        dark = false,
                        serif = false,
                        canvas = Color(0xFFEFF1F5),
                        surface = Color(0xFFE6E9EF),
                        surfaceHigh = Color(0xFFDCE0E8),
                        ink = Color(0xFF4C4F69),
                        muted = Color(0xFF6C6F85),
                        line = Color(0xFFCCD0DA),
                        accent = Color(0xFF8839EF),
                        accentInk = Color(0xFFEFF1F5),
                        danger = Color(0xFFD20F39),
                        manuscript = false
                ),
                AppTheme(
                        id = "catppuccin-frappe",
                        name = "Frappé",
                        dark = true,
                        serif = false,
                        canvas = Color(0xFF303446),
                        surface = Color(0xFF292C3C),
                        surfaceHigh = Color(0xFF232634),
                        ink = Color(0xFFC6D0F5),
                        muted = Color(0xFFA5ADCE),
                        line = Color(0xFF414559),
                        accent = Color(0xFFCA9EE6),
                        accentInk = Color(0xFF232634),
                        danger = Color(0xFFE78284),
                        manuscript = false
                ),
                AppTheme(
                        id = "catppuccin-macchiato",
                        name = "Macchiato",
                        dark = true,
                        serif = false,
                        canvas = Color(0xFF24273A),
                        surface = Color(0xFF1E2030),
                        surfaceHigh = Color(0xFF181926),
                        ink = Color(0xFFCAD3F5),
                        muted = Color(0xFFA5ADCB),
                        line = Color(0xFF363A4F),
                        accent = Color(0xFFC6A0F6),
                        accentInk = Color(0xFF181926),
                        danger = Color(0xFFED8796),
                        manuscript = false
                ),
                AppTheme(
                        id = "catppuccin-mocha",
                        name = "Mocha",
                        dark = true,
                        serif = false,
                        canvas = Color(0xFF1E1E2E),
                        surface = Color(0xFF181825),
                        surfaceHigh = Color(0xFF11111B),
                        ink = Color(0xFFCDD6F4),
                        muted = Color(0xFFA6ADC8),
                        line = Color(0xFF313244),
                        accent = Color(0xFFCBA6F7),
                        accentInk = Color(0xFF11111B),
                        danger = Color(0xFFF38BA8),
                        manuscript = false
                ),
                AppTheme(
                        id = "illuminated",
                        name = "Illuminated",
                        dark = false,
                        serif = true,
                        canvas = Color(0xFFF3E9D2),
                        surface = Color(0xFFEADDC3),
                        surfaceHigh = Color(0xFFDFCFAC),
                        ink = Color(0xFF3A2D1C),
                        muted = Color(0xFF786449),
                        line = Color(0xFFD2C09C),
                        accent = Color(0xFF7B2D26),
                        accentInk = Color(0xFFFFF8EA),
                        danger = Color(0xFF9E2B2B),
                        warm = true
                ),
                AppTheme(
                        id = "scriptorium",
                        name = "Scriptorium",
                        dark = false,
                        serif = true,
                        canvas = Color(0xFFF0E4C6),
                        surface = Color(0xFFE9DAB8),
                        surfaceHigh = Color(0xFFDECDA4),
                        ink = Color(0xFF2C2215),
                        muted = Color(0xFF6B573A),
                        line = Color(0xFFC8B287),
                        accent = Color(0xFF8A2B1F),
                        accentInk = Color(0xFFFBF2DE),
                        danger = Color(0xFF9E2B2B),
                        warm = true
                ),
                AppTheme(
                        id = "grimoire",
                        name = "Grimoire",
                        dark = true,
                        serif = true,
                        canvas = Color(0xFF16110D),
                        surface = Color(0xFF211A14),
                        surfaceHigh = Color(0xFF2B2219),
                        ink = Color(0xFFEADCC3),
                        muted = Color(0xFFA6957A),
                        line = Color(0xFF3B2F23),
                        accent = Color(0xFFC9A227),
                        accentInk = Color(0xFF1A140E),
                        danger = Color(0xFFD46A6A),
                        warm = true
                ),
                AppTheme(
                        id = "sage",
                        name = "Sage Codex",
                        dark = false,
                        serif = true,
                        canvas = Color(0xFFECF1E6),
                        surface = Color(0xFFE0E9D7),
                        surfaceHigh = Color(0xFFD2DFC6),
                        ink = Color(0xFF25301F),
                        muted = Color(0xFF5E7055),
                        line = Color(0xFFC4D2B8),
                        accent = Color(0xFF3E6B46),
                        accentInk = Color(0xFFF4FAF0),
                        danger = Color(0xFFA03A3A)
                ),
                AppTheme(
                        id = "obsidian",
                        name = "Obsidian",
                        dark = true,
                        serif = true,
                        canvas = Color(0xFF0F1218),
                        surface = Color(0xFF181D26),
                        surfaceHigh = Color(0xFF202733),
                        ink = Color(0xFFDCE4F2),
                        muted = Color(0xFF8B97AE),
                        line = Color(0xFF2B3340),
                        accent = Color(0xFF8FA9D9),
                        accentInk = Color(0xFF0E1219),
                        danger = Color(0xFFE07A7A)
                ),
                AppTheme(
                        id = "rosewood",
                        name = "Rosewood",
                        dark = false,
                        serif = true,
                        canvas = Color(0xFFF6ECE8),
                        surface = Color(0xFFEDDFD8),
                        surfaceHigh = Color(0xFFE2D0C7),
                        ink = Color(0xFF3A2A26),
                        muted = Color(0xFF7C625B),
                        line = Color(0xFFD9C4BB),
                        accent = Color(0xFF8C3B4A),
                        accentInk = Color(0xFFFFF6F2),
                        danger = Color(0xFFA33A3A),
                        warm = true
                ),
                AppTheme(
                        id = "ember",
                        name = "Ember",
                        dark = true,
                        serif = true,
                        canvas = Color(0xFF17100D),
                        surface = Color(0xFF221813),
                        surfaceHigh = Color(0xFF2D201A),
                        ink = Color(0xFFF0DCC8),
                        muted = Color(0xFFB09882),
                        line = Color(0xFF3E2C23),
                        accent = Color(0xFFE07B39),
                        accentInk = Color(0xFF1A110D),
                        danger = Color(0xFFE06C75),
                        warm = true
                ),
                AppTheme(
                        id = "vellum",
                        name = "Vellum",
                        dark = false,
                        serif = true,
                        canvas = Color(0xFFF1EFE7),
                        surface = Color(0xFFE7E4D8),
                        surfaceHigh = Color(0xFFDAD6C6),
                        ink = Color(0xFF2F2E28),
                        muted = Color(0xFF6B6A5E),
                        line = Color(0xFFCFCABA),
                        accent = Color(0xFF4A5D7E),
                        accentInk = Color(0xFFF8F9FB),
                        danger = Color(0xFFA03A3A)
                ),
                AppTheme(
                        id = "nocturne",
                        name = "Nocturne",
                        dark = true,
                        serif = true,
                        canvas = Color(0xFF12111A),
                        surface = Color(0xFF1B1926),
                        surfaceHigh = Color(0xFF242232),
                        ink = Color(0xFFE6E1F0),
                        muted = Color(0xFF9A93B3),
                        line = Color(0xFF322F45),
                        accent = Color(0xFFB49BE0),
                        accentInk = Color(0xFF14121C),
                        danger = Color(0xFFE07A8A)
                ),
                AppTheme(
                        id = "nocturne-dim",
                        name = "Nocturne Dim",
                        dark = true,
                        serif = true,
                        canvas = Color(0xFF000000),
                        surface = Color(0xFF1B1926),
                        surfaceHigh = Color(0xFF242232),
                        ink = Color(0xFFE6E1F0),
                        muted = Color(0xFF9A93B3),
                        line = Color(0xFF322F45),
                        accent = Color(0xFFB49BE0),
                        accentInk = Color(0xFF14121C),
                        danger = Color(0xFFE07A8A),
                        dim = true
                ),
                AppTheme(
                        id = "highland",
                        name = "Highland",
                        dark = true,
                        serif = true,
                        canvas = Color(0xFF10150F),
                        surface = Color(0xFF171E16),
                        surfaceHigh = Color(0xFF20291E),
                        ink = Color(0xFFDCE6D6),
                        muted = Color(0xFF93A48C),
                        line = Color(0xFF2A3527),
                        accent = Color(0xFF8FB573),
                        accentInk = Color(0xFF10150F),
                        danger = Color(0xFFD9736B)
                ),
                AppTheme(
                        id = "highland-dim",
                        name = "Highland Dim",
                        dark = true,
                        serif = true,
                        canvas = Color(0xFF000000),
                        surface = Color(0xFF111711),
                        surfaceHigh = Color(0xFF192219),
                        ink = Color(0xFFC4D0BD),
                        muted = Color(0xFF82957B),
                        line = Color(0xFF273226),
                        accent = Color(0xFF7FA56A),
                        accentInk = Color(0xFF0A0F09),
                        danger = Color(0xFFC66E64),
                        dim = true
                ),
                AppTheme(
                        id = "sakura",
                        name = "Sakura",
                        dark = false,
                        serif = false,
                        canvas = Color(0xFFFFF5F7),
                        surface = Color(0xFFFFEBF0),
                        surfaceHigh = Color(0xFFFBD9E4),
                        ink = Color(0xFF4A2E38),
                        muted = Color(0xFF9C7686),
                        line = Color(0xFFF2CBD8),
                        accent = Color(0xFFE0648E),
                        accentInk = Color(0xFFFFFFFF),
                        danger = Color(0xFFCB4A67),
                        manuscript = false,
                        playful = true
                ),
                AppTheme(
                        id = "sakura-night",
                        name = "Sakura Night",
                        dark = true,
                        serif = false,
                        canvas = Color(0xFF1F1319),
                        surface = Color(0xFF2A1A22),
                        surfaceHigh = Color(0xFF37222D),
                        ink = Color(0xFFF3DCE7),
                        muted = Color(0xFFB98FA0),
                        line = Color(0xFF45293A),
                        accent = Color(0xFFF07BA6),
                        accentInk = Color(0xFF2A0F19),
                        danger = Color(0xFFE86A87),
                        manuscript = false,
                        playful = true
                ),
                AppTheme(
                        id = "sakura-dim",
                        name = "Sakura Dim",
                        dark = true,
                        serif = false,
                        canvas = Color(0xFF000000),
                        surface = Color(0xFF171015),
                        surfaceHigh = Color(0xFF21161D),
                        ink = Color(0xFFD2B9C6),
                        muted = Color(0xFF9A7887),
                        line = Color(0xFF32212A),
                        accent = Color(0xFFC97A95),
                        accentInk = Color(0xFF1A0B11),
                        danger = Color(0xFFC96A7C),
                        manuscript = false,
                        playful = true,
                        dim = true
                )
        )

fun themeById(id: String?): AppTheme {
    // "Pitch Black" is retired in favour of Nocturne Dim; keep old saves on a dark page.
    val resolved = if (id == "pitch") "nocturne-dim" else id
    return AppThemes.firstOrNull { it.id == resolved }
            ?: AppThemes.firstOrNull { it.id == "catppuccin-latte" } ?: AppThemes.first()
}

/**
 * Re-tags the CJK runs of [text] with the script face chain chosen in Settings, so Chinese and
 * Japanese glyphs keep the user's selected faces while Latin and punctuation keep the surrounding
 * font. Returns [text] unchanged on non-manuscript themes or when no chain is available.
 */
internal fun AppTheme.localizedFonts(text: AnnotatedString): AnnotatedString {
    if (!serif) return text
    val face = chainFamily ?: return text
    val s = text.text
    val builder = AnnotatedString.Builder(text)
    var i = 0
    while (i < s.length) {
        val cp = s.codePointAt(i)
        if (!isCjk(cp)) {
            i += Character.charCount(cp)
            continue
        }
        val start = i
        while (i < s.length && isCjk(s.codePointAt(i))) i += Character.charCount(s.codePointAt(i))
        builder.addStyle(SpanStyle(fontFamily = face), start, i)
    }
    return builder.toAnnotatedString()
}

/**
 * Re-tags the CJK runs of chat text with the Chinese and Japanese faces the user chose in Settings.
 * Chat text never takes a face from the theme: Latin runs keep the chat face supplied by the Text
 * style, and CJK runs take the picker's faces. Applies on every theme, unconditionally.
 */
internal fun chatScriptFonts(text: AnnotatedString): AnnotatedString {
    val face = chainFamily ?: return text
    val s = text.text
    val builder = AnnotatedString.Builder(text)
    var i = 0
    while (i < s.length) {
        val cp = s.codePointAt(i)
        if (!isCjk(cp)) {
            i += Character.charCount(cp)
            continue
        }
        val start = i
        while (i < s.length && isCjk(s.codePointAt(i))) i += Character.charCount(s.codePointAt(i))
        builder.addStyle(SpanStyle(fontFamily = face), start, i)
    }
    return builder.toAnnotatedString()
}

/**
 * A no-offset transform that gives CJK runs the chat faces chosen in Settings. Used by the composer
 * so chat input follows the same faces as the transcript, never the theme.
 */
internal fun chatScriptTransformation(): VisualTransformation = VisualTransformation { text ->
    TransformedText(chatScriptFonts(text), OffsetMapping.Identity)
}

private fun isKana(cp: Int): Boolean =
        cp in 0x3040..0x30FF || cp in 0x31F0..0x31FF || cp in 0xFF66..0xFF9D

private fun isCjk(cp: Int): Boolean =
        isKana(cp) ||
                cp in 0x3000..0x303F ||
                cp in 0x3400..0x4DBF ||
                cp in 0x4E00..0x9FFF ||
                cp in 0xF900..0xFAFF ||
                cp in 0xFF00..0xFFEF ||
                cp in 0x20000..0x2FA1F
