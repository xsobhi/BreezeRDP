package io.github.xsobhi.breezerdp

import android.app.Activity
import android.app.AlertDialog
import android.util.DisplayMetrics
import android.widget.ArrayAdapter
import android.widget.Spinner

fun chooseSize(activity: Activity, computer: Computer, done: () -> Unit) = activity.run {
    fun spinner(items: List<String>, at: Int) = Spinner(this).apply {
        adapter = ArrayAdapter(context, android.R.layout.simple_spinner_dropdown_item, items)
        setSelection(at)
        minimumHeight = dp(48)
    }
    val scales = listOf(100, 125, 150, 175, 200)
    val size = spinner(resources.getStringArray(R.array.sizes).toList(), computer.size)
    val scale = spinner(scales.map { getString(R.string.scale, it) }, scales.indexOf(computer.scale).coerceAtLeast(0))
    AlertDialog.Builder(this)
        .setTitle(R.string.size_title)
        .setView(column(size, scale, padding = 20))
        .setPositiveButton(R.string.save) { _, _ ->
            computer.size = size.selectedItemPosition
            computer.scale = scales[scale.selectedItemPosition]
            Computers(this).save(computer)
            done()
        }
        .setNegativeButton(R.string.cancel, null)
        .show()
}

/** "This phone" is the whole screen the way it is turned now, keyboard or not. */
@Suppress("DEPRECATION")
fun desktopSize(activity: Activity, computer: Computer): Pair<Int, Int> {
    if (computer.size != 0) return Computer.SIZES[computer.size]
    val real = DisplayMetrics()
    activity.windowManager.defaultDisplay.getRealMetrics(real)
    return (real.widthPixels and 3.inv()) to (real.heightPixels and 1.inv())
}
