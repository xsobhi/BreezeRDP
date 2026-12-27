package io.github.xsobhi.breezerdp

import android.graphics.Bitmap
import android.graphics.Canvas
import android.graphics.Color
import android.graphics.drawable.AdaptiveIconDrawable
import androidx.compose.ui.test.junit4.createEmptyComposeRule
import org.junit.After
import org.junit.Assume.assumeTrue
import org.junit.Before
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.Config
import org.robolectric.annotation.ConscryptMode
import java.io.File

/** Pictures of every screen, for eyes. Only with -Pbreeze.shots=<folder>. */
@RunWith(RobolectricTestRunner::class)
@ConscryptMode(ConscryptMode.Mode.OFF)
// Robolectric gives the first field the focus, as on a computer without a touch screen; a phone does not.
@Config(sdk = [34], shadows = [FakeNative::class, FakeDescriptor::class], qualifiers = "w392dp-h850dp-xhdpi")
class ShotsTest {
    @get:Rule val rule = createEmptyComposeRule()
    private val stand = Stand(rule)
    private val many = listOf(
        "Office" to "pc.example", "Studio" to "192.0.2.14", "Media server" to "media.example", "" to "192.0.2.77",
        "Workshop" to "workshop.example", "Laptop" to "192.0.2.31", "Reception desk, second floor" to "desk-2.reception.example",
        "Build box" to "build.example", "Archive" to "192.0.2.200",
    ).mapIndexed { i, (name, host) ->
        Computer("$i", name, host, user = "alex", used = if (i > 6) 0 else System.currentTimeMillis() - (i * i * 5L + 2) * 3_600_000L)
    }

    @After fun close() = stand.close()
    @Before fun clear() {
        assumeTrue(System.getProperty("breeze.shots") != null)
        FakeNative.reset()
    }

    private fun lists(name: String) {
        val empty = stand.list()
        stand.shot("$name-1-empty", empty)
        stand.close()
        val one = stand.list(many[0])
        stand.shot("$name-2-one", one)
        stand.close()
        val list = stand.list(*many.toTypedArray())
        stand.shot("$name-3-many", list)
        stand.press("Options for Studio")
        stand.shot("$name-4-menu", list)
        stand.press("Edit")
        stand.shot("$name-5-edit", list)
        stand.close()
    }

    private fun signing(name: String) {
        FakeNative.known = false
        FakeNative.question = FakeNative.first
        val activity = stand.open()
        stand.until("the sheet") { activity.connect.stage is Stage.SignIn }
        stand.shot("$name-6-signin", activity)
        stand.signIn(activity)
        stand.until("the question") { activity.connect.stage is Stage.Asking }
        stand.idle(); rule.mainClock.advanceTimeBy(1000); stand.idle()
        stand.shot("$name-7-certificate", activity)
        activity.connect.cancel()
        FakeNative.question = FakeNative.changed
        activity.connect.start()
        stand.signIn(activity)
        stand.until("the question") { activity.connect.stage is Stage.Asking }
        stand.idle(); rule.mainClock.advanceTimeBy(1000); stand.idle()
        stand.shot("$name-8-changed", activity)
        FakeNative.events = ArrayDeque()
        activity.connect.answer(true)
        stand.idle()
        stand.shot("$name-9-connecting", activity)
        FakeNative.say("closed Wrong user name or password.")
        stand.until("the sheet again") { activity.connect.stage is Stage.SignIn }
        stand.idle()
        stand.shot("$name-10-wrong", activity)
        stand.close()
    }

    private fun desktop(name: String, keyboard: Int) {
        // "This screen", as it is set at first.
        stand.app.resources.displayMetrics.run { Picture.width = widthPixels; Picture.height = heightPixels }
        FakeNative.events = ArrayDeque(listOf("size ${Picture.width} ${Picture.height}", "changed"))
        val activity = stand.desktop()
        stand.shot("$name-11-hint", activity)
        stand.press("Open the controls")
        stand.shot("$name-12-pill", activity)
        activity.showKeyboard(true)
        stand.keyboard(activity, keyboard)
        activity.tap(Scan.CTRL); activity.tap(Scan.SHIFT); activity.tap(Scan.SHIFT)
        stand.idle()
        stand.shot("$name-13-keyboard", activity)
        activity.showKeyboard(false)
        stand.keyboard(activity, 0)
        activity.controls.unfold(false)
        stand.idle()
        stand.shot("$name-14-folded", activity)
        activity.controls.more = true
        stand.idle()
        stand.shot("$name-15-more", activity)
        activity.controls.more = false
        FakeNative.say("files")
        stand.until("the note") { activity.controls.notice != null }
        stand.idle()
        stand.shot("$name-16-copied", activity)
        activity.controls.notice = null
        activity.controls.move(Dock(Edge.RIGHT, 0.7f)); activity.controls.unfold(true)
        FakeNative.say("reconnecting 1")
        stand.until("the pill") { activity.connect.stage is Stage.Reconnecting }
        stand.idle()
        stand.shot("$name-17-reconnecting", activity)
        FakeNative.say("closed The computer cannot be reached. Is it switched on?")
        stand.until("the end") { activity.connect.stage is Stage.Ended }
        stand.idle()
        stand.shot("$name-18-ended", activity)
        stand.close()
    }

    private fun screens(name: String, keyboard: Int) { lists(name); signing(name); FakeNative.reset(); desktop(name, keyboard) }

    @Test @Config(sdk = [34]) fun launcherIcon() {
        val icon = stand.app.getDrawable(R.mipmap.icon) as AdaptiveIconDrawable
        listOf("icon" to icon, "icon-mono" to icon.monochrome!!).forEach { (name, drawable) ->
            val picture = Bitmap.createBitmap(432, 432, Bitmap.Config.ARGB_8888)
            val canvas = Canvas(picture)
            canvas.drawColor(Color.LTGRAY)
            drawable.setBounds(0, 0, 432, 432)
            drawable.draw(canvas)
            File(System.getProperty("breeze.shots")!!, "$name-0.png").outputStream().use { picture.compress(Bitmap.CompressFormat.PNG, 100, it) }
        }
    }

    @Test fun light() = screens("light", 560)
    @Test @Config(qualifiers = "w392dp-h850dp-night-xhdpi") fun dark() = screens("dark", 560)
    @Test @Config(qualifiers = "w850dp-h392dp-land-night-xhdpi") fun landscape() = screens("land", 360)
    @Test @Config(qualifiers = "w320dp-h568dp-xhdpi") fun small() = screens("small", 420)
    @Test @Config(qualifiers = "ar-ldrtl-w392dp-h850dp-xhdpi") fun arabic() = screens("rtl", 560)
    @Test @Config(qualifiers = "w1024dp-h768dp-land-mdpi") fun tablet() = screens("tablet", 300)
    @Test fun largeType() {
        RuntimeEnvironment.setFontScale(2f)
        screens("large", 560)
    }
}
