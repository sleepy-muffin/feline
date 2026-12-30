package top.felineio.feline.android.ui

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.draw.drawWithContent
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.BlendMode
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.CompositingStrategy
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.graphics.drawscope.DrawScope
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.graphics.drawscope.rotate
import androidx.compose.ui.graphics.drawscope.withTransform
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import kotlin.random.Random

/**
 * The parchment itself: fibres, grain, and a double rule frame, drawn behind the whole page for
 * manuscript palettes so the app reads as a bound book rather than a screen.
 */
@Composable
internal fun PaperPage(theme: AppTheme) {
  Box(
          Modifier.fillMaxSize().drawBehind {
            if (theme.playful) {
              drawPetalPage(theme)
            } else {
              val w = size.width
              val h = size.height
              val hair = 1.dp.toPx()
              val random = Random(11)
              drawRect(color = theme.canvas)

              // A true-black page must stay black on OLED screens, so the parchment grain and
              // vignette are omitted: any ink or muted overlay lights up the panel.
              if (theme.canvas != Color.Black) {
                // Fibres: barely visible hairs running through the pulp.
                repeat(90) {
                  val x = random.nextFloat() * w
                  val y = random.nextFloat() * h
                  val length = 40f + random.nextFloat() * 160f
                  drawLine(
                          color = theme.muted.copy(alpha = 0.05f),
                          start = Offset(x, y),
                          end = Offset(x + length, y + (random.nextFloat() - 0.5f) * 6f),
                          strokeWidth = 1f
                  )
                }

                // Grain: the specks the paper is actually made of.
                repeat(1500) {
                  drawCircle(
                          color = theme.ink.copy(alpha = 0.035f),
                          radius = 0.35f + random.nextFloat() * 0.8f,
                          center = Offset(random.nextFloat() * w, random.nextFloat() * h)
                  )
                }

                // A gentle vignette, so the edges sink away instead of stopping dead.
                drawRect(
                        brush =
                                Brush.radialGradient(
                                        colors =
                                                listOf(
                                                        Color.Transparent,
                                                        theme.ink.copy(alpha = 0.06f)
                                                ),
                                        center = Offset(w / 2f, h / 2f),
                                        radius = maxOf(w, h) * 0.78f
                                )
                )
              }

              // The rule frame. Every side fades out at its ends, so the margin dissolves
              // into the page instead of cutting it.
              fun frame(inset: Float, alpha: Float) {
                val soft =
                        listOf(
                                Color.Transparent,
                                theme.line.copy(alpha = alpha),
                                theme.line.copy(alpha = alpha),
                                Color.Transparent
                        )
                val horizontal = Brush.horizontalGradient(soft, startX = inset, endX = (w - inset))
                val vertical = Brush.verticalGradient(soft, startY = inset, endY = (h - inset))
                drawLine(
                        brush = horizontal,
                        start = Offset(inset, inset),
                        end = Offset(w - inset, inset),
                        strokeWidth = hair
                )
                drawLine(
                        brush = horizontal,
                        start = Offset(inset, h - inset),
                        end = Offset(w - inset, h - inset),
                        strokeWidth = hair
                )
                drawLine(
                        brush = vertical,
                        start = Offset(inset, inset),
                        end = Offset(inset, h - inset),
                        strokeWidth = hair
                )
                drawLine(
                        brush = vertical,
                        start = Offset(w - inset, inset),
                        end = Offset(w - inset, h - inset),
                        strokeWidth = hair
                )
              }
              frame(9.dp.toPx(), 0.45f)
              frame(9.dp.toPx() * 2.2f, 0.18f)
            }
          }
  )
}

/**
 * The playful page: a morning blush, drifting petals and a few blossoms, so Sakura reads as a
 * pressed-flower card rather than a flat colour fill.
 */
