package io.github.xsobhi.breezerdp

import android.content.Context
import android.content.Intent
import android.net.Uri
import android.text.format.Formatter
import android.widget.Toast
import androidx.activity.ComponentActivity
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue

/** Files both ways, between the session, the phone and the screen. */
class Transfers(private val activity: ComponentActivity, private val controls: () -> Controls, private val session: () -> Session?) {
    /** Called before files are offered: the phone's clipboard must not take their place. */
    var sending: () -> Unit = {}
    /** What the computer copied, with sizes to read. */
    var offered by mutableStateOf(emptyList<Pair<String, String?>>())
        private set
    private val saver by lazy {
        Saver(activity, { i, file -> session()?.save(i, file) ?: false.also { file.close() } }, { controls().saving = it }, ::savedAll)
    }

    private class Open : ActivityResultContracts.OpenMultipleDocuments() {
        override fun createIntent(context: Context, input: Array<String>) = super.createIntent(context, input).addCategory(Intent.CATEGORY_OPENABLE)
    }

    private val picker = activity.registerForActivityResult(Open(), ::picked)

    /** The button: what the computer copied, else straight to the phone's files. */
    fun show() {
        if (offered.isEmpty()) pick() else controls().files = true
    }

    fun pick() {
        runCatching { picker.launch(arrayOf("*/*")) }
    }

    fun save() = saver.start(offered.map { it.first })

    private fun picked(uris: List<Uri>) {
        if (uris.isEmpty()) return
        Thread {
            val files = activity.openFiles(uris)
            activity.runOnUiThread { if (files.isEmpty()) toast(activity.getString(R.string.send_nothing)) else send(files) }
        }.start()
    }

    fun send(files: List<Picked>) {
        sending()
        if (session()?.send(files) == true) toast(activity.getString(R.string.offered)) else files.forEach { it.file.close() }
    }

    /** The computer copied files: says so, and is in nobody's way. */
    fun arrived(list: List<Pair<String, Long?>>) {
        offered = list.map { (name, size) -> name to size?.let { Formatter.formatShortFileSize(activity, it) } }
        if (saver.busy || list.isEmpty()) return
        val first = list[0].first.substringAfterLast('/')
        val words = if (list.size == 1) activity.getString(R.string.copied_one, first)
        else activity.getString(R.string.copied_more, first, list.size - 1)
        controls().notice = Notice(words) { controls().files = true }
    }

    fun percent(value: Int) = saver.percent(value)
    fun result(whole: Boolean) = saver.result(whole)

    fun stop() {
        saver.stop()
        session()?.stopSaving()
    }

    private fun savedAll(saved: Int, of: Int) =
        toast(if (saved == 0) activity.getString(R.string.save_failed) else activity.getString(R.string.saved_files, saved, of))

    private fun toast(words: String) = Toast.makeText(activity, words, Toast.LENGTH_LONG).show()
}
