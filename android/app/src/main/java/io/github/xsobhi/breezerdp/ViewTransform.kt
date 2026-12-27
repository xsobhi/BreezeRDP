package io.github.xsobhi.breezerdp

import kotlin.math.max
import kotlin.math.min

/** Where the desktop is drawn: view = desktop * scale + offset. */
class ViewTransform {
    var viewW = 0f; private set
    /** Without what the keyboard covers. */
    var viewH = 0f; private set
    var deskW = 0f; private set
    var deskH = 0f; private set
    var scale = 1f; private set
    var x = 0f; private set
    var y = 0f; private set
    var fitted = true; private set
    private var whole = 0f

    // A desktop made for this screen, but for a rounded pixel or two, shows its pixels as they are.
    private val fitScale get() = min(viewW / deskW, whole / deskH).let { if (it in 1f..1.01f) 1f else it }
    /** [closer] leads to 100 %, or to 200 % where the whole desktop already shows at that. */
    val near get() = if (ready && fitScale >= 1f) 2f else 1f
    private val ready get() = viewW > 0 && viewH > 0 && deskW > 0 && deskH > 0

    fun desktop(w: Int, h: Int) {
        if (w.toFloat() == deskW && h.toFloat() == deskH) return
        deskW = w.toFloat(); deskH = h.toFloat()
        fit()
    }

    fun view(w: Int, h: Int) {
        viewW = w.toFloat(); whole = h.toFloat(); viewH = whole
        if (fitted) fit() else clamp()
    }

    /** The keyboard came or went: the scale stays. */
    fun visible(h: Int) {
        viewH = min(h.toFloat(), whole)
        clamp()
    }

    fun fit() {
        fitted = true
        if (!ready) return
        scale = fitScale
        clamp()
    }

    fun closer(px: Float, py: Float) {
        if (!ready) return
        fitted = false
        scale = near
        x = viewW / 2 - px; y = viewH / 2 - py
        clamp()
    }

    fun zoom(factor: Float, focusX: Float, focusY: Float) {
        if (!ready) return
        val next = (scale * factor).coerceIn(min(fitScale, 1f), max(4f, fitScale * 6))
        fitted = next == fitScale
        val ratio = next / scale
        x = focusX - (focusX - x) * ratio
        y = focusY - (focusY - y) * ratio
        scale = next
        clamp()
    }

    fun pan(dx: Float, dy: Float) {
        x += dx; y += dy
        clamp()
    }

    /** Scroll the view so that this desktop point is inside it. */
    fun follow(px: Float, py: Float, margin: Float) {
        if (!ready) return
        fun shift(at: Float, size: Float): Float {
            val m = min(margin, size / 4)
            return if (at < m) m - at else if (at > size - m) size - m - at else 0f
        }
        pan(shift(toViewX(px), viewW), shift(toViewY(py), viewH))
    }

    private fun clamp() {
        if (!ready) return
        fun axis(offset: Float, view: Float, content: Float) =
            if (content <= view) (view - content) / 2 else offset.coerceIn(view - content, 0f)
        x = axis(x, viewW, deskW * scale)
        y = axis(y, viewH, deskH * scale)
    }

    fun toViewX(px: Float) = px * scale + x
    fun toViewY(py: Float) = py * scale + y
    fun toDeskX(vx: Float) = ((vx - x) / scale).coerceIn(0f, max(0f, deskW - 1))
    fun toDeskY(vy: Float) = ((vy - y) / scale).coerceIn(0f, max(0f, deskH - 1))
}
