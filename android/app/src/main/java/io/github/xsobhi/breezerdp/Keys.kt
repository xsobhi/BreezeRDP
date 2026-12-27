package io.github.xsobhi.breezerdp

import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.setValue

/** Scancodes, sticky modifiers and what typed text changed. No Android classes. */
object Scan {
    const val ESC = 0x01
    const val BACKSPACE = 0x0E
    const val TAB = 0x0F
    const val ENTER = 0x1C
    const val CTRL = 0x1D
    const val SHIFT = 0x2A
    const val ALT = 0x38
    const val WIN = 0xE05B
    const val DEL = 0xE053

    /** The first page of the key row; Ctrl, Alt, Shift and Win come after the first two. */
    val KEYS: List<Pair<String, Int>> = listOf(
        "Esc" to ESC, "Tab" to TAB, "←" to 0xE04B, "↑" to 0xE048, "↓" to 0xE050, "→" to 0xE04D,
        "⌫" to BACKSPACE, "Del" to DEL, "↵" to ENTER,
        "Home" to 0xE047, "End" to 0xE04F, "PgUp" to 0xE049, "PgDn" to 0xE051, "Ins" to 0xE052,
    )

    /** These go on while they are held. */
    val REPEATED = setOf(BACKSPACE, DEL, 0xE04B, 0xE048, 0xE050, 0xE04D, 0xE049, 0xE051)

    /** The second page, after [COMBOS]. */
    val FUNCTIONS: List<Pair<String, Int>> =
        (1..10).map { "F$it" to 0x3A + it } + listOf("F11" to 0x57, "F12" to 0x58, "Print" to 0xE037)

    /** Keys pressed in order and released in reverse. */
    val COMBOS: List<Pair<String, List<Int>>> = listOf(
        "Ctrl+Alt+Del" to listOf(CTRL, ALT, DEL),
        "Alt+Tab" to listOf(ALT, TAB),
        "Alt+F4" to listOf(ALT, 0x3E),
        "Ctrl+C" to listOf(CTRL, 0x2E),
        "Ctrl+V" to listOf(CTRL, 0x2F),
        "Ctrl+X" to listOf(CTRL, 0x2D),
        "Ctrl+Z" to listOf(CTRL, 0x2C),
        "Ctrl+A" to listOf(CTRL, 0x1E),
        "Ctrl+Shift+V" to listOf(CTRL, SHIFT, 0x2F),
        "Win" to listOf(WIN),
        "Win+D" to listOf(WIN, 0x20),
        "Displays" to listOf(CTRL, ALT, SHIFT, 0x20),
    )
}

/**
 * Tap: for the next key or click. Double tap: locked. They are pressed on the
 * computer only around that key or click, so nothing stays held there.
 */
class Sticky(private val key: (Int, Boolean) -> Unit) {
    enum class State { OFF, ONCE, LOCKED }

    private val states = linkedMapOf(Scan.CTRL to State.OFF, Scan.ALT to State.OFF, Scan.SHIFT to State.OFF, Scan.WIN to State.OFF)
    private var tapped = -1000L
    private var last = 0
    private var held = listOf<Int>()
    /** Changes with every state: reading it, a screen follows them. */
    var version by mutableIntStateOf(0)
        private set

    fun state(code: Int) = states[code] ?: State.OFF
    val active get() = states.values.any { it != State.OFF }

    fun tap(code: Int, time: Long) {
        states[code] = when (state(code)) {
            State.OFF -> State.ONCE
            State.ONCE -> if (last == code && time - tapped < 400) State.LOCKED else State.OFF
            State.LOCKED -> State.OFF
        }
        tapped = time; last = code
        version++
    }

    fun begin() {
        if (held.isNotEmpty()) return
        held = states.filterValues { it != State.OFF }.keys.toList()
        held.forEach { key(it, true) }
    }

    fun end() {
        if (held.isEmpty()) return
        held.asReversed().forEach { key(it, false) }
        held = emptyList()
        states.keys.forEach { if (states[it] == State.ONCE) states[it] = State.OFF }
        version++
    }

    fun press(code: Int) {
        begin()
        key(code, true); key(code, false)
        end()
    }
}

/** What to do remotely so that [before] there becomes [after]. */
data class Edit(val backspaces: Int, val insert: String)

fun textEdit(before: String, after: String): Edit {
    var same = before.commonPrefixWith(after).length
    // Never split a surrogate pair.
    if (same > 0 && before[same - 1].isHighSurrogate()) same--
    return Edit(before.codePointCount(same, before.length), after.substring(same))
}
