package io.github.xsobhi.breezerdp

import android.content.Context
import android.graphics.Canvas
import android.graphics.Color
import android.graphics.Paint
import android.os.SystemClock
import android.view.HapticFeedbackConstants
import android.view.InputDevice
import android.view.MotionEvent
import android.view.PointerIcon
import android.view.View
import kotlin.math.round

/** The picture, the pointer, and everything fingers and a mouse do on it. */
class DesktopView(context: Context, private val sticky: Sticky) : View(context), Gestures.Actions {
    var session: Session? = null
    override var trackpad = false
    /** The whole desktop shows, or it was zoomed. */
    var fitted: (Boolean) -> Unit = {}
    val transform = ViewTransform()
    private var tiles: Tiles? = null
    private val density = resources.displayMetrics.density
    private val gestures = Gestures(density, this)
    // Without antialiasing: two squares that share an edge then share it exactly.
    private val picture = Paint().apply { isAntiAlias = false }
    private val pointer = Pointer(density)
    private var pointerX = 0f
    private var pointerY = 0f
    private var mouseButtons = 0
    private val tick = object : Runnable {
        override fun run() {
            gestures.tick(SystemClock.uptimeMillis())
            if (gestures.busy) postOnAnimation(this)
        }
    }

    init {
        isFocusable = true
        contentDescription = context.getString(R.string.desktop)
        // A mouse on this phone moves the computer's pointer, not a second one.
        pointerIcon = PointerIcon.getSystemIcon(context, PointerIcon.TYPE_NULL)
    }

    /** Another desktop, or the same one after a reconnect. */
    fun size(width: Int, height: Int) {
        val old = tiles
        if (old == null) {
            pointerX = width / 2f; pointerY = height / 2f
        }
        if (old?.width != width || old.height != height) {
            tiles = Tiles(width, height) { tile, x, y, l, t, r, b -> session?.copy(tile, x, y, l, t, r, b) }
        }
        tiles?.update(0, 0, width, height)
        transform.desktop(width, height)
        pointerX = pointerX.coerceIn(0f, width - 1f)
        pointerY = pointerY.coerceIn(0f, height - 1f)
        invalidate()
    }

    fun look(now: IntArray?) {
        pointer.look(now)
        invalidate()
    }

    private var waiting = false
    private val refresh = Runnable {
        waiting = false
        val (l, t, r, b) = session?.dirty() ?: return@Runnable
        tiles?.update(l, t, r, b)
        invalidate()
    }

    /** However many changes come, they are read once, with the next frame. Unseen, none come: [Session.visible]. */
    fun changed() {
        if (waiting) return
        waiting = true
        postOnAnimation(refresh)
    }

    override fun onSizeChanged(w: Int, h: Int, oldW: Int, oldH: Int) = transform.view(w, h)

    /** The keyboard moves over the picture: what he types at stays in sight. */
    fun visible(height: Int) {
        if (height.toFloat() == transform.viewH) return
        val less = height < transform.viewH
        transform.visible(height)
        if (less) transform.follow(pointerX, pointerY, 48 * density)
        invalidate()
    }

    fun zoomed(closer: Boolean) {
        if (closer) transform.closer(pointerX, pointerY) else transform.fit()
        fitted(transform.fitted)
        invalidate()
    }

    override fun onDraw(canvas: Canvas) {
        canvas.drawColor(Color.BLACK)
        val tiles = tiles ?: return
        // Pixel on pixel: nothing to smooth, and nothing between two pixels.
        val exact = transform.scale == 1f
        picture.isFilterBitmap = !exact
        canvas.save()
        if (exact) canvas.translate(round(transform.x), round(transform.y))
        else {
            canvas.translate(transform.x, transform.y)
            canvas.scale(transform.scale, transform.scale)
        }
        transform.run { tiles.draw(canvas, toDeskX(0f), toDeskY(0f), toDeskX(width.toFloat()), toDeskY(height.toFloat()), picture) }
        canvas.restore()
        pointer.draw(canvas, transform.toViewX(pointerX), transform.toViewY(pointerY), transform.scale)
    }

