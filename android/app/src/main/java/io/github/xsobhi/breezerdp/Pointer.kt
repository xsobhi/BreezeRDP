package io.github.xsobhi.breezerdp

import android.graphics.Bitmap
import android.graphics.Canvas
import android.graphics.Color
import android.graphics.Paint
import android.graphics.Path

/** The pointer as the computer wants it. Its own arrow stands in until one comes. */
class Pointer(private val unit: Float) {
    private val fill = Paint(Paint.ANTI_ALIAS_FLAG).apply { color = Color.WHITE }
    private val edge = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        color = Color.BLACK; style = Paint.Style.STROKE; strokeWidth = unit
    }
    private val arrow = Path().apply {
        lineTo(0f, 17 * unit); lineTo(4 * unit, 13 * unit); lineTo(7 * unit, 19 * unit)
        lineTo(10 * unit, 18 * unit); lineTo(7 * unit, 12 * unit); lineTo(12 * unit, 12 * unit); close()
    }
    private val smooth = Paint(Paint.FILTER_BITMAP_FLAG)
    private var shape: Bitmap? = null
    private var hidden = false
    private var hotX = 0f
    private var hotY = 0f

    /** As [Native.cursor] tells it. */
    fun look(now: IntArray?) {
        hidden = now?.isEmpty() == true
        shape = null
        if (now == null || hidden) return
        hotX = now[2].toFloat(); hotY = now[3].toFloat()
        shape = Bitmap.createBitmap(now, 4, now[0], now[0], now[1], Bitmap.Config.ARGB_8888)
    }

    /** [scale]: how large the desktop shows. A pointer made for a monitor is too small here at that size. */
    fun draw(canvas: Canvas, x: Float, y: Float, scale: Float) {
        if (hidden) return
        val shape = shape
        canvas.save()
        canvas.translate(x, y)
        if (shape == null) {
            canvas.drawPath(arrow, fill)
            canvas.drawPath(arrow, edge)
        } else {
            val size = maxOf(scale, unit * 0.7f)
            canvas.scale(size, size)
            canvas.drawBitmap(shape, -hotX, -hotY, smooth)
        }
        canvas.restore()
    }
}
