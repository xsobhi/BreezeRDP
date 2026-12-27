package io.github.xsobhi.breezerdp

import android.graphics.Bitmap
import android.graphics.Canvas
import android.graphics.Color
import org.junit.Assert.assertEquals
import org.junit.Assume.assumeTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.ConscryptMode
import org.robolectric.annotation.GraphicsMode

/** Needs real drawing: only with -Pbreeze.shots. */
@RunWith(RobolectricTestRunner::class)
@ConscryptMode(ConscryptMode.Mode.OFF)
@Config(sdk = [34])
class PointerTest {
    private val pointer = Pointer(1f)

    private fun drawn(scale: Float) = Bitmap.createBitmap(40, 40, Bitmap.Config.ARGB_8888).also {
        pointer.draw(Canvas(it), 20f, 20f, scale)
    }

    private fun covered(picture: Bitmap) = (0 until 1600).count { picture.getPixel(it % 40, it / 40) != 0 }

    @Test @GraphicsMode(GraphicsMode.Mode.NATIVE) fun theComputersShapeSitsWithItsHotSpotOnThePlace() {
        assumeTrue(System.getProperty("breeze.shots") != null)
        // Three by two, red, blue at the hot spot in the lower right corner.
        val red = Color.RED; val blue = Color.BLUE
        pointer.look(intArrayOf(3, 2, 2, 1, red, red, red, red, red, blue))
        drawn(1f).run {
            assertEquals(blue, getPixel(20, 20)); assertEquals(red, getPixel(18, 19)); assertEquals(6, covered(this))
        }
        assertEquals("as large as the desktop shows", 24, covered(drawn(2f)))
        pointer.look(intArrayOf())
        assertEquals("hidden", 0, covered(drawn(1f)))
        pointer.look(null)
        assert(covered(drawn(1f)) > 50) { "no arrow" }
    }
}
