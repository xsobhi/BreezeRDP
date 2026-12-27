package io.github.xsobhi.breezerdp

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.material3.Icon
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
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.style.TextDirection
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.delay

/** The core's own words. Leaving the sheet in any way but the one button is a no. */
@Composable
fun CertificateSheet(question: Question, answer: (Boolean) -> Unit) = Sheet(immersive = false, { answer(false) }) { leave ->
    val colors = MaterialTheme.colorScheme
    // A tap meant for what was here a moment ago is not a yes.
    var ready by remember { mutableStateOf(false) }
    LaunchedEffect(Unit) { delay(800); ready = true }

    Row(verticalAlignment = Alignment.CenterVertically) {
        Icon(
            icon(if (question.warning) R.drawable.ic_warning else R.drawable.ic_shield), null, Modifier.padding(end = 12.dp).size(28.dp),
            if (question.warning) colors.error else colors.primary,
        )
        Title(question.title)
    }
    Text(question.address, Modifier.padding(top = 4.dp), colors.onSurfaceVariant, style = MaterialTheme.typography.bodyLarge)
    question.explanations.forEachIndexed { i, words ->
        if (question.warning && i == 0) Mistake(words, Modifier.padding(top = 16.dp))
        else Text(words, Modifier.padding(top = 14.dp), style = MaterialTheme.typography.bodyMedium)
    }
    Details(question)
    Column(Modifier.padding(top = 8.dp), Arrangement.spacedBy(8.dp)) {
        val wide = Modifier.fillMaxWidth()
        if (question.warning) {
            MainButton(stringResource(R.string.do_not_connect), wide) { leave { answer(false) } }
            SideButton(stringResource(R.string.trust), wide, ready, color = colors.error) { leave { answer(true) } }
        } else {
            MainButton(stringResource(R.string.trust), wide, ready) { leave { answer(true) } }
            QuietButton(stringResource(R.string.cancel), wide) { leave { answer(false) } }
        }
    }
}

@Composable
private fun Details(question: Question) {
    var open by rememberSaveable { mutableStateOf(false) }
    Fold(stringResource(R.string.details), open, Modifier.padding(top = 8.dp), { open = !open }) {
        Fact(stringResource(R.string.cert_name), question.name)
        Fact(stringResource(R.string.issued_by), question.issuer)
        Fact(stringResource(R.string.valid), question.valid)
        Fingerprint("SHA-256", question.fingerprint)
        if (question.before.isNotEmpty()) Fingerprint(stringResource(R.string.trusted_before), question.before)
    }
}

@Composable
private fun Fingerprint(name: String, value: String) {
    Text(name, Modifier.padding(top = 10.dp, bottom = 2.dp), MaterialTheme.colorScheme.onSurfaceVariant, style = MaterialTheme.typography.bodyMedium)
    Text(
        value, fontFamily = FontFamily.Monospace,
        style = MaterialTheme.typography.bodySmall.copy(textDirection = TextDirection.Ltr),
    )
}
