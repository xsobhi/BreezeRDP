package io.github.xsobhi.breezerdp

import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.selection.toggleable
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material3.Checkbox
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.input.PasswordVisualTransformation
import androidx.compose.ui.text.input.VisualTransformation
import androidx.compose.ui.unit.dp

/** User and password. [wrong] is what the computer said to the last try. */
@Composable
fun SignInSheet(
    computer: Computer, wrong: String?, kept: Boolean, close: () -> Unit, signIn: (user: String, password: String, keep: Boolean) -> Unit,
) = Sheet(immersive = false, close) { leave ->
    var user by remember { mutableStateOf(computer.user) }
    // Never in saved state: it must not outlive this sheet.
    var password by remember { mutableStateOf("") }
    var keep by remember { mutableStateOf(kept) }
    var shown by remember { mutableStateOf(false) }
    var missing by remember { mutableStateOf(false) }
    val here = remember { FocusRequester() }
    LaunchedEffect(Unit) { here.requestFocus() }
    fun go() {
        missing = user.isBlank() || password.isEmpty()
        if (!missing) leave { signIn(user.trim(), password, keep) }
    }

    Title(stringResource(R.string.sign_in_to, computer.title))
    if (computer.name.isNotBlank()) {
        Text(computer.address, color = MaterialTheme.colorScheme.onSurfaceVariant, style = MaterialTheme.typography.bodyMedium)
    }
    if (wrong != null) Mistake(wrong, Modifier.padding(top = 16.dp))
    Spacer(Modifier.height(16.dp))
    Field(
        user, { user = it }, stringResource(R.string.user_name),
        if (computer.user.isBlank()) Modifier.focusRequester(here) else Modifier,
        wrong = if (missing && user.isBlank()) stringResource(R.string.need_user) else null,
        help = stringResource(R.string.domain_help),
        options = KeyboardOptions(autoCorrectEnabled = false, keyboardType = KeyboardType.Email, imeAction = ImeAction.Next),
    )
    Spacer(Modifier.height(8.dp))
    Field(
        password, { password = it }, stringResource(R.string.password),
        if (computer.user.isBlank()) Modifier else Modifier.focusRequester(here),
        wrong = if (missing && password.isEmpty()) stringResource(R.string.need_password) else null,
        options = KeyboardOptions(autoCorrectEnabled = false, keyboardType = KeyboardType.Password, imeAction = ImeAction.Go),
        actions = KeyboardActions(onGo = { go() }),
        look = if (shown) VisualTransformation.None else PasswordVisualTransformation(),
    ) {
        IconButton({ shown = !shown }) {
            Icon(
                icon(if (shown) R.drawable.ic_hide else R.drawable.ic_show),
                stringResource(if (shown) R.string.hide_password else R.string.show_password),
            )
        }
    }
    Row(
        Modifier.padding(vertical = 8.dp).fillMaxWidth().clip(MaterialTheme.shapes.small)
            .toggleable(keep, role = Role.Checkbox) { keep = it }.heightIn(min = 56.dp).padding(vertical = 6.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Checkbox(keep, null, Modifier.padding(horizontal = 12.dp))
        Text(stringResource(R.string.keep_password), Modifier.weight(1f), style = MaterialTheme.typography.bodyLarge)
    }
    MainButton(stringResource(R.string.connect), Modifier.fillMaxWidth(), click = ::go)
}

/** What went wrong, where it can be put right. */
@Composable
fun Mistake(text: String, modifier: Modifier = Modifier) = Surface(
    modifier.fillMaxWidth().semantics { liveRegion = LiveRegionMode.Assertive }, MaterialTheme.shapes.medium,
    MaterialTheme.colorScheme.errorContainer, MaterialTheme.colorScheme.onErrorContainer,
) {
    Row(Modifier.padding(14.dp)) {
        Icon(icon(R.drawable.ic_error), null, Modifier.padding(end = 12.dp))
        Text(text, Modifier.padding(top = 2.dp), style = MaterialTheme.typography.bodyMedium)
    }
}
