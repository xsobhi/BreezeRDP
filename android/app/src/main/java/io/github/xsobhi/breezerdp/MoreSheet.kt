package io.github.xsobhi.breezerdp

import androidx.annotation.DrawableRes
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.widthIn
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.produceState
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.res.stringArrayResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.delay

val SCALES = listOf(100, 125, 150, 175, 200)

/** What is not needed every minute. */
@Composable
fun MoreSheet(computer: Computer, desk: Desk, close: () -> Unit) = Sheet(immersive = true, close) { leave ->
    Title(computer.title)
    Line(desk)
    Row(Modifier.padding(top = 20.dp).fillMaxWidth(), Arrangement.spacedBy(10.dp)) {
        SideButton(stringResource(R.string.paste), Modifier.weight(1f), icon = R.drawable.ic_paste) { leave { close(); desk.paste() } }
        SideButton(stringResource(R.string.files), Modifier.weight(1f), icon = R.drawable.ic_files) { leave { close(); desk.files() } }
    }
    // Applied at once: the desktop behind the sheet shows it.
    Label(stringResource(R.string.size_title))
    val sizes = stringArrayResource(R.array.sizes)
    Choice(sizes.take(2), computer.size) { desk.resize(it, computer.scale) }
    Choice(sizes.drop(2), computer.size - 2, Modifier.padding(top = 8.dp)) { desk.resize(it + 2, computer.scale) }
    Label(stringResource(R.string.scale))
    Choice(SCALES.map(Int::toString), SCALES.indexOf(computer.scale)) { desk.resize(computer.size, SCALES[it]) }
    HorizontalDivider(Modifier.padding(top = 24.dp, bottom = 8.dp), color = MaterialTheme.colorScheme.outlineVariant)
    Action(R.drawable.ic_disconnect, stringResource(R.string.disconnect), MaterialTheme.colorScheme.error) { leave { close(); desk.disconnect() } }
}

@Composable
private fun Action(@DrawableRes icon: Int, words: String, color: Color, act: () -> Unit) = Row(
    Modifier.fillMaxWidth().clip(MaterialTheme.shapes.medium).clickable(role = Role.Button, onClick = act).heightIn(min = 56.dp),
    Arrangement.Center, Alignment.CenterVertically,
) {
    Icon(icon(icon), null, Modifier.padding(end = 12.dp), color)
    Text(words, color = color, style = MaterialTheme.typography.labelLarge)
}

/** How the line does, once a second while somebody looks. */
@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun Line(desk: Desk) {
    val line by produceState(desk.line()) {
        while (true) { delay(1000); value = desk.line() }
    }
    val now = line ?: return
    FlowRow(Modifier.fillMaxWidth().padding(top = 12.dp), Arrangement.spacedBy(14.dp), Arrangement.spacedBy(10.dp)) {
        Reading(stringResource(R.string.round_trip), if (now[0] < 0) "–" else stringResource(R.string.ms, now[0]))
        Reading(
            stringResource(R.string.speed),
            if (now[1] < 1000) stringResource(R.string.kbits, now[1]) else stringResource(R.string.mbits, now[1] / 1000f),
        )
        Reading(stringResource(R.string.way), if (now[2] == 1) "UDP" else "TCP")
        Reading(stringResource(R.string.video), when (now[3]) { 1 -> "H.264"; 2 -> "HEVC"; 3 -> "AV1"; else -> stringResource(R.string.off) })
    }
}

@Composable
private fun Reading(name: String, value: String) = Column(Modifier.widthIn(min = 44.dp)) {
    Text(value, maxLines = 1, style = MaterialTheme.typography.titleMedium)
    Text(name, color = MaterialTheme.colorScheme.onSurfaceVariant, style = MaterialTheme.typography.labelSmall)
}

/** What the computer copied, and the way to send it something. */
@Composable
fun FilesSheet(offered: List<Pair<String, String?>>, close: () -> Unit, save: () -> Unit, send: () -> Unit) = Sheet(immersive = true, close) { leave ->
    Title(stringResource(R.string.files_there, offered.size))
    Column(Modifier.padding(vertical = 12.dp)) {
        offered.take(8).forEach { (name, size) ->
            Row(Modifier.fillMaxWidth().padding(vertical = 6.dp), Arrangement.spacedBy(16.dp)) {
                Text(name, Modifier.weight(1f), maxLines = 2, overflow = TextOverflow.Ellipsis, style = MaterialTheme.typography.bodyLarge)
                if (size != null) Text(size, color = MaterialTheme.colorScheme.onSurfaceVariant, style = MaterialTheme.typography.bodyMedium)
            }
        }
        if (offered.size > 8) Text("…")
    }
    MainButton(stringResource(R.string.save_downloads), Modifier.fillMaxWidth()) { leave { close(); save() } }
    QuietButton(stringResource(R.string.send_files), Modifier.fillMaxWidth()) { leave { close(); send() } }
}
