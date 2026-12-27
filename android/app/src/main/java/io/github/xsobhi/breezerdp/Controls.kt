package io.github.xsobhi.breezerdp

import android.content.SharedPreferences
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue

/** The edges of the screen, whichever way its language runs. */
enum class Edge { TOP, RIGHT, BOTTOM, LEFT;

    val side get() = this == LEFT || this == RIGHT
}

/** Where the handle sits: [at] runs from 0 to 1 along the [edge]. */
data class Dock(val edge: Edge = Edge.TOP, val at: Float = 0.5f) {
    companion object {
        /** The place on the nearest edge of a [width] x [height] screen. */
        fun near(x: Float, y: Float, width: Float, height: Float): Dock {
            val edge = listOf(Edge.TOP to y, Edge.BOTTOM to height - y, Edge.LEFT to x, Edge.RIGHT to width - x).minBy { it.second }.first
            return Dock(edge, (if (edge.side) y / height else x / width).coerceIn(0f, 1f))
        }
    }
}

/** A few words over the desktop, gone after a moment. [act]: what a tap on them does. */
class Notice(val words: String, val act: (() -> Unit)? = null)

/** What floats over the desktop. With nothing open, that is the handle alone. */
class Controls(private val kept: SharedPreferences) {
    /** The pill with the buttons. */
    var open by mutableStateOf(false)
        private set
    /** The phone's keyboard, which brings the key row. */
    var keyboard by mutableStateOf(false)
    /** The key row without it. */
    var keys by mutableStateOf(false)
    var more by mutableStateOf(false)
    var files by mutableStateOf(false)
    /** Each use starts the pill's time again. */
    var uses by mutableIntStateOf(0)
        private set
    var notice by mutableStateOf<Notice?>(null)
    /** A file on its way to the phone. */
    var saving by mutableStateOf<String?>(null)
    var fitted by mutableStateOf(true)
    /** Until the pill was opened once on this phone. */
    var hint by mutableStateOf(!kept.getBoolean("known", false))
        private set
    var dock by mutableStateOf(Dock(Edge.entries[kept.getInt("edge", 0)], kept.getFloat("at", 0.5f)))
        private set

    /** The pill goes away by itself, but not from under his hands. */
    val folds get() = open && !keyboard && !more && !files

    fun unfold(show: Boolean) {
        open = show
        if (show) known()
    }

    fun used() { uses++ }

    fun known() {
        if (!hint) return
        hint = false
        kept.edit().putBoolean("known", true).apply()
    }

    fun close() {
        open = false; keyboard = false; keys = false; more = false; files = false; notice = null
    }

    fun move(to: Dock) { dock = to }

    fun keep() = kept.edit().putInt("edge", dock.edge.ordinal).putFloat("at", dock.at).apply()
}
