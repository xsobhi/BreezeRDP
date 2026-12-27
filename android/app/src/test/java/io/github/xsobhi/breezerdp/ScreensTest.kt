package io.github.xsobhi.breezerdp

import android.os.Environment
import android.os.ParcelFileDescriptor
import android.view.KeyEvent
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.test.hasContentDescription
import androidx.compose.ui.test.hasSetTextAction
import androidx.compose.ui.test.hasText
import androidx.compose.ui.test.junit4.createEmptyComposeRule
import androidx.compose.ui.test.performSemanticsAction
import androidx.compose.ui.test.performTextReplacement
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import org.robolectric.annotation.ConscryptMode
import java.io.File

@RunWith(RobolectricTestRunner::class)
@ConscryptMode(ConscryptMode.Mode.OFF)
@Config(sdk = [34], shadows = [FakeNative::class, FakeDescriptor::class], qualifiers = "w360dp-h780dp-xxhdpi")
class ScreensTest {
    @get:Rule val rule = createEmptyComposeRule()
    private val stand = Stand(rule)
    private val sent get() = FakeNative.sent

    @After fun close() = stand.close()
    @Before fun clear() = FakeNative.reset()

    /** Keys lie outside a sliding row's sight as often as not: they are pressed by name. */
    private fun key(words: String) {
        rule.onNode(hasContentDescription(words)).performSemanticsAction(SemanticsActions.OnClick)
        stand.idle()
    }

    private fun state(words: String) =
        rule.onNode(hasContentDescription(words)).fetchSemanticsNode().config.getOrElse(SemanticsProperties.StateDescription) { "" }

    @Test fun keysAndStickyReachTheComputer() {
        val activity = stand.desktop()
        assertTrue(sent.any { it.startsWith("resize ") && it.endsWith(" 150") })
        activity.showKeyboard(true)
        stand.idle()
        sent.clear()
        key("Ctrl")
        assertEquals("For the next key", state("Ctrl"))
        key("Esc")
        assertEquals("", state("Ctrl"))
        assertEquals(listOf("3 29 1", "3 1 1", "3 1 0", "3 29 0"), sent)
        key("Alt"); key("Alt")
        assertEquals("Locked", state("Alt"))
        key("Alt")
        key("Function keys and combinations")
        sent.clear()
        key("Alt+F4")
        assertEquals(listOf("3 56 1", "3 62 1", "3 62 0", "3 56 0"), sent)
        // Back closes the keyboard first, then it is Esc; it never disconnects.
        sent.clear()
        repeat(2) { activity.onBackPressedDispatcher.onBackPressed() }
        assertEquals(listOf("3 1 1", "3 1 0"), sent)
        assertFalse(activity.isFinishing)
        activity.dispatchKeyEvent(KeyEvent(KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_A))
        assertEquals("3 30 1", sent.last())
    }

    @Test fun typingIsReplayedOnce() {
        val activity = stand.desktop()
        activity.showKeyboard(true)
        val field = all(activity.window.decorView).filterIsInstance<TypeField>().single()
        sent.clear()
        field.text.append("مرح")
        field.text.replace(field.text.length - 3, field.text.length, "مرحبا") // a suggestion taken
        field.text.delete(field.text.length - 1, field.text.length)
        field.text.append("\n")
        assertEquals(listOf("type مرح false", "type با false", "3 14 1", "3 14 0", "3 28 1", "3 28 0"), sent)
    }

    @Test fun moreShowsTheLineAndChangesTheSizeAtOnce() {
        val activity = stand.desktop()
        activity.controls.more = true
        stand.idle()
        assertTrue(stand.shows("24 ms") && stand.shows("3.4 Mbit/s") && stand.shows("UDP") && stand.shows("H.264"))
        sent.clear()
        stand.press("1600 × 900")
        stand.press("125")
        assertEquals(listOf("resize 1600 900 150", "resize 1600 900 125"), sent.filter { it.startsWith("resize") })
        assertEquals(2 to 125, Computers(stand.app).all().single().run { size to scale })
        activity.disconnect()
        assertTrue("close" in sent && activity.isFinishing)
    }

