package io.github.xsobhi.breezerdp

import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.expandVertically
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.shrinkVertically
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.displayCutout
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.ime
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.layout.windowInsetsBottomHeight
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.snapshotFlow
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.layout.onSizeChanged
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.delay

/**
 * What lies over the picture, which is a view of its own below this one: where
 * nothing is drawn here, fingers and mouse go straight to it.
 * [visible] hears how much of its height is left above keys and keyboard.
 */
@Composable
fun SessionScreen(stage: Stage, controls: Controls, desk: Desk, keys: @Composable () -> Unit, stop: () -> Unit, visible: (Int) -> Unit) {
    KeyboardGone(controls)
    Column(Modifier.fillMaxSize()) {
        Box(Modifier.weight(1f).fillMaxWidth().windowInsetsPadding(WindowInsets.displayCutout).onSizeChanged { visible(it.height) }) {
            Dim(stage is Stage.Reconnecting)
            Notices(stage, controls, stop, Modifier.align(Alignment.BottomCenter))
            Handle(controls, desk, Modifier.fillMaxSize())
        }
        AnimatedVisibility(
            controls.keyboard || controls.keys, enter = fadeIn(quick()) + expandVertically(quick()), exit = fadeOut(quick()) + shrinkVertically(quick()),
        ) { Surface(color = MaterialTheme.colorScheme.surfaceContainer) { Column { keys() } } }
        // Follows the phone's keyboard frame by frame, without composing anew.
        Spacer(Modifier.windowInsetsBottomHeight(WindowInsets.ime))
    }
}

/** The last picture stays while the line is away, and shows that it is old. */
@Composable
private fun Dim(on: Boolean) = AnimatedVisibility(on, enter = fadeIn(quick()), exit = fadeOut(quick())) {
    Spacer(Modifier.fillMaxSize().background(Color.Black.copy(alpha = 0.55f)))
}

/** The keyboard closed with the phone's own button or gesture. */
@Composable
private fun KeyboardGone(controls: Controls) {
    val ime = WindowInsets.ime
    val density = LocalDensity.current
    LaunchedEffect(ime, density) {
        var shown = false
        snapshotFlow { ime.getBottom(density) > 0 }.collect {
            if (shown && !it) controls.keyboard = false
            shown = it
        }
    }
}

@Composable
private fun Notices(stage: Stage, controls: Controls, stop: () -> Unit, modifier: Modifier) = Column(
    modifier.padding(12.dp), Arrangement.spacedBy(8.dp), Alignment.CenterHorizontally,
) {
    controls.notice?.let {
        LaunchedEffect(it) {
            delay(if (it.act == null) 3000 else 8000)
            controls.notice = null
        }
        Bubble(it.words, it.act?.let { act -> { controls.notice = null; act() } })
    }
    controls.saving?.let { Bubble(it, stop, live = false) }
    if (stage is Stage.Reconnecting) Bubble(stringResource(R.string.reconnecting, stage.attempt), null, blowing = true)
}

@Composable
private fun Bubble(words: String, act: (() -> Unit)?, blowing: Boolean = false, live: Boolean = true) {
    val shape = RoundedCornerShape(24.dp)
    val color = Ink.copy(alpha = 0.94f)
    val content = @Composable {
        Row(
            Modifier.heightIn(min = if (act == null) 40.dp else 48.dp).widthIn(max = 420.dp).padding(horizontal = 18.dp, vertical = 8.dp)
                .semantics { if (live) liveRegion = LiveRegionMode.Polite },
            Arrangement.spacedBy(12.dp), Alignment.CenterVertically,
        ) {
            if (blowing) Breeze(Color.White, Modifier.size(28.dp, 18.dp), blowing = true)
            Text(words, style = MaterialTheme.typography.labelLarge)
        }
    }
    if (act == null) Surface(shape = shape, color = color, contentColor = Color.White, border = edgeLine, content = content)
    else Surface(act, shape = shape, color = color, contentColor = Color.White, border = edgeLine, content = content)
}
