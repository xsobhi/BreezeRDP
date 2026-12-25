package io.github.xsobhi.breezerdp

import kotlin.math.abs
import kotlin.math.hypot
import kotlin.math.pow

/**
 * Fingers to pointer actions, without Android classes. Feed every change with
 * the positions of the fingers still down, and call [tick] while [busy].
 */
class Gestures(private val density: Float, private val out: Actions) {
    interface Actions {
        val trackpad: Boolean
        /** Put the pointer under this view position. */
        fun point(x: Float, y: Float)
        /** Move the pointer by a finger distance. */
        fun nudge(dx: Float, dy: Float)
        fun button(button: Int, down: Boolean)
        /** Wheel steps of 120 units; positive is up and right. */
        fun wheel(vertical: Boolean, units: Int)
        fun zoom(factor: Float, x: Float, y: Float)
        fun pan(dx: Float, dy: Float)
        fun held() {}
    }

    class Finger(val id: Int, val x: Float, val y: Float)

    private enum class State { IDLE, ONE, HELD, DRAG, MOVE, TWO, SCROLL, ZOOM, THREE, DONE }

    private val slop = 8 * density
    private val step = 28 * density
    private var state = State.IDLE
    private var startX = 0f
    private var startY = 0f
    private var lastX = 0f
    private var lastY = 0f
    private var span = 0f
    private var started = 0L
    private var lastTime = 0L
    private var tapTime = -1000L
    private var tapX = 0f
    private var tapY = 0f
    private var second = false
    private var moved = false
    private var scrollX = 0f
    private var scrollY = 0f
    private var speedX = 0f
    private var speedY = 0f
    private var fling = false

    /** A long press or momentum is pending. */
    val busy get() = fling || state == State.ONE

    fun down(fingers: List<Finger>, time: Long) {
        fling = false
        val cx = fingers.map { it.x }.average().toFloat()
        val cy = fingers.map { it.y }.average().toFloat()
        when (fingers.size) {
            1 -> {
                state = State.ONE
                startX = cx; startY = cy; started = time; moved = false
                second = time - tapTime < DOUBLE && hypot(cx - tapX, cy - tapY) < 40 * density
            }
            2 -> if (state == State.ONE || state == State.HELD || state == State.MOVE) {
                state = State.TWO
                startX = cx; startY = cy; span = spread(fingers)
                scrollX = 0f; scrollY = 0f; speedX = 0f; speedY = 0f
            } else release()
            3 -> if (state == State.TWO) {
                state = State.THREE; startX = cx; startY = cy
            } else release()
            else -> release()
        }
        lastX = cx; lastY = cy; lastTime = time
    }

    fun move(fingers: List<Finger>, time: Long) {
        if (fingers.isEmpty()) return
        val cx = fingers.map { it.x }.average().toFloat()
        val cy = fingers.map { it.y }.average().toFloat()
        val dx = cx - lastX
        val dy = cy - lastY
        val far = hypot(cx - startX, cy - startY) > slop
        when (state) {
            State.ONE -> if (far) {
                if (second) drag(tapX, tapY) else state = State.MOVE
                single(cx, cy, cx - startX, cy - startY)
            }
            State.HELD -> if (far) {
                drag(startX, startY)
                single(cx, cy, cx - startX, cy - startY)
            }
            State.DRAG, State.MOVE -> single(cx, cy, dx, dy)
            State.TWO -> if (fingers.size == 2) {
                val now = spread(fingers)
                if (abs(now - span) > 2 * slop) { state = State.ZOOM; span = now }
                else if (far) {
                    // The wheel goes to what is under the pointer.
                    if (!out.trackpad) out.point(cx, cy)
                    state = State.SCROLL
                }
            }
            State.SCROLL -> if (fingers.size == 2) {
                val wait = (time - lastTime).coerceAtLeast(1)
                val most = 2 * density
                speedX = (dx / wait).coerceIn(-most, most); speedY = (dy / wait).coerceIn(-most, most)
                scroll(dx, dy)
            }
            State.ZOOM -> if (fingers.size == 2) {
                val now = spread(fingers)
                if (span > 0 && now > 0) out.zoom(now / span, cx, cy)
                out.pan(dx, dy)
                span = now
            }
            State.THREE -> if (far) state = State.DONE
            else -> {}
        }
        lastX = cx; lastY = cy; lastTime = time
    }

    /** A finger was lifted; [left] are still down. */
    fun up(left: Int, time: Long) {
        if (left > 0) {
            if (state == State.SCROLL) {
                fling = time - lastTime < 80 && hypot(speedX, speedY) > 0.3f * density
                lastTime = time
                state = State.DONE
            } else if (state == State.ZOOM) state = State.DONE
            return
        }
        when (state) {
            State.ONE -> {
                // The second tap lands where the first did, so the computer sees a double click.
                val x = if (second) tapX else startX
                val y = if (second) tapY else startY
                click(0, x, y)
                tapTime = if (second) -1000L else time
                tapX = x; tapY = y
            }
            State.HELD -> click(2, startX, startY)
            State.DRAG -> out.button(0, false)
            State.THREE -> if (time - started < 600) click(1, startX, startY)
            else -> {}
        }
        state = State.IDLE
    }

    fun cancel() {
        release()
        state = State.IDLE
        fling = false
    }

    fun tick(time: Long) {
        if (state == State.ONE && time - started >= HOLD) {
            // Held on the second tap: the button goes down and stays.
            if (second) drag(tapX, tapY) else state = State.HELD
            out.held()
        }
        if (fling) {
            val wait = (time - lastTime).coerceIn(0, 100)
            lastTime = time
            scroll(speedX * wait, speedY * wait)
            val keep = 0.996f.pow(wait.toFloat())
            speedX *= keep; speedY *= keep
            if (hypot(speedX, speedY) < 0.05f * density) fling = false
        }
    }

    private fun release() {
        if (state == State.DRAG) out.button(0, false)
        state = State.DONE
    }

    private fun drag(x: Float, y: Float) {
        if (!out.trackpad) out.point(x, y)
        out.button(0, true)
        state = State.DRAG
    }

    private fun single(x: Float, y: Float, dx: Float, dy: Float) {
        if (out.trackpad) out.nudge(dx, dy)
        else if (state == State.DRAG) out.point(x, y)
        else out.pan(dx, dy)
    }

    private fun click(button: Int, x: Float, y: Float) {
        if (!out.trackpad) out.point(x, y)
        out.button(button, true)
        out.button(button, false)
    }

    // The page follows the fingers: down shows what is above, left what is right.
    private fun scroll(dx: Float, dy: Float) {
        scrollX -= dx; scrollY += dy
        while (abs(scrollY) >= step) {
            val way = if (scrollY > 0) 1 else -1
            out.wheel(true, 120 * way); scrollY -= step * way
        }
        while (abs(scrollX) >= step) {
            val way = if (scrollX > 0) 1 else -1
            out.wheel(false, 120 * way); scrollX -= step * way
        }
    }

    private fun spread(f: List<Finger>) = hypot(f[0].x - f[1].x, f[0].y - f[1].y)

    private companion object {
        const val DOUBLE = 300L
        const val HOLD = 500L
    }
}
