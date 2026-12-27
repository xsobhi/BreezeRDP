package io.github.xsobhi.breezerdp

import androidx.annotation.DrawableRes
import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.scaleIn
import androidx.compose.animation.scaleOut
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.selection.toggleable
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material3.Icon
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.TransformOrigin
import androidx.compose.ui.platform.LocalAccessibilityManager
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.delay

/** How long the pill waits for the next tap. */
const val FOLDS_AFTER = 4000L

val edgeLine = BorderStroke(1.dp, Color.White.copy(alpha = 0.16f))

/** What the buttons do. */
interface Desk {
    val trackpad: Boolean
    fun showKeyboard(show: Boolean)
    fun showKeys(show: Boolean)
    fun switchWay()
    fun zoom(closer: Boolean)
    fun press(codes: List<Int>)
    fun paste()
    fun files()
    fun resize(size: Int, scale: Int)
    fun line(): IntArray?
    fun disconnect()
}

/** The buttons, as wide as they are and no wider. Folds itself when it is not used. */
@Composable
fun Pill(controls: Controls, desk: Desk, near: Float) {
    val patience = LocalAccessibilityManager.current
        ?.calculateRecommendedTimeoutMillis(FOLDS_AFTER, containsIcons = true, containsControls = true) ?: FOLDS_AFTER
    if (controls.folds) LaunchedEffect(controls.uses, patience) {
        delay(patience)
        controls.unfold(false)
    }
    // It grows out of the handle.
    val edge = controls.dock.edge
    val from = TransformOrigin(
        when (edge) { Edge.LEFT -> 0f; Edge.RIGHT -> 1f; else -> near },
        when (edge) { Edge.TOP -> 0f; Edge.BOTTOM -> 1f; else -> 0.5f },
    )
    AnimatedVisibility(
        controls.open, enter = fadeIn(quick()) + scaleIn(quick(), 0.85f, from), exit = fadeOut(quick()) + scaleOut(quick(), 0.85f, from),
    ) {
        Surface(shape = CircleShape, color = Ink.copy(alpha = 0.94f), contentColor = Color.White, border = edgeLine) {
            Row(Modifier.padding(4.dp)) {
                @Composable
                fun item(@DrawableRes icon: Int?, words: Int, on: Boolean? = null, click: () -> Unit) = PillButton(icon, stringResource(words), on) {
                    controls.used()
                    click()
                }
                item(R.drawable.ic_keyboard, R.string.keyboard, controls.keyboard) { desk.showKeyboard(!controls.keyboard) }
                item(
                    if (desk.trackpad) R.drawable.ic_trackpad else R.drawable.ic_touch,
                    if (desk.trackpad) R.string.now_trackpad else R.string.now_touch,
                ) { desk.switchWay() }
                item(null, R.string.keys, controls.keys) { desk.showKeys(!controls.keys) }
                item(
                    if (controls.fitted) R.drawable.ic_closer else R.drawable.ic_fit,
                    if (controls.fitted) R.string.closer else R.string.fit,
                ) { desk.zoom(controls.fitted) }
                item(R.drawable.ic_more, R.string.more) { controls.more = true }
            }
        }
    }
}

/** [on]: null for a button that only acts. Without an icon it is named after the key it brings. */
@Composable
private fun PillButton(@DrawableRes icon: Int?, words: String, on: Boolean?, click: () -> Unit) = Box(
    Modifier.size(48.dp).clip(CircleShape).background(if (on == true) Brand else Color.Transparent)
        .then(if (on == null) Modifier.clickable(role = Role.Button, onClick = click) else Modifier.toggleable(on, role = Role.Switch) { click() })
        .semantics { contentDescription = words },
    Alignment.Center,
) {
    if (icon != null) Icon(icon(icon), null)
    // As big as the icons beside it, whatever the size of the type.
    else Text("Ctrl", Modifier.clearAndSetSemantics {}, fontSize = with(LocalDensity.current) { 14.dp.toSp() }, fontWeight = FontWeight.SemiBold)
}
