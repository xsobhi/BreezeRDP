package io.github.xsobhi.breezerdp

import android.graphics.Bitmap

/** The Rust core (src/android.rs). A handle is freed once, by [free] or [answer]. */
object Native {
    init {
        System.loadLibrary("breezecore")
    }

    /** A certificate of this computer is already trusted. Uses no network. */
    external fun known(host: String, port: Int, trusted: String): Boolean
    external fun probe(host: String, port: Int, trusted: String): Array<String>?
    external fun answer(question: Long, yes: Boolean, trusted: String)
    external fun open(host: String, port: Int, user: String, domain: String, password: String, profile: Int, trusted: String): Long
    external fun event(handle: Long, waitMs: Int): String?
    /** [left, top, right, bottom] of all that changed since the last call; null: nothing. */
    external fun dirty(handle: Long): IntArray?
    /** Copies [l, t, r, b) of the desktop into a tile whose top left corner is the desktop's (x, y). */
    external fun copy(handle: Long, tile: Bitmap, x: Int, y: Int, l: Int, t: Int, r: Int, b: Int): Boolean
    /** [round trip in ms or -1, received kbit/s, 1 UDP or 0 TCP, video: 0 none, 1 H.264, 2 HEVC, 3 AV1]; null before the desktop is there. */
    external fun line(handle: Long): IntArray?
    /** Null: this phone's own arrow. Empty: hidden. Else width, height, the hot spot x and y, and the pixels as ARGB. */
    external fun cursor(handle: Long): IntArray?
    external fun input(handle: Long, kind: Int, a: Int, b: Int)
    external fun type(handle: Long, typed: String, keys: Boolean)
    external fun resize(handle: Long, width: Int, height: Int, scale: Int)
    /** Nobody sees the desktop: the computer need not send its picture. */
    external fun visible(handle: Long, yes: Boolean)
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
