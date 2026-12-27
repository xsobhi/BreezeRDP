package io.github.xsobhi.breezerdp

import android.app.Activity
import android.content.Intent
import android.graphics.Bitmap
import android.graphics.Canvas
import android.os.Looper
import android.view.View
import android.view.ViewGroup
import android.view.WindowManager
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.test.assertIsEnabled
import androidx.compose.ui.test.hasContentDescription
import androidx.compose.ui.test.hasText
import androidx.compose.ui.test.junit4.ComposeTestRule
import androidx.compose.ui.test.onFirst
import androidx.compose.ui.test.performSemanticsAction
import androidx.core.graphics.Insets
import androidx.core.view.ViewCompat
import androidx.core.view.WindowInsetsCompat
import java.io.File
import java.util.concurrent.TimeUnit
import org.robolectric.Robolectric
import org.robolectric.RuntimeEnvironment
import org.robolectric.Shadows.shadowOf
import org.robolectric.android.controller.ActivityController
import org.robolectric.shadows.ShadowWindowManagerGlobal
import org.robolectric.util.ReflectionHelpers
import org.robolectric.util.ReflectionHelpers.ClassParameter

/** Drives the real activities over the pretended core. */
class Stand(private val rule: ComposeTestRule) {
    val app get() = RuntimeEnvironment.getApplication()
    private val opened = mutableListOf<ActivityController<*>>()
    val office = Computer(id = "office", name = "Office", host = "pc.example", user = "alex")

    /** Threads and the main looper take turns until both are quiet. */
    fun idle(rounds: Int = 6) = repeat(rounds) {
        Thread.sleep(25)
        shadowOf(Looper.getMainLooper()).idleFor(16, TimeUnit.MILLISECONDS) // a frame
        rule.waitForIdle()
    }

    fun until(what: String, true_: () -> Boolean) {
        repeat(400) { if (true_()) return; idle(1) }
        error("Never: $what")
    }

    fun list(vararg computers: Computer): ComputersActivity {
        computers.forEach(Computers(app)::save)
        return start(Robolectric.buildActivity(ComputersActivity::class.java))
    }

    fun open(computer: Computer = office): DesktopActivity {
        Computers(app).save(computer)
        val intent = Intent(app, DesktopActivity::class.java).putExtra(DesktopActivity.COMPUTER, computer.id)
        return start(Robolectric.buildActivity(DesktopActivity::class.java, intent))
    }

    private fun <A : Activity> start(activity: ActivityController<A>): A {
        // A phone is touched: nothing has the focus before somebody gives it.
        ReflectionHelpers.callStaticMethod<Unit>(ShadowWindowManagerGlobal::class.java, "setInTouchMode", ClassParameter.from(Boolean::class.java, true))
        opened += activity
        return activity.setup().get().also { idle() }
    }

    /** After each test: a window left open is laid out no more, and the next test would wait for it. */
    fun close() {
        opened.forEach { it.close() }
        opened.clear()
        shadowOf(Looper.getMainLooper()).idle()
    }

    fun background() { opened.last().pause().stop() }
    fun front() { opened.last().start().resume() }

    fun signIn(activity: DesktopActivity) {
        until("the sheet asks") { activity.connect.stage is Stage.SignIn }
        activity.connect.signIn("alex", "secret", false)
    }

    /** Signed in, with the picture there. */
    fun desktop(computer: Computer = office): DesktopActivity {
        val activity = open(computer)
        signIn(activity)
        until("the desktop shows") { activity.connect.stage == Stage.Live && FakeNative.events.isEmpty() }
        idle()
        return activity
    }

    fun node(words: String) = rule.onAllNodes(hasText(words) or hasContentDescription(words)).onFirst()

    fun press(words: String) {
        // Not by touch: without real drawing Compose does not know where the parts of a sheet are.
        node(words).assertIsEnabled().performSemanticsAction(SemanticsActions.OnClick)
        idle()
    }

    fun shows(words: String) = rule.onAllNodes(hasText(words, substring = true) or hasContentDescription(words)).fetchSemanticsNodes().isNotEmpty()

    /** The phone's keyboard comes up, [height] pixels high; 0: it goes. */
    fun keyboard(activity: DesktopActivity, height: Int) {
        val insets = WindowInsetsCompat.Builder().setInsets(WindowInsetsCompat.Type.ime(), Insets.of(0, 0, 0, height))
            .setVisible(WindowInsetsCompat.Type.ime(), height > 0).build()
        ViewCompat.dispatchApplyWindowInsets(activity.window.decorView, insets)
        idle()
    }

    /** Every window there is; the class that knows them is hidden. */
    private fun windows(): List<View> = Class.forName("android.view.WindowManagerGlobal").run {
        val all = getMethod("getInstance").invoke(null)
        (getDeclaredField("mViews").apply { isAccessible = true }.get(all) as List<*>).filterIsInstance<View>()
    }

    /** All windows as they lie over each other. */
    fun picture(activity: Activity): Bitmap {
        val screen = activity.window.decorView
        val picture = Bitmap.createBitmap(screen.width, screen.height, Bitmap.Config.ARGB_8888)
        val canvas = Canvas(picture)
        (listOf(screen) + windows().filter { it !== screen && it.isShown }).forEach {
            val at = it.layoutParams as? WindowManager.LayoutParams
            canvas.save()
            if (at != null && at.width != ViewGroup.LayoutParams.MATCH_PARENT && it.width < screen.width) canvas.translate(at.x.toFloat(), at.y.toFloat())
            it.draw(Canvas(Bitmap.createBitmap(it.width, it.height, Bitmap.Config.ARGB_8888))) // Compose renews its layers after a drawing
            it.draw(canvas)
            canvas.restore()
        }
        return picture
    }

    fun shot(name: String, activity: Activity) {
        val folder = System.getProperty("breeze.shots") ?: return
        File(folder, "$name.png").outputStream().use { picture(activity).compress(Bitmap.CompressFormat.PNG, 100, it) }
    }
}

fun all(view: View): List<View> =
    listOf(view) + ((view as? ViewGroup)?.let { g -> (0 until g.childCount).flatMap { all(g.getChildAt(it)) } } ?: emptyList())

fun Bitmap.pixels() = IntArray(width * height).also { getPixels(it, 0, width, 0, 0, width, height) }
