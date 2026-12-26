package io.github.xsobhi.breezerdp

import android.graphics.Bitmap
import android.os.Handler
import android.os.Looper
import android.os.ParcelFileDescriptor

/**
 * One connection of the core. Used from the main thread; only the thread that
 * waits for events runs beside it, and it ends before the handle is freed.
 */
class Session(target: Target, trusted: String, private val listener: Listener) {
    interface Listener {
        fun picture(bitmap: Bitmap)
        fun changed()
        fun reconnecting(attempt: Int)
        fun copied(text: String)
        fun files(list: List<Pair<String, Long?>>)
        fun saving(percent: Int)
        fun saved(whole: Boolean)
        fun closed(why: String)
    }

    private val main = Handler(Looper.getMainLooper())
    private var handle = target.computer.run {
        Native.open(host, port, account, domain, target.password, profile, trusted)
    }
    private var bitmap: Bitmap? = null

    init {
        val waiting = handle
        Thread {
            while (true) {
                val event = Native.event(waiting, 1000) ?: continue
                main.post { take(event) }
                if (event.startsWith("closed")) break
            }
        }.start()
    }

    private fun take(event: String) {
        if (handle == 0L) return
        val (word, rest) = event.substringBefore(' ') to event.substringAfter(' ', "")
        when (word) {
            "size" -> {
                val (w, h) = rest.split(' ').map(String::toInt)
                val next = Bitmap.createBitmap(w, h, Bitmap.Config.ARGB_8888)
                Native.draw(handle, next, true)
                bitmap = next
                listener.picture(next)
            }
            "changed" -> bitmap?.let {
                if (Native.draw(handle, it, false)) listener.changed()
            }
            "reconnecting" -> listener.reconnecting(rest.toInt())
            "clipboard" -> Native.takeClipboard(handle).let { if (it.isNotEmpty()) listener.copied(it) }
            "files" -> listener.files(Native.remoteFiles(handle).toList().chunked(2) { it[0] to it[1].toLongOrNull() })
            "saving" -> listener.saving(rest.toInt())
            "saved" -> listener.saved(rest == "1")
            "closed" -> {
                Native.free(handle)
                handle = 0
                listener.closed(rest)
            }
        }
    }

    private fun input(kind: Int, a: Int, b: Int) {
        if (handle != 0L) Native.input(handle, kind, a, b)
    }

    fun move(x: Int, y: Int) = input(0, x, y)
    fun button(button: Int, down: Boolean) = input(1, button, if (down) 1 else 0)
    fun wheel(vertical: Boolean, units: Int) = input(2, if (vertical) 1 else 0, units)
    fun key(code: Int, down: Boolean) = input(3, code, if (down) 1 else 0)
    fun releaseAll() = input(4, 0, 0)

    fun type(text: String, keys: Boolean) {
        if (handle != 0L) Native.type(handle, text, keys)
    }

    fun resize(width: Int, height: Int, scale: Int) {
        if (handle != 0L) Native.resize(handle, width, height, scale)
    }

    fun clipboard(text: String) {
        if (handle != 0L) Native.setClipboard(handle, text)
    }

    /** The core takes the files over and closes them. */
    fun send(files: List<Picked>): Boolean {
        if (handle == 0L || files.isEmpty()) return false
        return Native.sendFiles(handle, files.map { it.name }.toTypedArray(), files.map { it.file.detachFd() }.toIntArray())
    }

    /** Takes [out] over too; the result comes as [Listener.saved]. */
    fun save(index: Int, out: ParcelFileDescriptor): Boolean {
        if (handle == 0L) return false.also { out.close() }
        return Native.saveFile(handle, index, out.detachFd())
    }

    fun stopSaving() {
        if (handle != 0L) Native.stopSaving(handle)
    }

    fun reconnect() {
        if (handle != 0L) Native.reconnect(handle)
    }

    fun close() {
        if (handle != 0L) Native.close(handle)
    }
}
