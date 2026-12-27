package io.github.xsobhi.breezerdp

import android.content.Context
import android.view.View
import android.view.ViewGroup.LayoutParams.MATCH_PARENT
import android.view.ViewGroup.LayoutParams.WRAP_CONTENT
import android.widget.Button
import android.widget.LinearLayout

fun Context.dp(value: Int) = (value * resources.displayMetrics.density).toInt()

fun Context.column(vararg views: View, padding: Int = 0) = LinearLayout(this).apply {
    orientation = LinearLayout.VERTICAL
    setPadding(dp(padding), dp(padding / 2), dp(padding), dp(padding / 2))
    views.forEach { addView(it, LinearLayout.LayoutParams(MATCH_PARENT, WRAP_CONTENT)) }
}

/** A flat 48 dp button. */
fun Context.button(text: CharSequence, click: (Button) -> Unit) =
    Button(this, null, android.R.attr.borderlessButtonStyle).apply {
        this.text = text
        isAllCaps = false
        minWidth = dp(48); minimumWidth = dp(48)
        minHeight = dp(48); minimumHeight = dp(48)
        setPadding(dp(8), 0, dp(8), 0)
        setOnClickListener { click(this) }
    }
