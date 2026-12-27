package io.github.xsobhi.breezerdp

import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawingPadding
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.res.stringArrayResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardCapitalization
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.unit.dp

/** The address is all it takes; the rest can wait. */
@Composable
fun EditScreen(draft: Draft, close: () -> Unit, save: () -> Unit) = Column(
    Modifier.fillMaxSize().safeDrawingPadding(), horizontalAlignment = Alignment.CenterHorizontally,
) {
    val address = remember { FocusRequester() }
    if (draft.new) LaunchedEffect(Unit) { address.requestFocus() }
    fun finish() {
        if (draft.finish()) save() else if (draft.noAddress) address.requestFocus()
    }
    val next = KeyboardOptions(autoCorrectEnabled = false, imeAction = ImeAction.Next)

    Row(Modifier.fillMaxWidth().padding(8.dp), verticalAlignment = Alignment.CenterVertically) {
        IconButton(close) { Icon(icon(R.drawable.ic_back), stringResource(R.string.back)) }
        Title(stringResource(if (draft.new) R.string.add else R.string.edit_computer), Modifier.padding(start = 8.dp))
    }
    Column(Modifier.weight(1f).widthIn(max = 560.dp).verticalScroll(rememberScrollState()).padding(horizontal = 20.dp)) {
        Spacer(Modifier.height(8.dp))
        Field(
            draft.address, { draft.address = it }, stringResource(R.string.address), Modifier.focusRequester(address),
            wrong = if (draft.noAddress && draft.address.isBlank()) stringResource(R.string.need_address) else null,
            help = stringResource(R.string.address_help), options = next.copy(keyboardType = KeyboardType.Uri),
        )
        Spacer(Modifier.height(14.dp))
        Field(
            draft.name, { draft.name = it }, stringResource(R.string.name), plain = false,
            options = next.copy(capitalization = KeyboardCapitalization.Words),
        )
        Spacer(Modifier.height(14.dp))
        Field(
            draft.user, { draft.user = it }, stringResource(R.string.user), help = stringResource(R.string.domain_help),
            options = next.copy(keyboardType = KeyboardType.Email, imeAction = ImeAction.Done), actions = KeyboardActions(onDone = { finish() }),
        )
        Label(stringResource(R.string.profile))
        Choice(stringArrayResource(R.array.profiles).toList(), draft.line) { draft.line = it }
        Explained(stringArrayResource(R.array.profile_help)[draft.line])
        Label(stringResource(R.string.pointer))
        Choice(listOf(stringResource(R.string.touch), stringResource(R.string.trackpad)), if (draft.trackpad) 1 else 0) { draft.trackpad = it == 1 }
        Explained(stringResource(if (draft.trackpad) R.string.trackpad_help else R.string.touch_help))
        More(draft)
        Spacer(Modifier.height(16.dp))
    }
    MainButton(stringResource(R.string.save), Modifier.widthIn(max = 560.dp).fillMaxWidth().padding(horizontal = 20.dp, vertical = 12.dp), click = ::finish)
}

@Composable
private fun Explained(text: String) =
    Text(text, Modifier.padding(top = 8.dp), MaterialTheme.colorScheme.onSurfaceVariant, style = MaterialTheme.typography.bodyMedium)

@Composable
private fun More(draft: Draft) {
    var asked by rememberSaveable { mutableStateOf(draft.port != "3389") }
    Fold(stringResource(R.string.more), asked || draft.noPort, Modifier.padding(top = 12.dp), { asked = !asked }) {
        Field(
            draft.port, { draft.port = it.filter(Char::isDigit).take(5) }, stringResource(R.string.port),
            wrong = if (draft.noPort && portNumber(draft.port) == null) stringResource(R.string.need_port) else null,
            options = KeyboardOptions(keyboardType = KeyboardType.Number, imeAction = ImeAction.Done),
        )
    }
}
