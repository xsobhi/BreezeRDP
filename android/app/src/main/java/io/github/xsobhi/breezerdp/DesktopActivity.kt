package io.github.xsobhi.breezerdp

import android.content.Intent
import android.content.res.Configuration
import android.net.ConnectivityManager
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.os.SystemClock
import android.view.KeyEvent
import android.view.WindowManager
import androidx.activity.ComponentActivity
import androidx.activity.addCallback
import androidx.activity.enableEdgeToEdge
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue

/** One computer: signing in, its desktop, and everything over it. */
class DesktopActivity : ComponentActivity(), Session.Listener, Desk {
    /** A copy for each change he makes here, so that the screen sees it. */
    var computer by mutableStateOf(Computer())
        private set
    lateinit var connect: Connect
        private set
    val controls by lazy { Controls(getSharedPreferences("controls", MODE_PRIVATE)) }
    val transfers = Transfers(this, { controls }, { session })
    lateinit var view: DesktopView
        private set
    private lateinit var field: TypeField
    private lateinit var clipboard: PhoneClipboard
    private var session: Session? = null
    private var asked: Pair<Int, Int>? = null
    val sticky = Sticky { code, down -> session?.key(code, down) }
    private val typing = Typing(sticky) { session }
    private val later = Handler(Looper.getMainLooper())
    private val giveUp = Runnable { session?.close() }
    private val networks = NetworkWatch { session?.reconnect() }

    override fun onCreate(saved: Bundle?) {
        super.onCreate(saved)
        enableEdgeToEdge()
        computer = Computers(this).all().find { it.id == intent.getStringExtra(COMPUTER) } ?: return finish()
        view = DesktopView(this, sticky).apply { trackpad = computer.trackpad; fitted = { controls.fitted = it } }
        field = TypeField(this, typing::edit)
        connect = Connect(this, Computers(this), { computer }, ::connected)
        clipboard = PhoneClipboard(this) { session?.clipboard(it) }
        transfers.sending = clipboard::skip
        KeepAlive.disconnect = ::disconnect
        front = this
        lay(view, field, ::applySize)
        onBackPressedDispatcher.addCallback(this) { back() }
        getSystemService(ConnectivityManager::class.java).registerDefaultNetworkCallback(networks)
        connect.start()
    }

    private fun connected(password: String) {
        window.addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)
        session = Session(computer, password, filesDir.resolve("trusted.txt").path, this)
        view.session = session
        applySize(true)
    }

    private fun applySize(again: Boolean = false) {
        val size = desktopSize(this, computer)
        if (again || size != asked) session?.resize(size.first, size.second, computer.scale)
        asked = size
    }

    override fun onConfigurationChanged(now: Configuration) = super.onConfigurationChanged(now).also { applySize() }

    // Before the desktop shows, and in the sheets, a keyboard works this phone.
    override fun dispatchKeyEvent(event: KeyEvent) =
        connect.stage.shows && HardKeys.handle(event, sticky) { code, down -> session?.key(code, down) } || super.dispatchKeyEvent(event)

    // Back never ends a session: it closes what is open, then it is Esc.
    private fun back() {
        if (!connect.stage.shows) return disconnect()
        if (controls.keyboard || controls.keys || controls.open) {
            showKeyboard(false)
            controls.unfold(false)
        } else sticky.press(Scan.ESC)
    }

    override val trackpad get() = computer.trackpad
    private fun change(to: Computer) = Computers(this).save(to).also { computer = to }

    override fun switchWay() {
        change(computer.copy(trackpad = !trackpad))
        view.trackpad = trackpad
        controls.notice = Notice(getString(if (trackpad) R.string.trackpad_help else R.string.touch_help))
    }

    override fun showKeyboard(show: Boolean) {
        controls.keyboard = show
        if (!show) controls.keys = false
        field.show(show)
    }

    override fun showKeys(show: Boolean) { controls.keys = show }
    override fun zoom(closer: Boolean) = view.zoomed(closer)
    override fun press(codes: List<Int>) = typing.press(codes)
    fun tap(code: Int) = sticky.tap(code, SystemClock.uptimeMillis())
    override fun line() = session?.line()
    override fun files() = transfers.show()
    // Types the phone's clipboard. Read only on this press, never logged.
    override fun paste() = clipboard.text()?.let(typing::insert) ?: Unit

    override fun resize(size: Int, scale: Int) {
        change(computer.copy(size = size, scale = scale))
        applySize(true)
    }

    override fun disconnect() = finish().also { session?.close() }

    override fun size(width: Int, height: Int) {
        view.size(width, height)
        connect.live()
        takeShared()
    }

    /** What another app handed over goes to the first desktop that can take it. */
    private fun takeShared() {
        if (connect.stage == Stage.Live) Shared.take().let { if (it.isNotEmpty()) transfers.send(it) }
    }

    override fun changed() { view.changed(); connect.live() }
    override fun pointer(look: IntArray?) = view.look(look)
    override fun reconnecting(attempt: Int) = connect.reconnecting(attempt)
    override fun copied(text: String) = clipboard.put(text)
    override fun files(list: List<Pair<String, Long?>>) = transfers.arrived(list)
    override fun saving(percent: Int) = transfers.percent(percent)
    override fun saved(whole: Boolean) = transfers.result(whole)
    override fun untrusted() { ended(); connect.untrusted() }
    override fun closed(why: String) { ended(); if (!isFinishing) connect.closed(why) }

    private fun ended() {
        transfers.stop()
        field.show(false)
        controls.close()
        session = null
        window.clearFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)
    }

    override fun onResume() {
        super.onResume()
        if (!::clipboard.isInitialized) return
        clipboard.start()
        takeShared()
    }

    override fun onPause() {
        if (::clipboard.isInitialized) clipboard.stop()
        super.onPause()
    }

    override fun onWindowFocusChanged(focused: Boolean) {
        super.onWindowFocusChanged(focused)
        if (focused && ::clipboard.isInitialized) clipboard.offer()
    }

    override fun onStart() {
        super.onStart()
        stopService(Intent(this, KeepAlive::class.java))
        later.removeCallbacks(giveUp)
        session?.visible(true)
    }

    override fun onStop() {
        super.onStop()
        session?.run { releaseAll(); visible(false) }
        // Refused by the system in rare states: the timer below still holds.
        if (session != null && !isFinishing) runCatching { startForegroundService(Intent(this, KeepAlive::class.java)) }
        later.postDelayed(giveUp, 10 * 60 * 1000)
    }

    override fun onDestroy() {
        later.removeCallbacks(giveUp)
        if (::connect.isInitialized) {
            connect.cancel()
            transfers.stop()
            getSystemService(ConnectivityManager::class.java).unregisterNetworkCallback(networks)
        }
        // Another one may have opened before this one is quite gone.
        if (front === this) {
            front = null
            KeepAlive.disconnect = null
            stopService(Intent(this, KeepAlive::class.java))
        }
        session?.close()
        super.onDestroy()
    }

    companion object {
        private var front: DesktopActivity? = null
        /** A session is on screen or in the background. */
        val isOpen get() = front?.session != null
        const val COMPUTER = "computer"
    }
}
