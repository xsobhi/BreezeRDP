package io.github.xsobhi.breezerdp

import android.view.InputDevice
import android.view.KeyEvent

/** A physical keyboard: the key's place, the computer applies its own layout. */
object HardKeys {
    val scancode: Map<Int, Int> = buildMap {
        fun row(first: Int, vararg keys: Int) = keys.forEachIndexed { i, key -> put(key, first + i) }
        row(
            0x02, KeyEvent.KEYCODE_1, KeyEvent.KEYCODE_2, KeyEvent.KEYCODE_3, KeyEvent.KEYCODE_4,
            KeyEvent.KEYCODE_5, KeyEvent.KEYCODE_6, KeyEvent.KEYCODE_7, KeyEvent.KEYCODE_8,
            KeyEvent.KEYCODE_9, KeyEvent.KEYCODE_0, KeyEvent.KEYCODE_MINUS, KeyEvent.KEYCODE_EQUALS,
            KeyEvent.KEYCODE_DEL, KeyEvent.KEYCODE_TAB, KeyEvent.KEYCODE_Q, KeyEvent.KEYCODE_W,
            KeyEvent.KEYCODE_E, KeyEvent.KEYCODE_R, KeyEvent.KEYCODE_T, KeyEvent.KEYCODE_Y,
            KeyEvent.KEYCODE_U, KeyEvent.KEYCODE_I, KeyEvent.KEYCODE_O, KeyEvent.KEYCODE_P,
            KeyEvent.KEYCODE_LEFT_BRACKET, KeyEvent.KEYCODE_RIGHT_BRACKET, KeyEvent.KEYCODE_ENTER,
            KeyEvent.KEYCODE_CTRL_LEFT, KeyEvent.KEYCODE_A, KeyEvent.KEYCODE_S, KeyEvent.KEYCODE_D,
            KeyEvent.KEYCODE_F, KeyEvent.KEYCODE_G, KeyEvent.KEYCODE_H, KeyEvent.KEYCODE_J,
            KeyEvent.KEYCODE_K, KeyEvent.KEYCODE_L, KeyEvent.KEYCODE_SEMICOLON,
            KeyEvent.KEYCODE_APOSTROPHE, KeyEvent.KEYCODE_GRAVE, KeyEvent.KEYCODE_SHIFT_LEFT,
            KeyEvent.KEYCODE_BACKSLASH, KeyEvent.KEYCODE_Z, KeyEvent.KEYCODE_X, KeyEvent.KEYCODE_C,
            KeyEvent.KEYCODE_V, KeyEvent.KEYCODE_B, KeyEvent.KEYCODE_N, KeyEvent.KEYCODE_M,
            KeyEvent.KEYCODE_COMMA, KeyEvent.KEYCODE_PERIOD, KeyEvent.KEYCODE_SLASH,
            KeyEvent.KEYCODE_SHIFT_RIGHT,
        )
        row(0x38, KeyEvent.KEYCODE_ALT_LEFT, KeyEvent.KEYCODE_SPACE, KeyEvent.KEYCODE_CAPS_LOCK)
        row(
            0x3B, KeyEvent.KEYCODE_F1, KeyEvent.KEYCODE_F2, KeyEvent.KEYCODE_F3, KeyEvent.KEYCODE_F4,
            KeyEvent.KEYCODE_F5, KeyEvent.KEYCODE_F6, KeyEvent.KEYCODE_F7, KeyEvent.KEYCODE_F8,
            KeyEvent.KEYCODE_F9, KeyEvent.KEYCODE_F10,
        )
        put(KeyEvent.KEYCODE_F11, 0x57); put(KeyEvent.KEYCODE_F12, 0x58)
        put(KeyEvent.KEYCODE_ESCAPE, Scan.ESC)
        put(KeyEvent.KEYCODE_CTRL_RIGHT, 0xE01D); put(KeyEvent.KEYCODE_ALT_RIGHT, 0xE038)
        put(KeyEvent.KEYCODE_META_LEFT, Scan.WIN); put(KeyEvent.KEYCODE_META_RIGHT, 0xE05C)
        put(KeyEvent.KEYCODE_DPAD_UP, 0xE048); put(KeyEvent.KEYCODE_DPAD_DOWN, 0xE050)
        put(KeyEvent.KEYCODE_DPAD_LEFT, 0xE04B); put(KeyEvent.KEYCODE_DPAD_RIGHT, 0xE04D)
        put(KeyEvent.KEYCODE_MOVE_HOME, 0xE047); put(KeyEvent.KEYCODE_MOVE_END, 0xE04F)
        put(KeyEvent.KEYCODE_PAGE_UP, 0xE049); put(KeyEvent.KEYCODE_PAGE_DOWN, 0xE051)
        put(KeyEvent.KEYCODE_INSERT, 0xE052); put(KeyEvent.KEYCODE_FORWARD_DEL, Scan.DEL)
        put(KeyEvent.KEYCODE_SYSRQ, 0xE037); put(KeyEvent.KEYCODE_MENU, 0xE05D)
        put(KeyEvent.KEYCODE_NUMPAD_ENTER, 0xE01C)
    }

    /** True when the event was for the computer. */
    fun handle(event: KeyEvent, sticky: Sticky, key: (Int, Boolean) -> Unit): Boolean {
        // A mouse's right button also arrives as Back on many phones.
        if (event.keyCode == KeyEvent.KEYCODE_BACK && event.isFromSource(InputDevice.SOURCE_MOUSE)) return true
        val code = scancode[event.keyCode] ?: return false
        val down = event.action == KeyEvent.ACTION_DOWN
        if (down) sticky.begin()
        key(code, down)
        if (!down) sticky.end()
        return true
    }
}
