package io.github.xsobhi.breezerdp

import android.annotation.SuppressLint
import android.content.Context
import android.graphics.Color
import android.view.MotionEvent
import android.view.View
import android.view.ViewGroup
import android.widget.Button
import android.widget.GridLayout
import android.widget.HorizontalScrollView
import android.widget.LinearLayout

private fun Context.strip(views: List<View>) = HorizontalScrollView(this).apply {
    addView(LinearLayout(context).apply { views.forEach(::addView) })
}

/** The key row and the combinations, shown above the phone's keyboard. */
fun keyPanel(context: Context, sticky: Sticky, press: (List<Int>) -> Unit): View = context.run {
    val modifiers = listOf("Ctrl" to Scan.CTRL, "Alt" to Scan.ALT, "Shift" to Scan.SHIFT, "Win" to Scan.WIN)
        .map { (name, code) -> code to button(name) { sticky.tap(code, android.os.SystemClock.uptimeMillis()) } }
    sticky.changed = {
        modifiers.forEach { (code, button) ->
            val state = sticky.state(code)
            val name = button.text.toString().substringBefore(' ')
            button.isSelected = state != Sticky.State.OFF
            button.setBackgroundColor(if (button.isSelected) 0x552F6FED else Color.TRANSPARENT)
            button.text = if (state == Sticky.State.LOCKED) "$name ●" else name
            button.contentDescription =
                if (state == Sticky.State.LOCKED) getString(R.string.locked, name) else name
        }
    }
    val keys = Scan.KEY_ROW.map { (name, code) -> button(name) { press(listOf(code)) } }
    // Esc and Tab first, then the modifiers, as on a keyboard's left side.
    val first: List<Button> = keys.take(2) + modifiers.map { it.second } + keys.drop(2)
    column(strip(first), strip(Scan.COMBOS.map { (name, codes) -> button(name) { press(codes) } }))
}

/** A small bar that can be dragged by its handle and folds away. */
@SuppressLint("ClickableViewAccessibility")
fun bar(context: Context, buttons: List<Button>): View = context.run {
    val box = LinearLayout(this)
    val narrow = resources.configuration.screenWidthDp < 640
    // All in sight on any phone: two rows where one would not fit.
    val items = GridLayout(this).apply {
        columnCount = if (narrow) 4 else buttons.size
        buttons.forEach {
            it.textSize = 11f
            it.maxLines = 1
            it.setPadding(dp(2), 0, dp(2), 0)
            addView(it, GridLayout.LayoutParams().apply {
                width = 0
                columnSpec = GridLayout.spec(GridLayout.UNDEFINED, 1f)
            })
        }
    }
    val handle = button("⠿") {}.apply { contentDescription = getString(R.string.move_bar) }
    val fold = button("‹") {
        val folded = items.visibility == View.VISIBLE
        items.visibility = if (folded) View.GONE else View.VISIBLE
        it.text = if (folded) "›" else "‹"
        it.contentDescription = getString(if (folded) R.string.unfold_bar else R.string.fold_bar)
    }.apply { contentDescription = getString(R.string.fold_bar); tag = "fold" }
    handle.setTextColor(Color.WHITE)
    fold.setTextColor(Color.WHITE)
    var fromX = 0f
    var fromY = 0f
    handle.setOnTouchListener { _, event ->
        val parent = box.parent as ViewGroup
        when (event.actionMasked) {
            MotionEvent.ACTION_DOWN -> {
                fromX = box.translationX - event.rawX; fromY = box.translationY - event.rawY
            }
            MotionEvent.ACTION_MOVE -> {
                box.translationX = (fromX + event.rawX).coerceIn(-box.left.toFloat(), (parent.width - box.left - handle.width).toFloat().coerceAtLeast(0f))
                box.translationY = (fromY + event.rawY).coerceIn(-box.top.toFloat(), (parent.height - box.top - box.height).toFloat().coerceAtLeast(0f))
            }
        }
        true
    }
    box.apply {
        setBackgroundResource(android.R.drawable.dialog_holo_dark_frame)
        // Stacked beside two rows, side by side before one.
        val grip = column(handle, fold)
        if (!narrow) grip.orientation = LinearLayout.HORIZONTAL
        if (!narrow) listOf(handle, fold).forEach { it.layoutParams = LinearLayout.LayoutParams(dp(48), dp(48)) }
        addView(grip, LinearLayout.LayoutParams(dp(if (narrow) 48 else 96), ViewGroup.LayoutParams.WRAP_CONTENT))
        addView(items, LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f))
    }
}