private fun DrawScope.drawPetalPage(theme: AppTheme) {
  val w = size.width
  val h = size.height
  val random = Random(19)
  val petalA = theme.accent.copy(alpha = 0.11f)
  val petalB = theme.accent.copy(alpha = 0.07f)

  drawRect(color = theme.canvas)
  // A true-black page stays black on OLED: skip the full-screen washes (blush and vignette)
  // while keeping the sparse petals, blossoms and card frame.
  if (theme.canvas != Color.Black) {
    drawRect(
            brush =
                    Brush.verticalGradient(
                            0f to theme.accent.copy(alpha = 0.10f),
                            0.35f to theme.surface.copy(alpha = 0.22f),
                            1f to Color.Transparent,
                            startY = 0f,
                            endY = h
                    )
    )
  }

  // A petal, built once and reused at many sizes and angles.
  val petal =
          Path().apply {
            moveTo(0f, -1f)
            cubicTo(0.95f, -0.5f, 0.62f, 0.55f, 0f, 1f)
            cubicTo(-0.62f, 0.55f, -0.95f, -0.5f, 0f, -1f)
            close()
          }
  repeat(24) { i ->
    val x = random.nextFloat() * w
    val y = random.nextFloat() * h
    val r = 2.5.dp.toPx() + random.nextFloat() * 5.dp.toPx()
    withTransform({
      translate(x, y)
      rotate(random.nextFloat() * 360f)
      scale(r, r, pivot = Offset.Zero)
    }) { drawPath(petal, color = if (i % 3 == 0) petalA else petalB) }
  }

  // A few little blossoms tucked into the corners.
  drawBlossom(theme, w * 0.12f, h * 0.18f, 10.dp.toPx())
  drawBlossom(theme, w * 0.90f, h * 0.30f, 7.dp.toPx())
  drawBlossom(theme, w * 0.82f, h * 0.86f, 9.dp.toPx())
  drawBlossom(theme, w * 0.16f, h * 0.74f, 5.dp.toPx())

  // Faint starlight between the petals.
  repeat(16) {
    val x = random.nextFloat() * w
    val y = random.nextFloat() * h
    val s = 1.dp.toPx() + random.nextFloat() * 1.2.dp.toPx()
    val spark = theme.accent.copy(alpha = 0.14f)
    drawLine(spark, Offset(x - s, y), Offset(x + s, y), strokeWidth = 1f)
    drawLine(spark, Offset(x, y - s), Offset(x, y + s), strokeWidth = 1f)
  }

  // Edges sink away instead of stopping dead.
  if (theme.canvas != Color.Black) {
    drawRect(
            brush =
                    Brush.radialGradient(
                            listOf(
                                    Color.Transparent,
                                    theme.ink.copy(alpha = if (theme.dark) 0.10f else 0.04f)
                            ),
                            center = Offset(w / 2f, h / 2f),
                            radius = maxOf(w, h) * 0.75f
                    )
    )
  }

  // A rounded rule, like the edge of a pressed-flower card.
  val inset = 9.dp.toPx()
  drawRoundRect(
          color = theme.line.copy(alpha = 0.35f),
          topLeft = Offset(inset, inset),
          size = Size(w - inset * 2f, h - inset * 2f),
          cornerRadius = CornerRadius(20.dp.toPx()),
          style = Stroke(width = 1.dp.toPx())
  )
}

private fun DrawScope.drawBlossom(theme: AppTheme, cx: Float, cy: Float, r: Float) {
  repeat(5) { i ->
    rotate(degrees = i * 72f, pivot = Offset(cx, cy)) {
      drawOval(
              color = theme.accent.copy(alpha = 0.08f),
              topLeft = Offset(cx - r * 0.28f, cy - r),
              size = Size(r * 0.56f, r)
      )
    }
  }
  drawCircle(color = theme.accent.copy(alpha = 0.16f), radius = r * 0.16f, center = Offset(cx, cy))
}

