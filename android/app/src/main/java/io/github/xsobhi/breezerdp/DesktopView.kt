package io.github.xsobhi.breezerdp

import android.content.Context
import android.graphics.Bitmap
import android.graphics.Canvas
import android.graphics.Color
import android.graphics.Matrix
import android.graphics.Paint
import android.graphics.Path
import android.os.SystemClock
import android.view.HapticFeedbackConstants
import android.view.InputDevice
import android.view.MotionEvent
import android.view.View

/** The picture, the pointer, and everything fingers and a mouse do on it. */
class DesktopView(context: Context, private val sticky: Sticky) : View(context), Gestures.Actions {
    var session: Session? = null
    override var trackpad = false
    val transform = ViewTransform()
    private var bitmap: Bitmap? = null
    private val gestures = Gestures(resources.displayMetrics.density, this)
    private val matrix = Matrix()
    private val smooth = Paint(Paint.FILTER_BITMAP_FLAG)
    private val fill = Paint(Paint.ANTI_ALIAS_FLAG).apply { color = Color.WHITE }
    private val edge = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        color = Color.BLACK; style = Paint.Style.STROKE; strokeWidth = context.dp(1).toFloat()
    }
    private val arrow = Path().apply {
        val u = context.dp(1).toFloat()
        lineTo(0f, 17 * u); lineTo(4 * u, 13 * u); lineTo(7 * u, 19 * u)
        lineTo(10 * u, 18 * u); lineTo(7 * u, 12 * u); lineTo(12 * u, 12 * u); close()
    }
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
    }

    fun show(next: Bitmap) {
        if (bitmap == null) {
            pointerX = next.width / 2f; pointerY = next.height / 2f
        }
        bitmap = next
        transform.desktop(next.width, next.height)
        pointerX = pointerX.coerceIn(0f, next.width - 1f)
        pointerY = pointerY.coerceIn(0f, next.height - 1f)
        invalidate()
    }

    override fun onSizeChanged(w: Int, h: Int, oldW: Int, oldH: Int) {
        transform.view(w, h)
        if (w == oldW && h < oldH) transform.follow(pointerX, pointerY, context.dp(48).toFloat())
    }

    override fun onDraw(canvas: Canvas) {
        canvas.drawColor(Color.BLACK)
        val picture = bitmap ?: return
        matrix.setScale(transform.scale, transform.scale)
        matrix.postTranslate(transform.x, transform.y)
        canvas.drawBitmap(picture, matrix, smooth)
        canvas.save()
        canvas.translate(transform.toViewX(pointerX), transform.toViewY(pointerY))
        canvas.drawPath(arrow, fill)
        canvas.drawPath(arrow, edge)
        canvas.restore()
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
        val picture = bitmap ?: return
        pointerX = (pointerX + dx * 1.2f / transform.scale).coerceIn(0f, picture.width - 1f)
        pointerY = (pointerY + dy * 1.2f / transform.scale).coerceIn(0f, picture.height - 1f)
        transform.follow(pointerX, pointerY, context.dp(48).toFloat())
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
