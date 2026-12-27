package io.github.xsobhi.breezerdp

import android.app.Activity
import android.app.AlertDialog
import android.app.Application
import android.widget.ScrollView
import android.widget.TextView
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

/** Show the last failure once, to be photographed. */
fun Activity.showLastCrash() {
    val file = application.crashFile()
    if (!file.exists()) return
    val text = TextView(this).apply {
        this.text = file.readText().take(4000)
        setTextIsSelectable(true)
        textDirection = android.view.View.TEXT_DIRECTION_LTR
        setPadding(dp(20), dp(8), dp(20), dp(8))
    }
    file.delete()
    AlertDialog.Builder(this)
        .setTitle(R.string.crashed)
        .setView(ScrollView(this).apply { addView(text) })
        .setPositiveButton(R.string.close, null)
        .show()
}
