package io.github.xsobhi.breezerdp

import android.graphics.Bitmap
import android.os.Handler
import android.os.Looper
import android.os.ParcelFileDescriptor

/**
 * One connection of the core. Used from the main thread; only the thread that
 * waits for events runs beside it, and it ends before the handle is freed.
 */
class Session(computer: Computer, password: String, trusted: String, private val listener: Listener) {
    interface Listener {
        /** A desktop of this size is there: everything is to be copied. */
        fun size(width: Int, height: Int)
        /** Some of it changed: [dirty] tells what. */
        fun changed()
        /** The pointer looks different: see [Native.cursor]. */
        fun pointer(look: IntArray?)
        fun reconnecting(attempt: Int)
        fun copied(text: String)
        fun files(list: List<Pair<String, Long?>>)
        fun saving(percent: Int)
        fun saved(whole: Boolean)
        /** The end: another certificate than the trusted one. Nothing was sent to it. */
        fun untrusted()
        fun closed(why: String)
    }

    private val main = Handler(Looper.getMainLooper())
    private var handle = computer.run { Native.open(host, port, account, domain, password, profile, trusted) }

    init {
        val waiting = handle
        Thread {
            while (true) {
                val event = Native.event(waiting, 1000) ?: continue
                main.post { take(event) }
                if (event.startsWith("closed") || event == "untrusted") break
            }
        }.start()
    }

    private fun take(event: String) {
        if (handle == 0L) return
        val (word, rest) = event.substringBefore(' ') to event.substringAfter(' ', "")
        when (word) {
            "size" -> {
                val (w, h) = rest.split(' ').map(String::toInt)
                listener.size(w, h)
            }
            "changed" -> listener.changed()
            "cursor" -> listener.pointer(Native.cursor(handle))
            "reconnecting" -> listener.reconnecting(rest.toInt())
            "clipboard" -> Native.takeClipboard(handle).let { if (it.isNotEmpty()) listener.copied(it) }
            "files" -> listener.files(Native.remoteFiles(handle).toList().chunked(2) { it[0] to it[1].toLongOrNull() })
            "saving" -> listener.saving(rest.toInt())
            "saved" -> listener.saved(rest == "1")
            "closed", "untrusted" -> {
                Native.free(handle)
                handle = 0
                if (word == "closed") listener.closed(rest) else listener.untrusted()
            }
        }
    }

    /** Takes what changed since the last call: read once a frame, it joins all changes between. */
    fun dirty() = if (handle == 0L) null else Native.dirty(handle)

    fun copy(tile: Bitmap, x: Int, y: Int, l: Int, t: Int, r: Int, b: Int) {
        if (handle != 0L) Native.copy(handle, tile, x, y, l, t, r, b)
    }

    fun line() = if (handle == 0L) null else Native.line(handle)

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

    /** While nobody looks, the computer sends no picture. */
    fun visible(yes: Boolean) {
        if (handle != 0L) Native.visible(handle, yes)
    }

    fun reconnect() {
        if (handle != 0L) Native.reconnect(handle)
    }

    fun close() {
        if (handle != 0L) Native.close(handle)
    }
}
