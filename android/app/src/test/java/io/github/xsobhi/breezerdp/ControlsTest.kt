package io.github.xsobhi.breezerdp

import android.graphics.Bitmap
import android.graphics.Canvas
import android.graphics.Rect
import android.os.SystemClock
import android.view.MotionEvent
import android.view.View
import androidx.compose.ui.test.junit4.createEmptyComposeRule
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Assume.assumeTrue
import org.junit.Before
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.ConscryptMode

@RunWith(RobolectricTestRunner::class)
@ConscryptMode(ConscryptMode.Mode.OFF)
@Config(sdk = [34], shadows = [FakeNative::class, FakeDescriptor::class], qualifiers = "w360dp-h780dp-xxhdpi")
class ControlsTest {
    @get:Rule val rule = createEmptyComposeRule()
    private val stand = Stand(rule)

    @After fun close() = stand.close()
    @Before fun clear() = FakeNative.reset()

    private fun touch(view: View, x: Float, y: Float) {
        val now = SystemClock.uptimeMillis()
        listOf(MotionEvent.ACTION_DOWN, MotionEvent.ACTION_UP).forEach { action ->
            MotionEvent.obtain(now, now, action, x, y, 0).also { view.dispatchTouchEvent(it); it.recycle() }
        }
    }

    /** Opened and folded again, as in the owner's report. */
    private fun folded(): DesktopActivity {
        val activity = stand.desktop()
        stand.press("Open the controls")
        assertTrue(stand.shows("Zoom in"))
        stand.press("Close the controls")
        return activity
    }

    private fun handle() = stand.node("Open the controls").fetchSemanticsNode().boundsInRoot.run { Rect(left.toInt(), top.toInt(), right.toInt(), bottom.toInt()) }

    @Test fun foldedControlsLeaveTheDesktopToTheFingers() {
        val activity = folded()
        val screen = activity.window.decorView
        val handle = handle()
        assertEquals(48 * 3, handle.width())
        assertEquals(28 * 3, handle.height())
        val places = (10 until screen.width step 97).flatMap { x -> (4 until screen.height step 90).map { x to it } } +
            // Right beside the handle, where Compose would widen a small button.
            listOf(handle.centerX() to handle.bottom + 3, handle.left - 3 to handle.centerY(), handle.right + 3 to handle.centerY())
        for ((x, y) in places) {
            if (handle.contains(x, y)) continue
            FakeNative.sent.clear()
            touch(screen, x.toFloat(), y.toFloat())
            assertTrue("a tap at $x, $y is held back", "1 0 1" in FakeNative.sent)
        }
        FakeNative.sent.clear()
        touch(screen, handle.exactCenterX(), handle.exactCenterY())
        assertTrue("the handle takes its own tap", FakeNative.sent.isEmpty())
    }

    /** Needs real drawing: only with -Pbreeze.shots. */
    @Test fun foldedControlsCoverNothingButTheHandle() {
        assumeTrue(System.getProperty("breeze.shots") != null)
        val activity = folded()
        val got = stand.picture(activity)
        val bare = Bitmap.createBitmap(got.width, got.height, Bitmap.Config.ARGB_8888).also { activity.view.draw(Canvas(it)) }
        val covered = Rect()
        val one = got.pixels(); val other = bare.pixels()
        for (i in one.indices) if (one[i] != other[i]) covered.union(i % got.width, i / got.width, i % got.width + 1, i / got.width + 1)
        val handle = handle()
        assertTrue("$covered is more than $handle", !covered.isEmpty && handle.contains(covered))
    }

    @Test fun thePillFoldsItselfButNotUnderTheKeyboard() {
        val activity = stand.desktop()
        stand.press("Open the controls")
        rule.mainClock.advanceTimeBy(FOLDS_AFTER - 1500)
        stand.press("Zoom in") // a use starts the time again
        rule.mainClock.advanceTimeBy(FOLDS_AFTER - 500)
        assertTrue(activity.controls.open)
        rule.mainClock.advanceTimeBy(1000)
        assertFalse(activity.controls.open)

        stand.press("Open the controls")
        stand.press("Keyboard")
        rule.mainClock.advanceTimeBy(FOLDS_AFTER * 3)
        assertTrue(activity.controls.open && activity.controls.keyboard)
        // Back closes all of it, and never the session.
        activity.onBackPressedDispatcher.onBackPressed()
        assertFalse(activity.controls.open || activity.controls.keyboard || activity.isFinishing)
    }

    @Test fun theHandleKeepsItsEdgeAndPlace() {
        val activity = stand.desktop()
        activity.controls.move(Dock(Edge.LEFT, 0.25f))
        activity.controls.keep()
        stand.idle()
        val handle = handle()
        assertEquals(0, handle.left)
        assertEquals(28 * 3, handle.width())
        assertEquals(Dock(Edge.LEFT, 0.25f), Controls(activity.getSharedPreferences("controls", 0)).dock)
    }

    @Test fun theNearestEdgeTakesTheHandle() {
        assertEquals(Dock(Edge.TOP, 0.5f), Dock.near(500f, 90f, 1000f, 2000f))
        assertEquals(Dock(Edge.BOTTOM, 0.3f), Dock.near(300f, 1900f, 1000f, 2000f))
        assertEquals(Dock(Edge.LEFT, 0.5f), Dock.near(20f, 1000f, 1000f, 2000f))
        assertEquals(Dock(Edge.RIGHT, 0.6f), Dock.near(1100f, 1200f, 1000f, 2000f)) // pulled past the edge
    }

    @Test fun manyChangesAreReadOncePerFrame() {
        val activity = stand.desktop()
        FakeNative.sent.clear()
        FakeNative.dirty = intArrayOf(10, 10, 20, 20)
        repeat(50) { activity.changed() }
        assertFalse("not before the frame", "dirty" in FakeNative.sent)
        stand.idle()
        assertEquals(listOf("dirty", "copy 10 10 20 20"), FakeNative.sent)
        // Nothing changed: nothing is read, copied or drawn.
        stand.idle()
        assertEquals(2, FakeNative.sent.size)
    }

    @Test fun thePictureStaysAboveTheKeyboard() {
        FakeNative.events = ArrayDeque(listOf("size 1600 2400", "changed"))
        val activity = stand.desktop()
        activity.view.zoomed(true)
        val transform = activity.view.transform
        val before = transform.viewH
        activity.view.point(500f, before - 20f)
        val typedAt = transform.toDeskY(before - 20f)
        activity.showKeyboard(true)
        stand.keyboard(activity, 900)
        assertTrue(transform.viewH < before - 900)
        assertTrue("he sees what he types", transform.toViewY(typedAt) in 0f..transform.viewH)
        stand.keyboard(activity, 0)
        assertFalse("closed with the phone's own button", activity.controls.keyboard)
        assertEquals(before, transform.viewH, 0f)
    }
}
