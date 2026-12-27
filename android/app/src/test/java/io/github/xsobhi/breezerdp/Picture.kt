package io.github.xsobhi.breezerdp

import android.graphics.Bitmap
import android.graphics.Canvas
import android.graphics.Color
import android.graphics.Paint

/** A desktop to look at in the pictures: a window, some text, a bar. */
object Picture {
    @Volatile var width = 1600
    @Volatile var height = 900

    fun copy(tile: Bitmap, x: Int, y: Int) = draw(Canvas(tile).apply { translate(-x.toFloat(), -y.toFloat()) })

    private fun draw(canvas: Canvas) {
        val w = width.toFloat()
        val h = height.toFloat()
        val paint = Paint(Paint.ANTI_ALIAS_FLAG)
        fun box(color: Int, l: Float, t: Float, r: Float, b: Float) = canvas.drawRect(l, t, r, b, paint.apply { this.color = color })
        fun words(text: String, x: Float, y: Float, size: Float, color: Int) =
            canvas.drawText(text, x, y, paint.apply { this.color = color; textSize = size })
        canvas.drawColor(Color.rgb(38, 84, 124))
        val l = w * 0.06f
        val t = h * 0.12f
        box(Color.WHITE, l, t, w * 0.94f, h * 0.8f)
        box(Color.rgb(232, 236, 241), l, t, w * 0.94f, t + 48)
        words("notes.txt", l + 20, t + 33, 24f, Color.rgb(40, 40, 40))
        val lines = listOf("Backup finished at 02:14", "Copied 18,204 files", "3 warnings, see the log", "", "Next: check the disk", "in the second bay.")
        lines.forEachIndexed { i, line -> words(line, l + 28, t + 104 + i * 44, 28f, Color.rgb(30, 30, 30)) }
        box(Color.rgb(24, 28, 36), 0f, h - 60, w, h)
        repeat(5) { box(Color.rgb(90, 150, 220 - it * 30), 24f + it * 64, h - 46, 56f + it * 64, h - 14) }
        words("14:02", w - 100, h - 22, 24f, Color.WHITE)
    }
}
