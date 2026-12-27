package io.github.xsobhi.breezerdp

import androidx.compose.animation.core.LinearEasing
import androidx.compose.animation.core.animateFloat
import androidx.compose.animation.core.infiniteRepeatable
import androidx.compose.animation.core.rememberInfiniteTransition
import androidx.compose.animation.core.tween
import androidx.compose.foundation.layout.Spacer
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.drawWithCache
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Rect
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.graphics.PathMeasure
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.graphics.StrokeJoin
import androidx.compose.ui.graphics.drawscope.Stroke

private const val WIDE = 162f
private const val HIGH = 106f

// The three lines of packaging/icon.svg, from its corner (41, 53).
private fun wind(unit: Float) = listOf(
    Path().apply {
        moveTo(7 * unit, 51 * unit)
        lineTo(109 * unit, 51 * unit)
        arcTo(Rect(Offset(109 * unit, 29 * unit), 22 * unit), 90f, -270f, false)
    },
    Path().apply { moveTo(7 * unit, 75 * unit); lineTo(155 * unit, 75 * unit) },
    Path().apply { moveTo(35 * unit, 99 * unit); lineTo(123 * unit, 99 * unit) },
)

/**
 * The wind of the icon. [blowing] it passes through again and again: this app's
 * way to say "wait". Without animations on the phone it stands still.
 */
@Composable
fun Breeze(color: Color, modifier: Modifier = Modifier, blowing: Boolean = false) {
    val time = if (blowing) {
        rememberInfiniteTransition(label = "wind").animateFloat(
            0f, 1f, infiniteRepeatable(tween(1700, easing = LinearEasing)), label = "wind",
        )
    } else null
    Spacer(
        modifier.drawWithCache {
            val unit = minOf(size.width / WIDE, size.height / HIGH)
            val lines = wind(unit)
            val pen = Stroke(14 * unit, cap = StrokeCap.Round, join = StrokeJoin.Round)
            val measures = lines.map { PathMeasure().apply { setPath(it, false) } }
            val part = Path()
            onDrawBehind {
                // 1 is where "remove animations" leaves it.
                val now = time?.value ?: 1f
                if (now == 1f) return@onDrawBehind lines.forEach { drawPath(it, color, style = pen) }
                measures.forEachIndexed { i, line ->
                    drawPath(lines[i], color.copy(alpha = color.alpha * 0.16f), style = pen)
                    // Each line starts a little after the one above; in and out within one round.
                    val t = ((now + 1f - i * 0.12f) % 1f) * 1.6f
                    val head = ease(t.coerceIn(0f, 1f))
                    val tail = ease((t - 0.6f).coerceIn(0f, 1f))
                    if (head > tail) {
                        part.rewind()
                        line.getSegment(tail * line.length, head * line.length, part, true)
                        drawPath(part, color, style = pen)
                    }
                }
            }
        },
    )
}

private fun ease(t: Float) = t * t * (3 - 2 * t)
