package io.github.xsobhi.breezerdp

import android.app.Activity
import android.app.AlertDialog
import android.graphics.Bitmap
import android.graphics.Canvas
import android.graphics.Color
import android.os.Looper
import android.os.ParcelFileDescriptor
import android.view.KeyEvent
import android.view.View
import android.view.ViewGroup
import android.widget.Button
import android.widget.TextView
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import org.robolectric.annotation.ConscryptMode
import org.robolectric.annotation.Implementation
import org.robolectric.annotation.Implements
import org.robolectric.shadows.ShadowDialog
import org.robolectric.shadows.ShadowParcelFileDescriptor
import java.io.File

/** The core, pretended: the screens run without the Rust library. */
@Implements(Native::class)
class FakeNative {
    companion object {
        val sent = mutableListOf<String>()
        @Volatile var events = ArrayDeque<String>()
        @Volatile var current = 0L
    }

    @Implementation fun probe(host: String, port: Int, trusted: String): Array<String>? = null

    @Implementation fun open(host: String, port: Int, user: String, domain: String, password: String, profile: Int, trusted: String) = ++current

    @Implementation fun event(handle: Long, waitMs: Int): String? {
        // The threads of earlier tests end, and take nothing from this one.
        if (handle != current) return "closed "
        synchronized(sent) { events.removeFirstOrNull() }?.let { return it }
        Thread.sleep(20)
        return null
    }

    @Implementation fun draw(handle: Long, bitmap: Bitmap, whole: Boolean): Boolean {
        val canvas = Canvas(bitmap)
        canvas.drawColor(Color.rgb(25, 77, 181))
        canvas.drawRect(300f, 200f, 900f, 600f, android.graphics.Paint().apply { color = Color.WHITE })
        return true
    }

    @Implementation fun input(handle: Long, kind: Int, a: Int, b: Int) { sent += "$kind $a $b" }
    @Implementation fun type(handle: Long, typed: String, keys: Boolean) { sent += "type $typed $keys" }
    @Implementation fun resize(handle: Long, width: Int, height: Int, scale: Int) { sent += "resize $width $height $scale" }
    @Implementation fun reconnect(handle: Long) {}
    @Implementation fun setClipboard(handle: Long, copied: String) {}
    @Implementation fun takeClipboard(handle: Long) = ""
    @Implementation fun sendFiles(handle: Long, names: Array<String>, fds: IntArray): Boolean {
        sent += "send ${names.joinToString()}"
        return true
    }
    @Implementation fun remoteFiles(handle: Long) = arrayOf("report.pdf", "1200", "photo.jpg", "")
    @Implementation fun saveFile(handle: Long, index: Int, fd: Int): Boolean { sent += "save $index"; return false }
    @Implementation fun stopSaving(handle: Long) {}
    @Implementation fun close(handle: Long) { sent += "close" }
    @Implementation fun free(handle: Long) {}
}

// The real detachFd needs internals that the desktop's Java does not have.
@Implements(ParcelFileDescriptor::class)
class FakeDescriptor : ShadowParcelFileDescriptor() {
    @Implementation fun detachFd() = 7
}

@RunWith(RobolectricTestRunner::class)
@ConscryptMode(ConscryptMode.Mode.OFF)
@Config(sdk = [34], shadows = [FakeNative::class, FakeDescriptor::class], qualifiers = "w360dp-h780dp-xxhdpi")
class ScreensTest {
    private val shots = System.getProperty("breeze.shots")

    @Before fun clear() {
        FakeNative.sent.clear()
        FakeNative.current++ // before the events: threads of earlier tests must not take them
        FakeNative.events = ArrayDeque(listOf("size 1600 900", "changed"))
    }

    private fun idle() {
        repeat(10) { Thread.sleep(30); shadowOf(Looper.getMainLooper()).idle() }
    }

    private fun all(view: View): List<View> =
        listOf(view) + ((view as? ViewGroup)?.let { g -> (0 until g.childCount).flatMap { all(g.getChildAt(it)) } } ?: emptyList())

    private fun press(activity: Activity, text: String) {
        all(activity.window.decorView).filterIsInstance<Button>().first { it.text.toString() == text }.performClick()
        idle()
    }

    private fun shot(name: String, view: View) {
        val folder = shots ?: return
        val picture = Bitmap.createBitmap(view.width, view.height, Bitmap.Config.ARGB_8888)
        view.draw(Canvas(picture))
        File(folder, "$name.png").outputStream().use { picture.compress(Bitmap.CompressFormat.PNG, 100, it) }
    }

    private fun desktop(): DesktopActivity {
        val computer = Computer(name = "Office", host = "pc.example", user = "alex")
        Target.next = Target(computer, "secret")
        val activity = Robolectric.buildActivity(DesktopActivity::class.java).setup().get()
        // The events come on a thread of their own, slow under emulation.
        repeat(100) { if (FakeNative.events.isNotEmpty()) Thread.sleep(50) }
        idle()
        assertTrue(all(activity.window.decorView).filterIsInstance<TextView>()
            .none { it.text.toString() == "Connecting…" && it.visibility == View.VISIBLE })
        return activity
    }

    private fun screens(prefix: String) {
        Computers(RuntimeEnvironment.getApplication()).save(Computer(name = "Office", host = "pc.example", user = "alex"))
        val list = Robolectric.buildActivity(ComputersActivity::class.java).setup().get()
        idle()
        shot("$prefix-computers", list.window.decorView)
        press(list, "Add computer")
        shot("$prefix-add", ShadowDialog.getLatestDialog().window!!.decorView)
        val desktop = desktop()
        shot("$prefix-desktop", desktop.window.decorView)
        press(desktop, "Keyboard")
        shot("$prefix-keys", desktop.window.decorView)
    }