/**
 * Dissolves a scrolling column into the page where it meets the rules above and below it: the words
 * thin out and vanish into the parchment instead of being clipped by a hard line. Done with
 * `BlendMode.DstIn` on an offscreen layer, so it erases the text itself rather than washing a
 * rectangle of "paper" colour over it (which would show on top of the stains and grain).
 */

/**
 * Dissolves a scrolling column into the page where it meets the rules above and below it: the words
 * thin out and vanish into the parchment instead of being clipped by a hard line. Done with
 * `BlendMode.DstIn` on an offscreen layer, so it erases the text itself rather than washing a
 * rectangle of "paper" colour over it (which would show on top of the stains and grain).
 */
internal fun Modifier.fadeEdges(
        top: Dp = 22.dp,
        bottom: Dp = 22.dp,
        /**
         * How far past the edge the dissolve is anchored. The veil keeps the same strength at the
         * rule; it simply begins a little above the top edge and a little below the bottom one, so
         * the fade starts on the hairline instead of a few pixels inside it.
         */
        outset: Dp = 8.dp
): Modifier =
        this.graphicsLayer(compositingStrategy = CompositingStrategy.Offscreen).drawWithContent {
          drawContent()
          val h = size.height
          if (h <= 0f) return@drawWithContent
          val o = outset.toPx()
          val total = h + o * 2f
          // Same ramp as before, stretched by `o` at each end: fully transparent at the
          // outset boundary, fully opaque exactly on the rule.
          val topEnd = (top.toPx() + o) / total
          val botStart = (h - bottom.toPx() + o) / total
          drawRect(
                  brush =
                          Brush.verticalGradient(
                                  0f to Color.Transparent,
                                  topEnd.coerceIn(0.01f, 0.5f) to Color.Black,
                                  botStart.coerceIn(0.5f, 0.99f) to Color.Black,
                                  1f to Color.Transparent,
                                  startY = -o,
                                  endY = h + o
                          ),
                  topLeft = Offset(0f, -o),
                  size = Size(size.width, total),
                  blendMode = BlendMode.DstIn
          )
        }

/**
 * A hairline that dissolves at its ends. Drawn with `drawBehind` rather than
 * `Modifier.background(Brush)` because the latter silently painted nothing on a 1dp strip.
 */

/**
 * A hairline that dissolves at its ends. Drawn with `drawBehind` rather than
 * `Modifier.background(Brush)` because the latter silently painted nothing on a 1dp strip.
 */
@Composable
internal fun FadingRule(
        theme: AppTheme,
        modifier: Modifier = Modifier,
        fadeIn: Boolean = true,
        alpha: Float = 0.9f
) {
  Box(
          modifier.height(1.dp).drawBehind {
            val line = theme.line.copy(alpha = alpha)
            // A slow, even dissolve across the whole rule - no plateau, no sudden wipe. The
            // line is at full strength only at the very tip nearest the fleuron and thins
            // away gradually to nothing, so the fade reads as ink running out, not as a
            // chunk of the rule being deleted.
            val stops =
                    if (fadeIn)
                            arrayOf(
                                    0f to line.copy(alpha = 0f),
                                    0.24f to line.copy(alpha = alpha * 0.18f),
                                    0.58f to line.copy(alpha = alpha * 0.55f),
                                    0.84f to line.copy(alpha = alpha * 0.88f),
                                    1f to line
                            )
                    else
                            arrayOf(
                                    0f to line,
                                    0.16f to line.copy(alpha = alpha * 0.88f),
                                    0.42f to line.copy(alpha = alpha * 0.55f),
                                    0.76f to line.copy(alpha = alpha * 0.18f),
                                    1f to line.copy(alpha = 0f)
                            )
            drawRect(brush = Brush.horizontalGradient(*stops, startX = 0f, endX = size.width))
          }
  )
}

/** Rules that fade out at their ends, with a printer's fleuron where they meet. */

