package io.github.xsobhi.breezerdp

import android.graphics.Canvas
import android.graphics.Color
import android.graphics.Paint
import android.graphics.Path

/** The pointer: white with a dark edge, to be seen on anything. */
class Arrow(unit: Float) {
    private val fill = Paint(Paint.ANTI_ALIAS_FLAG).apply { color = Color.WHITE }
    private val edge = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        color = Color.BLACK; style = Paint.Style.STROKE; strokeWidth = unit
    }
    private val shape = Path().apply {
        lineTo(0f, 17 * unit); lineTo(4 * unit, 13 * unit); lineTo(7 * unit, 19 * unit)
        lineTo(10 * unit, 18 * unit); lineTo(7 * unit, 12 * unit); lineTo(12 * unit, 12 * unit); close()
    }

    fun draw(canvas: Canvas, x: Float, y: Float) {
        canvas.save()
        canvas.translate(x, y)
        canvas.drawPath(shape, fill)
        canvas.drawPath(shape, edge)
        canvas.restore()
    }
}
