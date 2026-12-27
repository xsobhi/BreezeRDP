package io.github.xsobhi.breezerdp

import androidx.compose.ui.test.junit4.createEmptyComposeRule
import androidx.compose.ui.test.assertIsNotEnabled
import androidx.compose.ui.test.performClick
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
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
class ConnectTest {
    @get:Rule val rule = createEmptyComposeRule()
    private val stand = Stand(rule)
    private val sent get() = FakeNative.sent.toList()

    @After fun close() = stand.close()
    @Before fun clear() = FakeNative.reset()

    @Test fun aKnownComputerIsNotLookedAtFirst() {
        stand.desktop()
        assertTrue("open alex secret" in sent)
        assertFalse("probe" in sent)
    }

    @Test fun anUnknownComputerIsLookedAtAndAskedAboutBeforeThePasswordGoes() {
        FakeNative.known = false
        FakeNative.question = FakeNative.first
        val activity = stand.open()
        stand.signIn(activity)
        stand.until("the question") { activity.connect.stage is Stage.Asking }
        stand.idle()
        assertTrue(stand.shows("Do you trust this computer?") && stand.shows("Nobody has vouched"))
        assertFalse(sent.any { it.startsWith("open") })
        rule.mainClock.advanceTimeBy(1000)
        stand.press("Trust this computer")
        stand.until("the desktop") { activity.connect.stage == Stage.Live }
        assertEquals(listOf("probe", "answer true", "open alex secret"), sent.take(3))
    }

    @Test fun aYesTooSoonIsNotOne() {
        FakeNative.known = false
        FakeNative.question = FakeNative.changed
        val activity = stand.open()
        stand.signIn(activity)
        rule.mainClock.autoAdvance = false
        stand.until("the question") { rule.mainClock.advanceTimeByFrame(); activity.connect.stage is Stage.Asking }
        rule.mainClock.advanceTimeBy(500)
        stand.node("Trust this computer").assertIsNotEnabled().performClick()
        rule.mainClock.advanceTimeBy(500)
        assertFalse(sent.any { it.startsWith("answer") })
        rule.mainClock.autoAdvance = true
        stand.press("Do not connect")
        assertEquals("answer false", sent.last { it.startsWith("answer") })
        assertTrue(activity.isFinishing)
        assertFalse(sent.any { it.startsWith("open") })
    }

    @Test fun aWrongPasswordBringsTheSheetBackWithTheName() {
        FakeNative.events = ArrayDeque(listOf("closed Wrong user name or password."))
        val activity = stand.open(stand.office.copy(user = ""))
        stand.until("the sheet") { activity.connect.stage is Stage.SignIn }
        activity.connect.signIn("alex", "wrong", true)
        stand.until("the sheet again") { (activity.connect.stage as? Stage.SignIn)?.wrong != null }
        stand.idle()
        assertTrue(stand.shows("Wrong user name or password.") && stand.shows("alex"))
        assertTrue("the tick stays", activity.connect.keep)
        assertEquals("a password that does not open is not kept", "", Computers(stand.app).all().single().sealed)
        assertFalse(activity.isFinishing)
        FakeNative.say("size 1600 900")
        activity.connect.signIn("alex", "right", false)
        stand.until("the desktop") { activity.connect.stage == Stage.Live }
        assertTrue("open alex right" in sent)
    }

    @Test fun anotherCertificateThanTheTrustedOneLeadsToTheQuestion() {
        FakeNative.events = ArrayDeque(listOf("untrusted"))
        FakeNative.question = FakeNative.changed
        val activity = stand.open()
        stand.signIn(activity)
        stand.until("the question") { activity.connect.stage is Stage.Asking }
        stand.idle()
        assertTrue(stand.shows("Warning: the certificate has changed") && stand.shows("Do not connect"))
        assertEquals(1, sent.count { it.startsWith("open") })
        FakeNative.say("size 1600 900")
        activity.connect.answer(true)
        stand.until("the desktop") { activity.connect.stage == Stage.Live }
        assertEquals(2, sent.count { it == "open alex secret" })
    }

    @Test fun certificatesThatTakeTurnsDoNotTurnInCircles() {
        FakeNative.events = ArrayDeque(listOf("untrusted"))
        val activity = stand.open()
        stand.signIn(activity)
        stand.until("the end") { activity.connect.stage is Stage.Ended }
        assertEquals(1, sent.count { it.startsWith("open") })
    }

    @Test fun aLostLineKeepsThePictureAndOtherEndsSayWhy() {
        val activity = stand.desktop()
        FakeNative.say("reconnecting 2")
        stand.until("the pill") { activity.connect.stage == Stage.Reconnecting(2) }
        stand.idle()
        assertTrue(stand.shows("Reconnecting, try 2 of 3…"))
        FakeNative.say("changed")
        stand.until("the desktop again") { activity.connect.stage == Stage.Live }
        FakeNative.say("closed The computer cannot be reached.")
        stand.until("the end") { activity.connect.stage is Stage.Ended }
        stand.idle()
        assertTrue(stand.shows("The computer cannot be reached.") && stand.shows("Connect again"))
        // The password is gone by now: it is asked again.
        stand.press("Connect again")
        assertTrue(activity.connect.stage is Stage.SignIn)
    }

    @Test fun aDesktopNobodySeesIsNotSent() {
        val activity = stand.desktop()
        fun told() = sent.filter { it.startsWith("visible") }
        stand.background()
        assertEquals(listOf("visible false"), told())
        stand.front()
        assertEquals(listOf("visible false", "visible true"), told())
        FakeNative.say("closed The computer cannot be reached.")
        stand.until("the end") { activity.connect.stage is Stage.Ended }
        stand.background()
        stand.front()
        assertEquals("nothing after the end", 2, told().size)
    }

    @Test fun leavingWhileItLooksAnswersNo() {
        FakeNative.known = false
        FakeNative.question = FakeNative.first
        val activity = stand.open()
        stand.signIn(activity)
        activity.connect.cancel()
        stand.until("the answer") { sent.any { it.startsWith("answer") } }
        assertTrue("answer false" in sent && sent.none { it.startsWith("open") })
    }

    @Test fun passwordIsNotKeptUnlessTicked() {
        stand.desktop()
        assertEquals("", Computers(stand.app).all().single().sealed)
    }

    // No keystore here, as after a fingerprint was added: the key is void.
    @Test fun aLockedPasswordWithoutItsKeyIsAskedAgain() {
        val activity = stand.open(stand.office.copy(sealed = "b:AAAA"))
        assertEquals(Stage.SignIn(null), activity.connect.stage)
    }

    @Test fun whichEndsAskAgain() {
        assertTrue(aboutTheAccount("The computer refused the sign-in. Check the user name and password."))
        assertTrue(aboutTheAccount("The computer does not allow this account to sign in remotely."))
        assertFalse(aboutTheAccount("The computer cannot be reached."))
        assertTrue(wrongPassword("Wrong user name or password."))
        assertFalse(wrongPassword("The computer ended the sign-in. Check the user name and password."))
    }
}
