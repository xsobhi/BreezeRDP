package io.github.xsobhi.breezerdp

import android.graphics.Bitmap
import android.os.ParcelFileDescriptor
import org.robolectric.annotation.Implementation
import org.robolectric.annotation.Implements
import org.robolectric.shadows.ShadowParcelFileDescriptor

/** The core, pretended: the screens run without the Rust library. */
@Implements(Native::class)
class FakeNative {
    companion object {
        val sent = mutableListOf<String>()
        @Volatile var events = ArrayDeque<String>()
        @Volatile var current = 0L
        /** A certificate is trusted already. */
        @Volatile var known = true
        /** What [Native.probe] finds. */
        @Volatile var question: Array<String>? = null
        @Volatile var dirty: IntArray? = null
        @Volatile var cursor: IntArray? = null
        @Volatile var line = intArrayOf(24, 3400, 1, 1)

        fun reset() {
            sent.clear()
            current++ // before the events: threads of earlier tests must not take them
            events = ArrayDeque(listOf("size 1600 900", "changed"))
            known = true
            question = null
            dirty = null
            cursor = null
        }

        fun say(vararg event: String) = synchronized(sent) { events.addAll(event) }

        val first = arrayOf(
            "7", "Do you trust this computer?", "", "pc.example:3389", "pc.example", "pc.example", "2026-01-01 – 2027-01-01",
            "ab12 cd34 ef56 7890 ab12 cd34 ef56 7890\nab12 cd34 ef56 7890 ab12 cd34 ef56 7890", "",
            "First connection. Nobody has vouched for this certificate, which is normal for your own computers. If you can, compare the fingerprint with the one shown on that computer. Your password has not been sent.",
        )
        val changed = first.copyOf().also {
            it[1] = "Warning: the certificate has changed"
            it[2] = "1"
            it[8] = "0f12 cd34 ef56 7890 ab12 cd34 ef56 7890\nab12 cd34 ef56 7890 ab12 cd34 ef56 7890"
            it[9] = "This computer showed a different certificate last time. That happens after a reinstall or a renewed certificate, but also when somebody sits in between to catch your password. Trust it only if you know why it changed. Your password has not been sent."
        }
    }

    @Implementation fun known(host: String, port: Int, trusted: String) = known
    @Implementation fun probe(host: String, port: Int, trusted: String): Array<String>? = question.also { sent += "probe" }
    @Implementation fun answer(question: Long, yes: Boolean, trusted: String) { sent += "answer $yes" }
    @Implementation fun open(host: String, port: Int, user: String, domain: String, password: String, profile: Int, trusted: String): Long {
        sent += "open $user $password"
        return ++current
    }

    @Implementation fun event(handle: Long, waitMs: Int): String? {
        // The threads of earlier tests end, and take nothing from this one.
        if (handle != current) return "closed "
        synchronized(sent) { events.removeFirstOrNull() }?.let { return it }
        Thread.sleep(20)
        return null
    }

    @Implementation fun dirty(handle: Long): IntArray? = dirty.also { sent += "dirty"; dirty = null }
    @Implementation fun copy(handle: Long, tile: Bitmap, x: Int, y: Int, l: Int, t: Int, r: Int, b: Int): Boolean {
        sent += "copy $l $t $r $b"
        Picture.copy(tile, x, y)
        return true
    }

    @Implementation fun cursor(handle: Long): IntArray? = cursor
    @Implementation fun line(handle: Long): IntArray? = line
    @Implementation fun input(handle: Long, kind: Int, a: Int, b: Int) { sent += "$kind $a $b" }
    @Implementation fun type(handle: Long, typed: String, keys: Boolean) { sent += "type $typed $keys" }
    @Implementation fun resize(handle: Long, width: Int, height: Int, scale: Int) { sent += "resize $width $height $scale" }
    @Implementation fun visible(handle: Long, yes: Boolean) { sent += "visible $yes" }
    @Implementation fun reconnect(handle: Long) {}
    @Implementation fun setClipboard(handle: Long, copied: String) {}
    @Implementation fun takeClipboard(handle: Long) = ""
    @Implementation fun sendFiles(handle: Long, names: Array<String>, fds: IntArray): Boolean {
        sent += "send ${names.joinToString()}"
        return true
    }
    @Implementation fun remoteFiles(handle: Long) = arrayOf("report.pdf", "1200", "photo.jpg", "")
    @Implementation fun saveFile(handle: Long, index: Int, fd: Int): Boolean { sent += "save $index"; return false }
    @Implementation fun stopSaving(handle: Long) {}
    @Implementation fun close(handle: Long) { sent += "close" }
    @Implementation fun free(handle: Long) {}
}

// The real detachFd needs internals that the desktop's Java does not have.
@Implements(ParcelFileDescriptor::class)
class FakeDescriptor : ShadowParcelFileDescriptor() {
    @Implementation fun detachFd() = 7
}