    @Test fun aTapConnectsAndDeleteCanBeTakenBack() {
        val activity = stand.list(stand.office.copy(used = 5), stand.office.copy(id = "b", name = "Studio"))
        assertFalse("search is for long lists", stand.shows("Search"))
        stand.press("Options for Studio")
        stand.press("Delete")
        assertEquals(listOf("Office"), Computers(stand.app).all().map { it.title })
        stand.press("Undo")
        assertEquals(listOf("Office", "Studio"), Computers(stand.app).all().map { it.title }.sorted())
        stand.press("Studio")
        assertEquals("b", shadowOf(activity).nextStartedActivity.getStringExtra(DesktopActivity.COMPUTER))
    }

    @Test fun searchComesWithManyComputers() {
        stand.list(*Array(MANY) { stand.office.copy(id = "$it", name = "Room $it", used = 100L - it) })
        rule.onNode(hasSetTextAction() and hasText("Search")).performTextReplacement("room 6")
        stand.idle()
        assertTrue(stand.shows("Room 6") && !stand.shows("Room 5"))
    }

    @Test fun addingNeedsOnlyTheAddress() {
        stand.list()
        stand.press("Add computer")
        stand.press("Save")
        assertTrue(stand.shows("Enter the name or address of the computer."))
        rule.onNode(hasSetTextAction() and hasText("Address")).performTextReplacement("192.0.2.7:3390")
        stand.press("Save")
        val saved = Computers(stand.app).all().single()
        assertEquals("192.0.2.7" to 3390, saved.host to saved.port)
        assertTrue(stand.shows("192.0.2.7"))
    }

    @Test fun aDraftGuardsThePortAndTheKeptPassword() {
        val computer = stand.office.copy(port = 3390, sealed = "x")
        Draft(computer, false).run { port = "70000"; assertFalse(finish()); assertTrue(noPort && !noAddress) }
        Draft(computer, false).run { name = "Other"; assertTrue(finish()); assertEquals("x", computer.sealed) }
        // A port in the address wins over a field left as it was; another computer gets no old password.
        Draft(computer, false).run { address = "pc.example:3391"; assertTrue(finish()); assertEquals(3391 to "", computer.port to computer.sealed) }
    }

    @Test fun crashReportHasNoMessages() {
        val text = crashText(RuntimeException("alex at pc.example", IllegalStateException("secret")))
        assertTrue("IllegalStateException" in text && "ScreensTest" in text)
        assertTrue("pc.example" !in text && "secret" !in text)
        File(stand.app.filesDir, "crash.txt").writeText(text)
        stand.list()
        assertTrue(stand.shows("BreezeRDP stopped last time") && stand.shows("IllegalStateException"))
        assertFalse(File(stand.app.filesDir, "crash.txt").exists())
    }

    @Test fun anAddressSavedWithItsPortIsRepaired() {
        Computers(stand.app).save(Computer(host = "pc.example:3390", user = "alex"))
        val saved = Computers(stand.app).all().single()
        assertEquals("pc.example" to 3390, saved.host to saved.port)
    }

    // Android 9: files go into the app's own folder, which Robolectric has.
    @Test @Config(sdk = [28]) fun copiedFilesAreShownAndNothingHalfSavedStays() {
        val activity = stand.desktop()
        FakeNative.say("files")
        stand.until("the note") { activity.controls.notice != null }
        stand.idle()
        stand.press("report.pdf and 1 more were copied on the computer. Save them?")
        assertTrue(stand.shows("On the computer (2)") && stand.shows("photo.jpg"))
        stand.press("Save to phone")
        // The fake refuses the save: the file that was begun is removed.
        assertTrue("save 0" in sent)
        assertEquals(0, activity.getExternalFilesDir(Environment.DIRECTORY_DOWNLOADS)!!.list()!!.size)
    }

    @Test fun sharedFilesGoToTheSession() {
        val file = File.createTempFile("share", null).apply { deleteOnExit() }
        // Handed over before anybody signed in: they wait for the desktop.
        Shared.keep(listOf(Picked("a.txt", ParcelFileDescriptor.open(file, ParcelFileDescriptor.MODE_READ_ONLY))))
        stand.desktop()
        assertTrue("send a.txt" in sent)
        assertTrue(DesktopActivity.isOpen)
    }

    @Test @Config(sdk = [28]) fun copiedFoldersKeepTheirPlace() {
        Incoming(stand.app, "Folder/sub/a.txt").apply { file.close(); finish(true) }
        assertTrue(File(stand.app.getExternalFilesDir(Environment.DIRECTORY_DOWNLOADS), "Folder/sub/a.txt").isFile)
    }
}
