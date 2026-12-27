package io.github.xsobhi.breezerdp

import android.graphics.Bitmap
import android.graphics.Canvas
import android.graphics.Paint
import android.graphics.Rect
import kotlin.math.max
import kotlin.math.min

/** Copies [l, t, r, b) of the desktop into the tile at (x, y). */
typealias CopyInto = (tile: Bitmap, x: Int, y: Int, l: Int, t: Int, r: Int, b: Int) -> Unit

/**
 * The desktop in squares of [SIZE]. A bitmap that was written to goes to the
 * graphics chip again as a whole, so only the squares under a change do.
 *
 * Each bitmap also holds the first line of its neighbours' pixels: smoothing
 * reads across the border as if there were none, and no seam shows.
 */
class Tiles(val width: Int, val height: Int, private val copy: CopyInto) {
    private val columns = (width + SIZE - 1) / SIZE
    private val rows = (height + SIZE - 1) / SIZE
    private val from = Rect()
    private val to = Rect()

    private fun first(at: Int) = max(0, at * SIZE - 1)
    private val squares = Array(rows * columns) {
        val x = first(it % columns)
        val y = first(it / columns)
        val w = min(width, (it % columns + 1) * SIZE + 1) - x
        val h = min(height, (it / columns + 1) * SIZE + 1) - y
        // Opaque: drawing does not have to mix it with what is below.
        Bitmap.createBitmap(w, h, Bitmap.Config.ARGB_8888).apply { setHasAlpha(false) }
    }

    /** Copy what changed: [l, t, r, b) in desktop pixels. */
    fun update(l: Int, t: Int, r: Int, b: Int) {
        if (l >= r || t >= b) return
        for (row in max(0, (t - 1).floorDiv(SIZE))..min(rows - 1, b / SIZE)) {
            for (column in max(0, (l - 1).floorDiv(SIZE))..min(columns - 1, r / SIZE)) {
                val tile = squares[row * columns + column]
                val x = first(column)
                val y = first(row)
                copy(tile, x, y, max(l, x), max(t, y), min(r, x + tile.width), min(b, y + tile.height))
            }
        }
    }

    /** Draw the squares that touch this part of the desktop, on a canvas in desktop pixels. */
    fun draw(canvas: Canvas, l: Float, t: Float, r: Float, b: Float, paint: Paint) {
        for (row in max(0, (t / SIZE).toInt())..min(rows - 1, (b / SIZE).toInt())) {
            for (column in max(0, (l / SIZE).toInt())..min(columns - 1, (r / SIZE).toInt())) {
                to.set(column * SIZE, row * SIZE, min(width, (column + 1) * SIZE), min(height, (row + 1) * SIZE))
                from.set(to)
                from.offset(-first(column), -first(row))
                canvas.drawBitmap(squares[row * columns + column], from, to, paint)
            }
        }
    }

    companion object {
        const val SIZE = 256
    }
}
