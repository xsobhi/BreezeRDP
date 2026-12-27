package io.github.xsobhi.breezerdp

import android.graphics.Bitmap

/** The Rust core (src/android.rs). A handle is freed once, by [free] or [answer]. */
object Native {
    init {
        System.loadLibrary("breezecore")
    }

    external fun probe(host: String, port: Int, trusted: String): Array<String>?
    external fun answer(question: Long, yes: Boolean, trusted: String)
    external fun open(host: String, port: Int, user: String, domain: String, password: String, profile: Int, trusted: String): Long
    external fun event(handle: Long, waitMs: Int): String?
    external fun draw(handle: Long, bitmap: Bitmap, whole: Boolean): Boolean
    external fun input(handle: Long, kind: Int, a: Int, b: Int)
    external fun type(handle: Long, typed: String, keys: Boolean)
    external fun resize(handle: Long, width: Int, height: Int, scale: Int)
    external fun reconnect(handle: Long)
    external fun setClipboard(handle: Long, copied: String)
    external fun takeClipboard(handle: Long): String
    external fun sendFiles(handle: Long, names: Array<String>, fds: IntArray): Boolean
    external fun remoteFiles(handle: Long): Array<String>
    external fun saveFile(handle: Long, index: Int, fd: Int): Boolean
    external fun stopSaving(handle: Long)
    external fun close(handle: Long)
    external fun free(handle: Long)
}
