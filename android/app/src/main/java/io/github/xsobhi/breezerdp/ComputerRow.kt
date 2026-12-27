package io.github.xsobhi.breezerdp

import android.text.format.DateUtils
import androidx.annotation.DrawableRes
import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.background
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.LocalContentColor
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.text.style.TextDirection
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp

@Composable
private fun lastUsed(computer: Computer): String {
    val ago = System.currentTimeMillis() - computer.used
    return when {
        computer.used == 0L -> stringResource(R.string.never)
        ago < DateUtils.MINUTE_IN_MILLIS -> stringResource(R.string.just_now)
        else -> DateUtils.getRelativeTimeSpanString(computer.used, System.currentTimeMillis(), DateUtils.MINUTE_IN_MILLIS, DateUtils.FORMAT_ABBREV_MONTH).toString()
    }
}

/** Tap connects, a long press or the dots open the rest. */
@OptIn(ExperimentalFoundationApi::class)
@Composable
private fun Modifier.computer(menu: () -> Unit, connect: () -> Unit) = combinedClickable(
    onClickLabel = stringResource(R.string.connect), onLongClickLabel = stringResource(R.string.more_options), onLongClick = menu, onClick = connect,
)

@Composable
fun LastComputer(computer: Computer, actions: Actions, modifier: Modifier = Modifier) {
    var menu by remember { mutableStateOf(false) }
    CompositionLocalProvider(LocalContentColor provides Color.White) {
        Box(modifier.fillMaxWidth().clip(MaterialTheme.shapes.extraLarge).background(Brand).computer({ menu = true }) { actions.connect(computer) }) {
            // The icon's wind, blowing off the end of the panel.
            if (!low()) Breeze(Color.White.copy(alpha = 0.13f), Modifier.align(Alignment.BottomEnd).offset(x = 26.dp, y = 6.dp).size(190.dp, 124.dp))
            if (low()) Row(Modifier.padding(start = 22.dp, top = 12.dp, end = 6.dp, bottom = 12.dp), verticalAlignment = Alignment.CenterVertically) {
                Column(Modifier.weight(1f).padding(end = 16.dp)) {
                    Name(computer)
                    Faint(lastUsed(computer), Modifier.padding(top = 2.dp))
                }
                ConnectWord()
                Options(computer, actions, menu, Color.White) { menu = it }
            } else Column(Modifier.padding(start = 22.dp, top = 6.dp, end = 6.dp, bottom = 20.dp)) {
                Row(verticalAlignment = Alignment.CenterVertically) {
                    Faint(lastUsed(computer), Modifier.weight(1f))
                    Options(computer, actions, menu, Color.White) { menu = it }
                }
                Column(Modifier.padding(top = 18.dp, end = 16.dp, bottom = 20.dp)) { Name(computer) }
                ConnectWord()
            }
        }
    }
}

/** A phone on its side: what is below must stay in sight. */
@Composable
fun low() = LocalConfiguration.current.screenHeightDp < 480

@Composable
private fun Name(computer: Computer) {
    Text(computer.title, maxLines = 2, overflow = TextOverflow.Ellipsis, style = MaterialTheme.typography.headlineSmall)
    if (computer.name.isNotBlank()) Text(
        computer.address, Modifier.padding(top = 2.dp), Color.White.copy(alpha = 0.86f),
        maxLines = 1, overflow = TextOverflow.Ellipsis, style = MaterialTheme.typography.bodyLarge,
    )
}

@Composable
private fun Faint(text: String, modifier: Modifier) =
    Text(text, modifier, Color.White.copy(alpha = 0.86f), style = MaterialTheme.typography.labelMedium)

/** Looks like the button it is; the whole panel is pressed. */
@Composable
private fun ConnectWord() = Text(
    stringResource(R.string.connect),
    Modifier.background(Color.White, MaterialTheme.shapes.medium).padding(horizontal = 22.dp, vertical = 11.dp).clearAndSetSemantics {},
    Brand, style = MaterialTheme.typography.labelLarge,
)

@Composable
fun ComputerRow(computer: Computer, actions: Actions, modifier: Modifier = Modifier) {
    var menu by remember { mutableStateOf(false) }
    val colors = MaterialTheme.colorScheme
    Row(
        modifier.fillMaxWidth().clip(MaterialTheme.shapes.medium).computer({ menu = true }) { actions.connect(computer) }.heightIn(min = 72.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Box(Modifier.size(46.dp).background(colors.surfaceContainerHigh, MaterialTheme.shapes.medium), Alignment.Center) {
            val letter = computer.title.firstOrNull()?.takeIf(Char::isLetter)
            if (letter == null) Icon(icon(R.drawable.ic_screen), null, Modifier.size(22.dp), colors.primary)
            else Text(letter.uppercase(), Modifier.clearAndSetSemantics {}, colors.primary, style = MaterialTheme.typography.titleMedium)
        }
        Column(Modifier.weight(1f).padding(horizontal = 14.dp, vertical = 10.dp)) {
            Text(computer.title, maxLines = 2, overflow = TextOverflow.Ellipsis, style = MaterialTheme.typography.titleMedium)
            val used = lastUsed(computer).replace(' ', '\u00a0') // goes to the next line as one
            Text(
                if (computer.name.isBlank()) used else "${computer.address}  ·  $used", color = colors.onSurfaceVariant,
                maxLines = 2, overflow = TextOverflow.Ellipsis,
                style = MaterialTheme.typography.bodyMedium.copy(textDirection = TextDirection.Unspecified), // the address first, in every language
            )
        }
        Options(computer, actions, menu, colors.onSurfaceVariant) { menu = it }
    }
}

@Composable
private fun Options(computer: Computer, actions: Actions, open: Boolean, color: Color, show: (Boolean) -> Unit) = Box {
    IconButton({ show(true) }) { Icon(icon(R.drawable.ic_options), stringResource(R.string.options_for, computer.title), tint = color) }
    DropdownMenu(open, { show(false) }, shape = MaterialTheme.shapes.medium, containerColor = MaterialTheme.colorScheme.surfaceContainerLow) {
        @Composable
        fun entry(text: Int, @DrawableRes icon: Int, color: Color, act: (Computer) -> Unit) = DropdownMenuItem(
            { Text(stringResource(text), color = color, style = MaterialTheme.typography.bodyLarge) },
            { show(false); act(computer) }, leadingIcon = { Icon(icon(icon), null, tint = color) },
        )
        val plain = MaterialTheme.colorScheme.onSurface
        entry(R.string.edit, R.drawable.ic_edit, plain, actions.edit)
        entry(R.string.duplicate, R.drawable.ic_copy, plain, actions.copy)
        entry(R.string.delete, R.drawable.ic_delete, MaterialTheme.colorScheme.error, actions.delete)
    }
}