    @Test fun portrait() = screens("portrait")

    @Test @Config(qualifiers = "w780dp-h360dp-land-xhdpi") fun landscape() = screens("landscape")

    @Test @Config(qualifiers = "w320dp-h520dp-xhdpi") fun smallPhone() = screens("small")

    @Test fun keysAndStickyReachTheComputer() {
        val activity = desktop()
        assertTrue(FakeNative.sent.any { it.startsWith("resize ") && it.endsWith(" 150") })
        FakeNative.sent.clear()
        press(activity, "Keyboard")
        press(activity, "Ctrl")
        press(activity, "Esc")
        assertEquals(listOf("3 29 1", "3 1 1", "3 1 0", "3 29 0"), FakeNative.sent)
        FakeNative.sent.clear()
        press(activity, "Alt+F4")
        assertEquals(listOf("3 56 1", "3 62 1", "3 62 0", "3 56 0"), FakeNative.sent)
        // Back closes the keyboard first, then it is Esc; it never disconnects.
        FakeNative.sent.clear()
        activity.onBackPressed()
        activity.onBackPressed()
        assertEquals(listOf("3 1 1", "3 1 0"), FakeNative.sent)
        assertTrue(!activity.isFinishing)
        activity.dispatchKeyEvent(KeyEvent(KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_A))
        assertEquals("3 30 1", FakeNative.sent.last())
    }

    @Test fun typingIsReplayedOnce() {
        val activity = desktop()
        press(activity, "Keyboard")
        val field = all(activity.window.decorView).filterIsInstance<TypeField>().single()
        FakeNative.sent.clear()
        field.text.append("مرح")
        field.text.replace(field.text.length - 3, field.text.length, "مرحبا") // a suggestion taken
        field.text.delete(field.text.length - 1, field.text.length)
        field.text.append("\n")
        assertEquals(listOf("type مرح false", "type با false", "3 14 1", "3 14 0", "3 28 1", "3 28 0"), FakeNative.sent)
    }

    @Test fun crashReportHasNoMessages() {
        val text = crashText(RuntimeException("alex at pc.example", IllegalStateException("secret")))
        assertTrue("IllegalStateException" in text && "ScreensTest" in text)
        assertTrue("pc.example" !in text && "secret" !in text)
    }

    @Test fun anAddressSavedWithItsPortIsRepaired() {
        val app = RuntimeEnvironment.getApplication()
        Computers(app).save(Computer(host = "pc.example:3390", user = "alex"))
        val saved = Computers(app).all().single()
        assertEquals("pc.example" to 3390, saved.host to saved.port)
    }

    @Test fun passwordIsNotKeptUnlessTicked() {
        val app = RuntimeEnvironment.getApplication()
        Computers(app).save(Computer(host = "pc.example", user = "alex"))
        val list = Robolectric.buildActivity(ComputersActivity::class.java).setup().get()
        idle()
        all(list.window.decorView).filterIsInstance<TextView>().first { it.text == "pc.example" }.let { (it.parent as View).performClick() }
        val dialog = ShadowDialog.getLatestDialog() as AlertDialog
        all(dialog.window!!.decorView).filterIsInstance<android.widget.EditText>().single().setText("hunter2")
        dialog.getButton(AlertDialog.BUTTON_POSITIVE).performClick()
        idle()
        assertEquals("", Computers(app).all().single().sealed)
    }

    // Android 9: files go into the app's own folder, which Robolectric has.
    @Test @Config(sdk = [28]) fun copiedFilesAreShownAndNothingHalfSavedStays() {
        val activity = desktop()
        synchronized(FakeNative.sent) { FakeNative.events.add("files") }
        idle()
        val dialog = ShadowDialog.getLatestDialog() as AlertDialog
        assertTrue(all(dialog.window!!.decorView).filterIsInstance<TextView>().any { "report.pdf" in it.text })
        dialog.getButton(AlertDialog.BUTTON_POSITIVE).performClick()
        idle()
        // The fake refuses the save: the file that was begun is removed.
        assertTrue("save 0" in FakeNative.sent)
        assertEquals(0, activity.getExternalFilesDir(android.os.Environment.DIRECTORY_DOWNLOADS)!!.list()!!.size)
    }

    @Test fun sharedFilesGoToTheSession() {
        val file = File.createTempFile("share", null).apply { deleteOnExit() }
        Shared.keep(listOf(Picked("a.txt", ParcelFileDescriptor.open(file, ParcelFileDescriptor.MODE_READ_ONLY))))
        desktop()
        assertTrue("send a.txt" in FakeNative.sent)
    }

    // No keystore here, as after a fingerprint was added: the key is void.
    @Test fun aLockedPasswordWithoutItsKeyIsAskedAgain() {
        val app = RuntimeEnvironment.getApplication()
        Computers(app).save(Computer(host = "pc.example", user = "alex", sealed = "b:AAAA"))
        val list = Robolectric.buildActivity(ComputersActivity::class.java).setup().get()
        idle()
        all(list.window.decorView).filterIsInstance<TextView>().first { it.text == "pc.example" }.let { (it.parent as View).performClick() }
        val dialog = ShadowDialog.getLatestDialog() as AlertDialog
        assertEquals(1, all(dialog.window!!.decorView).filterIsInstance<android.widget.EditText>().size)
    }

    @Test @Config(sdk = [28]) fun copiedFoldersKeepTheirPlace() {
        val app = RuntimeEnvironment.getApplication()
        Incoming(app, "Folder/sub/a.txt").apply { file.close(); finish(true) }
        assertTrue(File(app.getExternalFilesDir(android.os.Environment.DIRECTORY_DOWNLOADS), "Folder/sub/a.txt").isFile)
    }
}
