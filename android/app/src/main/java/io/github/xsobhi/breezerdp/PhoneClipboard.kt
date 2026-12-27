package io.github.xsobhi.breezerdp

import android.app.Activity
import android.content.ClipData
import android.content.ClipboardManager

/**
 * Text both ways. The computer gets the phone's clipboard only while this
 * screen has the focus. Nothing is logged.
 */
class PhoneClipboard(private val activity: Activity, private val send: (String) -> Unit) :
    ClipboardManager.OnPrimaryClipChangedListener {
    private val manager = activity.getSystemService(ClipboardManager::class.java)
    private var seen = 0L

    fun start() = manager.addPrimaryClipChangedListener(this)
    fun stop() = manager.removePrimaryClipChangedListener(this)

    override fun onPrimaryClipChanged() = offer()

    fun offer() {
        if (!activity.hasWindowFocus()) return
        // Reading tells the person every time, so only what is new is read.
        val changed = manager.primaryClipDescription?.timestamp ?: return
        if (changed == seen) return
        seen = changed
        val item = manager.primaryClip?.takeIf { it.itemCount > 0 }?.getItemAt(0) ?: return
        item.text?.let { if (it.length <= LIMIT) send(it.toString()) }
    }

    /** What is on the phone's clipboard now must not replace what was just sent. */
    fun skip() {
        seen = manager.primaryClipDescription?.timestamp ?: seen
    }

    /** To be typed on the computer. */
    fun text(): String? {
        val clip = manager.primaryClip?.takeIf { it.itemCount > 0 } ?: return null
        return clip.getItemAt(0).coerceToText(activity).toString().take(10_000)
    }

    fun put(text: String) {
        // Too large for Android's clipboard throws: then nothing is copied.
        runCatching { manager.setPrimaryClip(ClipData.newPlainText("BreezeRDP", text)) }
    }

    private companion object {
        const val LIMIT = 500_000
    }
}