    private fun moved() {
        session?.move(pointerX.toInt(), pointerY.toInt())
        invalidate()
    }

    override fun point(x: Float, y: Float) {
        pointerX = transform.toDeskX(x); pointerY = transform.toDeskY(y)
        moved()
    }

    override fun nudge(dx: Float, dy: Float) {
        val tiles = tiles ?: return
        pointerX = (pointerX + dx * 1.2f / transform.scale).coerceIn(0f, tiles.width - 1f)
        pointerY = (pointerY + dy * 1.2f / transform.scale).coerceIn(0f, tiles.height - 1f)
        transform.follow(pointerX, pointerY, 48 * density)
        moved()
    }

    override fun button(button: Int, down: Boolean) {
        if (down) sticky.begin()
        session?.button(button, down)
        if (!down) sticky.end()
    }

    override fun wheel(vertical: Boolean, units: Int) {
        sticky.begin()
        session?.wheel(vertical, units)
        sticky.end()
    }

    override fun zoom(factor: Float, x: Float, y: Float) {
        transform.zoom(factor, x, y)
        fitted(transform.fitted)
        invalidate()
    }

    override fun pan(dx: Float, dy: Float) {
        transform.pan(dx, dy)
        invalidate()
    }

    override fun held() {
        performHapticFeedback(HapticFeedbackConstants.LONG_PRESS)
    }

    override fun onTouchEvent(event: MotionEvent): Boolean {
        if (event.getToolType(0) == MotionEvent.TOOL_TYPE_MOUSE) return mouse(event)
        val lifted = when (event.actionMasked) {
            MotionEvent.ACTION_POINTER_UP, MotionEvent.ACTION_UP -> event.actionIndex
            else -> -1
        }
        val fingers = (0 until event.pointerCount).filter { it != lifted }
            .map { Gestures.Finger(event.getPointerId(it), event.getX(it), event.getY(it)) }
        when (event.actionMasked) {
            MotionEvent.ACTION_DOWN, MotionEvent.ACTION_POINTER_DOWN -> gestures.down(fingers, event.eventTime)
            MotionEvent.ACTION_MOVE -> gestures.move(fingers, event.eventTime)
            MotionEvent.ACTION_UP, MotionEvent.ACTION_POINTER_UP -> gestures.up(fingers.size, event.eventTime)
            MotionEvent.ACTION_CANCEL -> gestures.cancel()
        }
        removeCallbacks(tick)
        if (gestures.busy) postOnAnimation(tick)
        return true
    }

    override fun onGenericMotionEvent(event: MotionEvent): Boolean {
        if (event.isFromSource(InputDevice.SOURCE_CLASS_POINTER)) return mouse(event)
        return super.onGenericMotionEvent(event)
    }

    private fun mouse(event: MotionEvent): Boolean {
        if (event.actionMasked == MotionEvent.ACTION_SCROLL) {
            val v = event.getAxisValue(MotionEvent.AXIS_VSCROLL)
            val h = event.getAxisValue(MotionEvent.AXIS_HSCROLL)
            if (v != 0f) wheel(true, if (v > 0) 120 else -120)
            if (h != 0f) wheel(false, if (h > 0) 120 else -120)
            return true
        }
        point(event.x, event.y)
        val now = if (event.actionMasked == MotionEvent.ACTION_CANCEL) 0 else event.buttonState
        listOf(MotionEvent.BUTTON_PRIMARY, MotionEvent.BUTTON_TERTIARY, MotionEvent.BUTTON_SECONDARY)
            .forEachIndexed { button, bit ->
                if (now and bit != mouseButtons and bit) button(button, now and bit != 0)
            }
        mouseButtons = now
        return true
    }
}