/** Rules that fade out at their ends, with a printer's fleuron where they meet. */
@Composable
internal fun OrnamentRule(theme: AppTheme, modifier: Modifier = Modifier) {
  Row(
          modifier.fillMaxWidth().padding(horizontal = 16.dp),
          verticalAlignment = Alignment.CenterVertically
  ) {
    FadingRule(theme, Modifier.weight(1f), fadeIn = true)
    Text(
            "\u2766",
            color = theme.accent.copy(alpha = 0.65f),
            fontSize = 11.sp,
            modifier = Modifier.padding(horizontal = 10.dp)
    )
    FadingRule(theme, Modifier.weight(1f), fadeIn = false)
  }
}

/** The playful sibling of [OrnamentRule]: a soft rule closed by a little blossom. */
@Composable
internal fun BlossomRule(theme: AppTheme, modifier: Modifier = Modifier) {
  Row(
          modifier.fillMaxWidth().padding(horizontal = 20.dp),
          verticalAlignment = Alignment.CenterVertically
  ) {
    FadingRule(theme, Modifier.weight(1f), fadeIn = true, alpha = 0.55f)
    Text(
            "\u00b7  \u2740  \u00b7",
            color = theme.accent.copy(alpha = 0.8f),
            fontFamily = theme.playfulFamily,
            fontSize = 12.sp,
            modifier = Modifier.padding(horizontal = 8.dp)
    )
    FadingRule(theme, Modifier.weight(1f), fadeIn = false, alpha = 0.55f)
  }
}

/** A petal-strewn divider between messages, for the playful palettes. */
@Composable
internal fun PetalFleuron(theme: AppTheme) {
  Text(
          "\u2740   \u2727   \u2740",
          color = theme.accent.copy(alpha = 0.5f),
          fontFamily = theme.playfulFamily,
          fontSize = 12.sp,
          textAlign = TextAlign.Center,
          modifier = Modifier.fillMaxWidth().padding(top = 6.dp)
  )
}

/** A soft speaker label: a blossom for the reply, starlight for the reader. */
@Composable
internal fun PlayfulLabel(
        label: String,
        theme: AppTheme,
        isUser: Boolean,
        modifier: Modifier = Modifier
) {
  Row(modifier, verticalAlignment = Alignment.CenterVertically) {
    if (!isUser) {
      Text("\u2740", color = theme.accent.copy(alpha = 0.8f), fontSize = 10.sp)
      Spacer(Modifier.width(6.dp))
    }
    Text(
            label,
            color = if (isUser) theme.muted else theme.accent,
            fontFamily = theme.playfulFamily,
            fontSize = 11.sp,
            fontWeight = if (isUser) FontWeight.Normal else FontWeight.SemiBold
    )
    if (isUser) {
      Spacer(Modifier.width(6.dp))
      Text("\u2727", color = theme.accent.copy(alpha = 0.55f), fontSize = 10.sp)
    }
  }
}

/** A rubricated speaker label: small capitals trailed by a hairline, like a manuscript heading. */

/** A rubricated speaker label: small capitals trailed by a hairline, like a manuscript heading. */
@Composable
internal fun RubricLabel(label: String, theme: AppTheme) {
  Row(Modifier.fillMaxWidth().padding(top = 2.dp), verticalAlignment = Alignment.CenterVertically) {
    Text(
            label.uppercase(),
            color = theme.accent.copy(alpha = 0.9f),
            fontFamily = theme.displayFamily,
            fontSize = 11.sp,
            fontWeight = FontWeight.Normal,
            letterSpacing = 1.sp
    )
    Spacer(Modifier.width(8.dp))
    FadingRule(theme, Modifier.weight(1f), fadeIn = false, alpha = 0.7f)
  }
}

/** Divider between turns: a centred floral heart, as between chapters in an old book. */

/** Divider between turns: a centred floral heart, as between chapters in an old book. */
@Composable
internal fun Fleuron(theme: AppTheme) {
  Text(
          "\u2042",
          color = theme.accent.copy(alpha = 0.5f),
          fontSize = 13.sp,
          textAlign = TextAlign.Center,
          modifier = Modifier.fillMaxWidth().padding(top = 6.dp)
  )
}

