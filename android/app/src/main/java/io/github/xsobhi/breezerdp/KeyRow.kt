package io.github.xsobhi.breezerdp

import android.view.HapticFeedbackConstants
import androidx.annotation.DrawableRes
import androidx.compose.foundation.background
import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.foundation.gestures.awaitFirstDown
import androidx.compose.foundation.gestures.waitForUpOrCancellation
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.rememberScrollState
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.rotate
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.platform.LocalLayoutDirection
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.onClick
import androidx.compose.ui.semantics.role
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.unit.LayoutDirection
import androidx.compose.ui.unit.dp

private const val STAYS = 120L
private const val HOLD = 300L
private const val REPEAT = 55L

private val modifiers = listOf("Ctrl" to Scan.CTRL, "Alt" to Scan.ALT, "Shift" to Scan.SHIFT, "Win" to Scan.WIN)

/** What a keyboard has and a phone's has not: one row to slide, with a second page. */
@Composable
fun KeyRow(controls: Controls, desk: Desk, state: (Int) -> Sticky.State, tap: (Int) -> Unit) = CompositionLocalProvider(
    // A keyboard is the same way round in every language, and so are its arrows.
    LocalLayoutDirection provides LayoutDirection.Ltr,
) {
    var second by rememberSaveable { mutableStateOf(false) }
    HorizontalDivider(color = MaterialTheme.colorScheme.outlineVariant)
    Row(Modifier.fillMaxWidth().padding(horizontal = 4.dp, vertical = 4.dp), verticalAlignment = Alignment.CenterVertically) {
        Key("Fn", stringResource(if (second) R.string.first_page else R.string.second_page), if (second) Sticky.State.LOCKED else Sticky.State.OFF) { second = !second }
        // Each page keeps its own place.
        val places = listOf(rememberScrollState(), rememberScrollState())
        Row(Modifier.weight(1f).horizontalScroll(places[if (second) 1 else 0]), verticalAlignment = Alignment.CenterVertically) {
            if (second) {
                Scan.COMBOS.forEach { (name, codes) -> Key(name) { desk.press(codes) } }
                Scan.FUNCTIONS.forEach { (name, code) -> Key(name) { desk.press(listOf(code)) } }
            } else Scan.KEYS.forEachIndexed { i, (name, code) ->
                // Esc and Tab first, then the modifiers, as on a keyboard's left side.
                if (i == 2) modifiers.forEach { (name, code) -> Key(name, state = state(code)) { tap(code) } }
                Key(name, spoken(code)?.let { stringResource(it) } ?: name, repeats = code in Scan.REPEATED, icon = drawn(code), turn = turn(code)) { desk.press(listOf(code)) }
            }
        }
        Key(
            "", stringResource(if (controls.keyboard) R.string.hide_keyboard else R.string.show_keyboard),
            icon = if (controls.keyboard) R.drawable.ic_keyboard_hide else R.drawable.ic_keyboard,
        ) { desk.showKeyboard(!controls.keyboard) }
    }
}

private fun spoken(code: Int) = when (code) {
    0xE04B -> R.string.left; 0xE048 -> R.string.up; 0xE050 -> R.string.down; 0xE04D -> R.string.right
    Scan.BACKSPACE -> R.string.backspace; Scan.ENTER -> R.string.enter
    else -> null
}

private fun drawn(code: Int) = when (code) {
    0xE04B, 0xE048, 0xE050, 0xE04D -> R.drawable.ic_back
    Scan.BACKSPACE -> R.drawable.ic_backspace
    Scan.ENTER -> R.drawable.ic_enter
    else -> null
}

// One arrow for all four.
private fun turn(code: Int) = when (code) { 0xE048 -> 90f; 0xE04D -> 180f; 0xE050 -> 270f; else -> 0f }

/** Once: tinted, with a dot. Locked: filled, with a line. */
@Composable
private fun Key(
    name: String, words: String = name, state: Sticky.State = Sticky.State.OFF, repeats: Boolean = false, @DrawableRes icon: Int? = null, turn: Float = 0f,
    press: () -> Unit,
) {
    val view = LocalView.current
    val colors = MaterialTheme.colorScheme
    val act by rememberUpdatedState {
        view.performHapticFeedback(HapticFeedbackConstants.KEYBOARD_TAP)
        press()
    }
    var down by remember { mutableStateOf(false) }
    val held = when (state) {
        Sticky.State.OFF -> null
        Sticky.State.ONCE -> stringResource(R.string.once)
        Sticky.State.LOCKED -> stringResource(R.string.locked)
    }
    val front = when (state) {
        Sticky.State.OFF -> colors.onSurface
        Sticky.State.ONCE -> colors.onPrimaryContainer
        Sticky.State.LOCKED -> Color.White
    }
    // The finger's place is 48 dp and more; what is seen of the key is a little less.
    Box(
        Modifier.heightIn(min = 48.dp).widthIn(min = 48.dp).pointerInput(repeats) {
            awaitEachGesture {
                awaitFirstDown()
                down = true
                try {
                    // Nothing goes out before the finger is up or stays: it may be sliding the row.
                    val up = if (repeats) withTimeoutOrNull(STAYS) { waitForUpOrCancellation() != null } else waitForUpOrCancellation() != null
                    if (up != false) act()
                    var pause = HOLD
                    if (up == null) while (withTimeoutOrNull(pause) { waitForUpOrCancellation(); true } == null) {
                        act()
                        pause = REPEAT
                    }
                } finally { down = false }
            }
        }.semantics(mergeDescendants = true) {
            contentDescription = words
            role = Role.Button
            held?.let { stateDescription = it }
            onClick { act(); true }
        }.padding(2.dp).clip(MaterialTheme.shapes.small).background(
            when {
                state == Sticky.State.LOCKED -> Brand
                state == Sticky.State.ONCE -> colors.primaryContainer
                down -> colors.outlineVariant
                else -> colors.surfaceContainerHigh
            },
        ).padding(horizontal = 11.dp, vertical = 10.dp),
        Alignment.Center,
    ) {
        if (icon != null) Icon(icon(icon), null, Modifier.size(22.dp).rotate(turn), front)
        else Text(name, color = front, maxLines = 1, style = MaterialTheme.typography.labelLarge)
        if (state != Sticky.State.OFF && name != "Fn") Box(
            Modifier.align(Alignment.BottomCenter).offset(y = 6.dp).size(if (state == Sticky.State.LOCKED) 16.dp else 4.dp, 3.dp)
                .clip(MaterialTheme.shapes.small).background(front),
        )
    }
}
