package io.github.xsobhi.breezerdp

import io.github.xsobhi.breezerdp.Gestures.Finger
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

class GesturesTest {
    private class Log(override val trackpad: Boolean) : Gestures.Actions {
        val list = mutableListOf<String>()
        override fun point(x: Float, y: Float) { list += "point ${x.toInt()} ${y.toInt()}" }
        override fun nudge(dx: Float, dy: Float) { list += "nudge ${dx.toInt()} ${dy.toInt()}" }
        override fun button(button: Int, down: Boolean) { list += "button $button ${if (down) 1 else 0}" }
        override fun wheel(vertical: Boolean, units: Int) { list += "wheel ${if (vertical) "v" else "h"} $units" }
        override fun zoom(factor: Float, x: Float, y: Float) { list += "zoom ${if (factor > 1) "in" else "out"}" }
        override fun pan(dx: Float, dy: Float) { list += "pan ${dx.toInt()} ${dy.toInt()}" }
    }

    private fun f(x: Float, y: Float, id: Int = 0) = Finger(id, x, y)
    private fun run(trackpad: Boolean, script: Gestures.() -> Unit): List<String> {
        val log = Log(trackpad)
        Gestures(1f, log).script()
        return log.list
    }

    private fun Gestures.tap(x: Float, y: Float, at: Long) {
        down(listOf(f(x, y)), at); up(0, at + 50)
    }

    private val left = listOf("button 0 1", "button 0 0")

    @Test fun tapClicksThereOrAtThePointer() {
        assertEquals(listOf("point 100 80") + left, run(false) { tap(100f, 80f, 1000) })
        assertEquals(left, run(true) { tap(100f, 80f, 1000) })
    }

    @Test fun doubleTapLandsTwiceOnTheSameSpot() {
        val got = run(false) { tap(100f, 80f, 1000); tap(110f, 85f, 1200) }
        assertEquals(listOf("point 100 80") + left + "point 100 80" + left, got)
        assertEquals(left + left, run(true) { tap(1f, 1f, 1000); tap(1f, 1f, 1200) })
    }

    @Test fun longPressIsARightClick() {
        for (trackpad in listOf(false, true)) {
            val got = run(trackpad) { down(listOf(f(50f, 50f)), 0); tick(600); up(0, 700) }
            val at = if (trackpad) emptyList() else listOf("point 50 50")
            assertEquals(at + listOf("button 2 1", "button 2 0"), got)
        }
    }

    @Test fun longPressAndMoveDrags() {
        val script: Gestures.() -> Unit = {
            down(listOf(f(50f, 50f)), 0); tick(600); move(listOf(f(90f, 50f)), 700); up(0, 800)
        }
        assertEquals(listOf("point 50 50", "button 0 1", "point 90 50", "button 0 0"), run(false, script))
        assertEquals(listOf("button 0 1", "nudge 40 0", "button 0 0"), run(true, script))
    }

    @Test fun doubleTapAndHoldDrags() {
        val got = run(true) {
            tap(50f, 50f, 0); down(listOf(f(50f, 50f)), 150); move(listOf(f(50f, 90f)), 200); up(0, 300)
        }
        assertEquals(left + listOf("button 0 1", "nudge 0 40", "button 0 0"), got)
    }

    @Test fun oneFingerPansOrMovesThePointer() {
        val script: Gestures.() -> Unit = {
            down(listOf(f(0f, 0f)), 0); move(listOf(f(30f, 0f)), 20); move(listOf(f(35f, 5f)), 30); up(0, 40)
        }
        assertEquals(listOf("pan 30 0", "pan 5 5"), run(false, script))
        assertEquals(listOf("nudge 30 0", "nudge 5 5"), run(true, script))
    }

    @Test fun twoFingersScrollWithMomentum() {
        val log = Log(true)
        val gestures = Gestures(1f, log)
        fun two(y: Float) = listOf(f(0f, y), f(50f, y, 1))
        gestures.down(listOf(f(0f, 0f)), 0)
        gestures.down(two(0f), 10)
        gestures.move(two(20f), 20)
        gestures.move(two(120f), 40)
        assertEquals(List(3) { "wheel v 120" }, log.list)
        gestures.up(1, 45)
        var time = 45L
        while (gestures.busy) { time += 16; gestures.tick(time) }
        assertTrue(log.list.size > 8)
        assertTrue(log.list.all { it == "wheel v 120" })
        gestures.up(0, time)
    }

    @Test fun pinchZooms() {
        val got = run(true) {
            down(listOf(f(100f, 100f)), 0)
            down(listOf(f(100f, 100f), f(200f, 100f, 1)), 5)
            move(listOf(f(70f, 100f), f(230f, 100f, 1)), 20)
            move(listOf(f(40f, 100f), f(260f, 100f, 1)), 30)
            up(1, 40); up(0, 45)
        }
        assertEquals("zoom in", got.first())
        assertTrue(got.none { it.startsWith("button") || it.startsWith("wheel") })
    }

    @Test fun threeFingersMiddleClick() {
        val got = run(true) {
            down(listOf(f(0f, 0f)), 0)
            down(listOf(f(0f, 0f), f(30f, 0f, 1)), 5)
            down(listOf(f(0f, 0f), f(30f, 0f, 1), f(60f, 0f, 2)), 10)
            up(2, 50); up(1, 55); up(0, 60)
        }
        assertEquals(listOf("button 1 1", "button 1 0"), got)
    }

    @Test fun cancelReleasesADrag() {
        val got = run(true) { down(listOf(f(0f, 0f)), 0); tick(600); move(listOf(f(20f, 0f)), 610); cancel() }
        assertEquals("button 0 0", got.last())
    }
}
