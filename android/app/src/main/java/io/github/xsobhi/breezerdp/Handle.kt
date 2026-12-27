package io.github.xsobhi.breezerdp

import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.detectDragGestures
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.shape.AbsoluteRoundedCornerShape
import androidx.compose.foundation.systemGestureExclusion
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.layout.Layout
import androidx.compose.ui.platform.LocalViewConfiguration
import androidx.compose.ui.platform.ViewConfiguration
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.Constraints
import androidx.compose.ui.unit.DpSize
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.delay

/** The size of the space the handle moves in, known once it is laid out. */
private class Space(var width: Float = 0f, var height: Float = 0f)

/** The handle on its edge, and beside it the pill or, once, a hint. Nothing else is there, and nothing else is touched. */
@Composable
fun Handle(controls: Controls, desk: Desk, modifier: Modifier = Modifier) {
    // Compose widens small targets into what is around them: here that is the desktop.
    val own = LocalViewConfiguration.current
    val exact = remember(own) { object : ViewConfiguration by own { override val minimumTouchTargetSize = DpSize.Zero } }
    val space = remember { Space() }
    CompositionLocalProvider(LocalViewConfiguration provides exact) {
        Layout({
            Grip(controls, space)
            Box { Pill(controls, desk, controls.dock.at) }
            Box { if (controls.hint && !controls.open) Hint(controls::known) }
        }, modifier) { parts, limits ->
            val width = limits.maxWidth
            val height = limits.maxHeight
            space.width = width.toFloat(); space.height = height.toFloat()
            val gap = 6.dp.roundToPx()
            val grip = parts[0].measure(Constraints())
            val room = Constraints(maxWidth = width - 2 * gap, maxHeight = height)
            val beside = parts.drop(1).map { it.measure(room) }
            layout(width, height) {
                val (edge, at) = controls.dock
                val x = if (edge.side) (if (edge == Edge.LEFT) 0 else width - grip.width) else (at * (width - grip.width)).toInt()
                val y = if (edge.side) (at * (height - grip.height)).toInt() else (if (edge == Edge.TOP) 0 else height - grip.height)
                // Not placeRelative: the edges are the screen's own, in every language.
                grip.place(x, y)
                beside.forEach { part ->
                    fun along(start: Int, length: Int, size: Int, whole: Int) =
                        (start + (length - size) / 2).coerceIn(gap, (whole - size - gap).coerceAtLeast(gap))
                    when (edge) {
                        Edge.TOP -> part.place(along(x, grip.width, part.width, width), grip.height + gap)
                        Edge.BOTTOM -> part.place(along(x, grip.width, part.width, width), y - gap - part.height)
                        Edge.LEFT -> part.place(grip.width + gap, along(y, grip.height, part.height, height))
                        Edge.RIGHT -> part.place(x - gap - part.width, along(y, grip.height, part.height, height))
                    }
                }
            }
        }
    }
}

@Composable
private fun Grip(controls: Controls, space: Space) {
    val edge = controls.dock.edge
    val words = stringResource(if (controls.open) R.string.close_controls else R.string.open_controls)
    val round = 14.dp
    Surface(
        Modifier.size(if (edge.side) DpSize(28.dp, 48.dp) else DpSize(48.dp, 28.dp)).systemGestureExclusion()
            .clickable(role = Role.Button) { controls.unfold(!controls.open) }
            .pointerInput(Unit) {
                var x = 0f
                var y = 0f
                detectDragGestures(
                    onDragStart = { controls.dock.let { (edge, at) ->
                        x = when (edge) { Edge.LEFT -> 0f; Edge.RIGHT -> space.width; else -> at * space.width }
                        y = when (edge) { Edge.TOP -> 0f; Edge.BOTTOM -> space.height; else -> at * space.height }
                    } },
                    onDragEnd = controls::keep,
                ) { change, by ->
                    change.consume()
                    x += by.x; y += by.y
                    controls.move(Dock.near(x, y, space.width, space.height))
                }
            }
            .semantics { contentDescription = words },
        // Grown out of the edge: round only where it faces the desktop.
        shape = AbsoluteRoundedCornerShape(
            topLeft = if (edge == Edge.TOP || edge == Edge.LEFT) 0.dp else round, topRight = if (edge == Edge.TOP || edge == Edge.RIGHT) 0.dp else round,
            bottomRight = if (edge == Edge.BOTTOM || edge == Edge.RIGHT) 0.dp else round, bottomLeft = if (edge == Edge.BOTTOM || edge == Edge.LEFT) 0.dp else round,
        ),
        color = Ink.copy(alpha = if (controls.open) 0.94f else 0.5f), contentColor = Color.White, border = edgeLine,
    ) {
        Box(contentAlignment = Alignment.Center) {
            Icon(icon(if (controls.open) R.drawable.ic_close else R.drawable.ic_breeze), null, Modifier.size(if (controls.open) 18.dp else 22.dp))
        }
    }
}

@Composable
private fun Hint(seen: () -> Unit) {
    LaunchedEffect(Unit) { delay(12_000); seen() }
    Surface(seen, shape = MaterialTheme.shapes.medium, color = Brand, contentColor = Color.White) {
        Text(
            stringResource(R.string.hint), Modifier.widthIn(max = 260.dp).padding(horizontal = 16.dp, vertical = 12.dp),
            style = MaterialTheme.typography.labelLarge,
        )
    }
}
