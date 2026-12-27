package io.github.xsobhi.breezerdp

import android.app.Activity
import android.app.Application
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.style.TextDirection
import java.io.File

private fun Application.crashFile() = File(filesDir, "crash.txt")

/**
 * Where it failed, without exception messages: those could hold an address or
 * a user name. A library that did not load says only its own file name.
 */
fun crashText(error: Throwable): String = buildString {
    appendLine("BreezeRDP stopped.")
    var cause: Throwable? = error
    while (cause != null) {
        appendLine(cause.javaClass.name)
        if (cause is LinkageError) appendLine(cause.message)
        cause.stackTrace.take(12).forEach { appendLine("  at $it") }
        cause = cause.cause
    }
}

class App : Application() {
    override fun onCreate() {
        super.onCreate()
        val next = Thread.getDefaultUncaughtExceptionHandler()
        Thread.setDefaultUncaughtExceptionHandler { thread, error ->
            runCatching { crashFile().writeText(crashText(error)) }
            next?.uncaughtException(thread, error)
        }
    }
}

/** The last failure, once. */
fun Activity.takeCrash(): String? {
    val file = application.crashFile()
    if (!file.exists()) return null
    return file.readText().take(4000).also { file.delete() }
}

/** To be photographed. */
@Composable
fun CrashNote(text: String, close: () -> Unit) = AlertDialog(
    close, { TextButton(close) { Text(stringResource(R.string.close)) } }, title = { Text(stringResource(R.string.crashed)) },
    text = {
        SelectionContainer(Modifier.verticalScroll(rememberScrollState())) {
            Text(text, style = MaterialTheme.typography.bodySmall.copy(textDirection = TextDirection.Ltr))
        }
    },
)