/** Raises the first letter of a reply into a drop cap. */

/** Raises the first letter of a reply into a drop cap. */
internal fun withDropCap(text: AnnotatedString, theme: AppTheme): AnnotatedString {
  val start = text.text.indexOfFirst { it.isLetterOrDigit() }
  if (start < 0) return text
  return buildAnnotatedString {
    append(text)
    addStyle(
            SpanStyle(fontSize = 21.sp, fontWeight = FontWeight.Medium, color = theme.ink),
            start,
            start + 1
    )
  }
}

/**
 * The one wide action at the foot of a settings page. On parchment it is a ruled slip with a
 * wax-red word, not a Material filled pill; the sans themes keep the familiar filled button.
 */

/**
 * The one wide action at the foot of a settings page. On parchment it is a ruled slip with a
 * wax-red word, not a Material filled pill; the sans themes keep the familiar filled button.
 */
@Composable
internal fun SealButton(
        label: String,
        theme: AppTheme,
        modifier: Modifier = Modifier,
        enabled: Boolean = true,
        onClick: () -> Unit
) {
  if (!theme.manuscript) {
    Button(
            onClick = onClick,
            enabled = enabled,
            modifier = modifier,
            shape = RoundedCornerShape(14.dp),
            colors =
                    ButtonDefaults.buttonColors(
                            containerColor = theme.accent,
                            contentColor = theme.accentInk
                    )
    ) { Text(label) }
    return
  }
  val ink = if (enabled) theme.accent else theme.muted.copy(alpha = 0.45f)
  Box(
          modifier.clip(RoundedCornerShape(2.dp))
                  .border(1.dp, ink.copy(alpha = 0.6f), RoundedCornerShape(2.dp))
                  .background(theme.accent.copy(alpha = 0.07f))
                  .clickable(enabled = enabled) { onClick() }
                  .padding(vertical = 14.dp),
          contentAlignment = Alignment.Center
  ) {
    Text(
            label.uppercase(),
            color = ink,
            fontSize = 12.sp,
            fontWeight = FontWeight.SemiBold,
            letterSpacing = 2.4.sp
    )
  }
}

/**
 * A header action for the manuscript themes: small caps in the accent colour, letter-spaced, with a
 * hairline rule underneath instead of a Material icon button. Disabled actions fade rather than
 * grey out to a chip.
 */

/**
 * A header action for the manuscript themes: small caps in the accent colour, letter-spaced, with a
 * hairline rule underneath instead of a Material icon button. Disabled actions fade rather than
 * grey out to a chip.
 */
@Composable
internal fun ManuscriptButton(
        label: String,
        theme: AppTheme,
        enabled: Boolean,
        onClick: () -> Unit
) {
  val ink = if (enabled) theme.accent else theme.muted.copy(alpha = 0.45f)
  Column(
          Modifier.clip(RoundedCornerShape(2.dp))
                  .clickable(enabled = enabled) { onClick() }
                  .padding(horizontal = 8.dp, vertical = 6.dp),
          horizontalAlignment = Alignment.CenterHorizontally
  ) {
    Text(
            label.uppercase(),
            color = ink,
            fontSize = 10.sp,
            fontWeight = FontWeight.SemiBold,
            letterSpacing = 1.6.sp
    )
    Spacer(Modifier.height(3.dp))
    Box(
            Modifier.width(if (label.length > 6) 46.dp else 26.dp)
                    .height(1.dp)
                    .background(ink.copy(alpha = 0.5f))
    )
  }
}

/**
 * The marginal number every message carries, in the same place on the page. A message that has been
 * compacted reads as a cross-reference to the fold that swallowed it: `3 folded 4` means "message
 * 3, now part of compact 4". It is set in tiny italics so it reads as a scribe's note, not a badge.
 */
