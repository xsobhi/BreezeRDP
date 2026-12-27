package io.github.xsobhi.breezerdp

import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

class TransformAndKeysTest {
    private fun transform() = ViewTransform().apply { view(400, 800); desktop(1600, 900) }

    @Test fun fitsAndMapsBothWays() {
        val t = transform()
        assertEquals(0.25f, t.scale, 0f)
        assertEquals(287.5f, t.y, 0.01f)
        assertEquals(800f, t.toDeskX(200f), 0.01f)
        assertEquals(450f, t.toDeskY(400f), 0.01f)
        assertEquals(0f, t.toDeskY(0f), 0f) // the black bar clamps to the edge
    }

    @Test fun zoomKeepsTheFocusAndPanStopsAtTheEdges() {
        val t = transform()
        val before = t.toDeskX(100f)
        t.zoom(8f, 100f, 400f)
        assertEquals(before, t.toDeskX(100f), 0.5f)
        t.pan(10000f, 10000f)
        assertEquals(0f, t.x, 0f)
        t.pan(-10000f, -10000f)
        assertEquals(400 - 1600 * t.scale, t.x, 0.01f)
    }

    @Test fun rotationFitsAgainOnlyWhenFitted() {
        val t = transform()
        t.view(800, 400)
        assertEquals(400f / 900, t.scale, 0.001f)
        t.closer(800f, 450f)
        t.view(400, 800)
        assertEquals(1f, t.scale, 0f)
    }

    @Test fun keyboardKeepsTheScaleAndThePointerVisible() {
        val t = transform().apply { closer(800f, 850f) }
        t.visible(300)
        t.follow(800f, 850f, 40f)
        assertEquals(1f, t.scale, 0f)
        assertTrue(t.toViewY(850f) in 0f..300f)
    }

    @Test fun aDesktopMadeForThisScreenShowsPixelOnPixel() {
        val t = ViewTransform().apply { view(1081, 2311); desktop(1080, 2310) }
        assertEquals(1f, t.scale, 0f)
        assertTrue(t.fitted)
        // It is at 100 % already: closer goes on to 200 %, and back.
        t.closer(500f, 500f)
        assertEquals(2f, t.scale, 0f)
        assertTrue(!t.fitted)
        t.zoom(0.1f, 500f, 500f)
        assertTrue(t.fitted)
        // The keyboard over a fitted desktop: nothing shrinks, and all is back after it.
        t.visible(1200)
        assertEquals(1f, t.scale, 0f)
        t.visible(2311)
        assertEquals(0f, t.y, 0.5f)
    }

    @Test fun stickyOnceAndLocked() {
        val sent = mutableListOf<String>()
        val sticky = Sticky { code, down -> sent += "$code ${if (down) 1 else 0}" }
        sticky.tap(Scan.CTRL, 0)
        sticky.press(0x2E)
        assertEquals(listOf("29 1", "46 1", "46 0", "29 0"), sent)
        assertEquals(Sticky.State.OFF, sticky.state(Scan.CTRL))
        sticky.tap(Scan.ALT, 1000); sticky.tap(Scan.ALT, 1200)
        assertEquals(Sticky.State.LOCKED, sticky.state(Scan.ALT))
        sent.clear()
        sticky.press(Scan.TAB); sticky.press(Scan.TAB)
        assertEquals(8, sent.size)
        assertEquals(Sticky.State.LOCKED, sticky.state(Scan.ALT))
        sticky.tap(Scan.ALT, 5000)
        assertTrue(!sticky.active)
        // A slow second tap switches off instead of locking.
        sticky.tap(Scan.WIN, 6000); sticky.tap(Scan.WIN, 7000)
        assertTrue(!sticky.active)
    }

    @Test fun aPortInTheAddressIsSplitOff() {
        assertEquals("pc.example" to "3390", splitAddress(" pc.example:3390 "))
        assertEquals("fd00::1" to "3390", splitAddress("[fd00::1]:3390"))
        assertEquals("fd00::1" to null, splitAddress("[fd00::1]"))
        assertEquals("fd00::1" to null, splitAddress("fd00::1"))
        assertEquals("10.0.0.2" to null, splitAddress("10.0.0.2"))
        assertEquals("pc" to "99999", splitAddress("pc:99999"))
        assertEquals(null, portNumber("99999"))
        assertEquals(null, portNumber(""))
        assertEquals(3390, portNumber("3390"))
    }

    @Test fun textEdits() {
        assertEquals(Edit(0, "ب"), textEdit("مرح", "مرحب"))
        assertEquals(Edit(1, ""), textEdit("مرحبا", "مرحب"))
        assertEquals(Edit(0, "😀"), textEdit("a", "a😀"))
        assertEquals(Edit(1, ""), textEdit("a😀", "a"))
        assertEquals(Edit(1, "😁"), textEdit("a😀", "a😁")) // same high surrogate
        assertEquals(Edit(2, "he "), textEdit("I teh", "I the ")) // suggestion replaced
        assertEquals(Edit(0, ""), textEdit("x", "x"))
    }
}
