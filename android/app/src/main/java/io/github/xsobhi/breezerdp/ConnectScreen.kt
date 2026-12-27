package io.github.xsobhi.breezerdp

import androidx.compose.animation.AnimatedContent
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.togetherWith
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawingPadding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp

/** Everything before the desktop shows, and after it is gone: which computer, what happens, a way out. */
@Composable
fun ConnectScreen(computer: Computer, stage: Stage, again: () -> Unit, leave: () -> Unit) = Surface(
    Modifier.fillMaxSize(), color = MaterialTheme.colorScheme.background,
) {
    val ended = stage as? Stage.Ended
    Column(
        Modifier.fillMaxSize().safeDrawingPadding().padding(horizontal = 24.dp, vertical = 16.dp),
        horizontalAlignment = Alignment.CenterHorizontally,
    ) {
        Column(
            Modifier.weight(1f).widthIn(max = 480.dp).verticalScroll(rememberScrollState()),
            Arrangement.Center, Alignment.CenterHorizontally,
        ) {
            if (ended != null) {
                Icon(icon(R.drawable.ic_error), null, Modifier.size(40.dp), MaterialTheme.colorScheme.error)
            } else {
                Breeze(MaterialTheme.colorScheme.primary, Modifier.size(96.dp, 64.dp), blowing = stage == Stage.Looking || stage == Stage.Connecting)
            }
            Spacer(Modifier.height(28.dp))
            Text(
                computer.title, Modifier.semantics { heading() },
                style = MaterialTheme.typography.headlineSmall, textAlign = TextAlign.Center,
            )
            Spacer(Modifier.height(8.dp))
            val words = when (stage) {
                Stage.Looking -> stringResource(R.string.looking)
                Stage.Connecting -> stringResource(R.string.connecting)
                is Stage.Ended -> stage.why
                else -> computer.address
            }
            AnimatedContent(words, transitionSpec = { fadeIn(quick()) togetherWith fadeOut(quick()) }, label = "words") {
                Text(
                    it, Modifier.fillMaxWidth().semantics { liveRegion = LiveRegionMode.Polite }, textAlign = TextAlign.Center,
                    color = MaterialTheme.colorScheme.onSurfaceVariant, style = MaterialTheme.typography.bodyLarge,
                )
            }
        }
        val wide = Modifier.widthIn(max = 480.dp).fillMaxWidth()
        if (ended != null) {
            MainButton(stringResource(R.string.connect_again), wide, click = again)
            QuietButton(stringResource(R.string.close), wide, click = leave)
        } else {
            SideButton(stringResource(R.string.cancel), wide, click = leave)
        }
    }
}
