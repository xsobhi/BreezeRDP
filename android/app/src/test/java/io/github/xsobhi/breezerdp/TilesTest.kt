package io.github.xsobhi.breezerdp

import android.graphics.Bitmap
import android.graphics.Canvas
import android.graphics.Color
import android.graphics.LinearGradient
import android.graphics.Paint
import android.graphics.Rect
import android.graphics.Shader
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Assume.assumeTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.ConscryptMode
import kotlin.math.abs
import kotlin.random.Random

@RunWith(RobolectricTestRunner::class)
@ConscryptMode(ConscryptMode.Mode.OFF)
@Config(sdk = [34])
class TilesTest {
    private class Copy(val x: Int, val y: Int, val part: Rect)

    private fun copies(w: Int, h: Int, l: Int, t: Int, r: Int, b: Int): List<Copy> {
        val got = mutableListOf<Copy>()
        Tiles(w, h) { tile, x, y, cl, ct, cr, cb ->
            val part = Rect(cl, ct, cr, cb)
            assertTrue("$part leaves its tile", Rect(x, y, x + tile.width, y + tile.height).contains(part))
            assertTrue("$part leaves the desktop", Rect(0, 0, w, h).contains(part))
            got += Copy(x, y, part)
        }.update(l, t, r, b)
        return got
    }

    @Test fun aSmallChangeCopiesOnlyItself() {
        val one = copies(1920, 1080, 300, 300, 310, 320).single()
        assertEquals(Rect(300, 300, 310, 320), one.part)
        assertEquals(255 to 255, one.x to one.y)
    }

    @Test fun aChangeAtABorderReachesTheNeighbour() {
        // Pixel 256 belongs to the second square, and to the edge the first one smooths with.
        assertEquals(listOf(0, 255), copies(1920, 1080, 256, 10, 257, 11).map { it.x })
        assertEquals(listOf(255), copies(1920, 1080, 257, 10, 258, 11).map { it.x })
        assertEquals(4, copies(1920, 1080, 250, 250, 260, 260).size)
    }

    @Test fun nothingAndEverything() {
        assertEquals(0, copies(800, 600, 5, 5, 5, 9).size)
        assertEquals(8 * 5, copies(1920, 1080, 0, 0, 1920, 1080).size)
        assertEquals(1, copies(1, 1, 0, 0, 1, 1).size)
    }

    @Test fun everyChangedPixelReachesEveryTileThatHoldsIt() {
        val random = Random(4)
        repeat(200) {
            val w = random.nextInt(1, 1100); val h = random.nextInt(1, 900)
            val l = random.nextInt(w); val t = random.nextInt(h)
            val r = random.nextInt(l, w) + 1; val b = random.nextInt(t, h) + 1
            val got = copies(w, h, l, t, r, b).associateBy { it.x to it.y }
            for (x0 in 0 until w step 256) for (y0 in 0 until h step 256) {
                val holds = Rect(maxOf(0, x0 - 1), maxOf(0, y0 - 1), minOf(w, x0 + 257), minOf(h, y0 + 257))
                val at = holds.left to holds.top
                assertEquals("$w x $h: $l $t $r $b at $at", if (holds.intersect(l, t, r, b)) holds else null, got[at]?.part)
            }
        }
    }

    /** Needs real drawing: only with -Pbreeze.shots, see shots-a3ui.sh. */
    @Test fun noSeamsAtAnyZoom() {
        assumeTrue(System.getProperty("breeze.shots") != null)
        val w = 530; val h = 270
        val whole = Bitmap.createBitmap(w, h, Bitmap.Config.ARGB_8888)
        val shade = LinearGradient(0f, 0f, w.toFloat(), h.toFloat(), Color.rgb(250, 240, 90), Color.rgb(200, 255, 220), Shader.TileMode.CLAMP)
        Canvas(whole).drawPaint(Paint().apply { shader = shade })
        val tiles = Tiles(w, h) { tile, x, y, l, t, r, b ->
            Canvas(tile).drawBitmap(whole, Rect(l, t, r, b), Rect(l - x, t - y, r - x, b - y), Paint().apply { isFilterBitmap = false })
        }.apply { update(0, 0, w, h) }
        val smooth = Paint().apply { isAntiAlias = false; isFilterBitmap = true }
        for (scale in listOf(0.37f, 0.5625f, 0.731f, 1.013f, 1.37f, 2f, 2.913f)) for (shift in listOf(0f, 0.31f, 0.77f)) {
            fun draw(paint: (Canvas) -> Unit) = Bitmap.createBitmap((w * scale).toInt(), (h * scale).toInt(), Bitmap.Config.ARGB_8888).also {
                val canvas = Canvas(it)
                canvas.drawColor(Color.BLUE) // the background, which must not come through
                canvas.translate(shift, shift)
                canvas.scale(scale, scale)
                paint(canvas)
            }
            val got = draw { tiles.draw(it, 0f, 0f, w.toFloat(), h.toFloat(), smooth) }
            val want = draw { it.drawBitmap(whole, 0f, 0f, smooth) }
            val drawn = got.pixels(); val wanted = want.pixels()
            for (y in 1 until got.height) for (x in 1 until got.width) {
                val a = drawn[y * got.width + x]; val b = wanted[y * got.width + x]
                val off = maxOf(abs(Color.red(a) - Color.red(b)), abs(Color.green(a) - Color.green(b)), abs(Color.blue(a) - Color.blue(b)))
                assertTrue("a seam at $x, $y, zoom $scale + $shift: ${Integer.toHexString(a)} for ${Integer.toHexString(b)}", off <= 3)
            }
        }
    }
}
