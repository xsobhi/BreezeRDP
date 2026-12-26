package io.github.xsobhi.breezerdp

import android.app.Activity
import android.app.AlertDialog
import android.content.ClipboardManager
import android.content.Intent
import android.content.res.Configuration
import android.graphics.Bitmap
import android.graphics.Color
import android.net.ConnectivityManager
import android.os.Build
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.view.Gravity
import android.view.KeyEvent
import android.view.View
import android.view.WindowManager
import android.view.inputmethod.InputMethodManager
import android.widget.Button
import android.widget.FrameLayout
import android.widget.LinearLayout
import android.widget.TextView
import android.widget.Toast
import android.text.format.Formatter

class DesktopActivity : Activity(), Session.Listener {
    private lateinit var computer: Computer
    private lateinit var view: DesktopView
    private lateinit var field: TypeField
    private lateinit var keys: View
    private lateinit var bar: View
    private lateinit var status: TextView
    private var session: Session? = null
    private lateinit var progress: TextView
    private lateinit var saver: Saver
    private var offered = emptyList<Pair<String, Long?>>()
    private var question: AlertDialog? = null
    private lateinit var clipboard: PhoneClipboard
    private var keyboard = false
    private var turned = 0
    private val sticky = Sticky { code, down -> session?.key(code, down) }
    private val typing = Typing(sticky) { session }
    private val later = Handler(Looper.getMainLooper())
    private val giveUp = Runnable { session?.close() }
    private val networks = NetworkWatch { session?.reconnect() }

    override fun onCreate(saved: Bundle?) {
        super.onCreate(saved)
        val target = Target.next
        // The password lives in memory only: after the process was killed, start over.
        if (target == null) return finish()
        Target.next = null
        computer = target.computer
        turned = resources.configuration.orientation
        actionBar?.hide()
        window.addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)
        build()
        saver = Saver(this, { i, file -> session?.save(i, file) ?: false.also { file.close() } }, ::showProgress, ::savedAll)
        clipboard = PhoneClipboard(this) { session?.clipboard(it) }
        KeepAlive.disconnect = { session?.close(); finish() }
        session = Session(target, filesDir.resolve("trusted.txt").path, this)
        view.session = session
        open = true
        applySize()
        getSystemService(ConnectivityManager::class.java).registerDefaultNetworkCallback(networks)
    }

    private fun build() {
        view = DesktopView(this, sticky).apply { trackpad = computer.trackpad }
        field = TypeField(this, typing::edit)
        keys = keyPanel(this, sticky, typing::press).apply { visibility = View.GONE }
        status = TextView(this).apply {
            setText(R.string.connecting)
            setTextColor(Color.WHITE)
            setBackgroundColor(0xCC000000.toInt())
            setPadding(dp(16), dp(12), dp(16), dp(12))
        }
        fun item(text: Int, click: (Button) -> Unit) = button(getString(text), click).apply { setTextColor(Color.WHITE) }
        val way = item(if (computer.trackpad) R.string.trackpad else R.string.touch) { switchWay(it) }
        way.contentDescription = getString(R.string.pointer_way, way.text)
        bar = bar(
            this,
            listOf(
                item(R.string.keyboard) { showKeyboard(!keyboard) },
                way,
                item(R.string.fit) { view.transform.fit(); view.invalidate() },
                item(R.string.actual) { view.transform.actual(view.transform.toDeskX(view.width / 2f), view.transform.toDeskY(view.height / 2f)); view.invalidate() },
                item(R.string.keys) { keys.visibility = if (keys.visibility == View.VISIBLE) View.GONE else View.VISIBLE },
                item(R.string.paste) { paste() },
                item(R.string.files) { files() },
                item(R.string.size) { chooseSize(this, computer, ::applySize) },
                item(R.string.disconnect) { session?.close(); finish() },
            ),
        )
        progress = TextView(this).apply {
            setTextColor(Color.WHITE)
            setBackgroundColor(0xCC000000.toInt())
            setPadding(dp(16), dp(8), dp(16), dp(8))
            visibility = View.GONE
            minHeight = dp(48)
            gravity = Gravity.CENTER
            setOnClickListener { saver.stop(); session?.stopSaving() }
        }
        val screen = FrameLayout(this).apply {
            addView(view)
            addView(field, FrameLayout.LayoutParams(1, 1))
            addView(status, FrameLayout.LayoutParams(-2, -2, Gravity.CENTER))
            addView(progress, FrameLayout.LayoutParams(-2, -2, Gravity.BOTTOM or Gravity.CENTER_HORIZONTAL))
            addView(bar, FrameLayout.LayoutParams(-1, -2, Gravity.TOP).apply { setMargins(dp(8), dp(8), dp(8), 0) })
        }
        val root = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            setBackgroundColor(Color.BLACK)
            addView(screen, LinearLayout.LayoutParams(-1, 0, 1f))
            addView(keys.apply { setBackgroundColor(0xFF202124.toInt()) })
        }
        for (i in 0 until ((keys as LinearLayout).childCount)) white((keys as LinearLayout).getChildAt(i))
        setContentView(root)
        // The keyboard closed with the phone's own button or gesture.
        fullScreen(root) { keyboard = false }
    }

    private fun white(strip: View) {
        val row = (strip as android.view.ViewGroup).getChildAt(0) as LinearLayout
        for (i in 0 until row.childCount) (row.getChildAt(i) as Button).setTextColor(Color.WHITE)
    }

    private fun showKeyboard(show: Boolean) {
        keyboard = show
        keys.visibility = if (show) View.VISIBLE else View.GONE
        val input = getSystemService(InputMethodManager::class.java)
        if (show) {
            field.reset()
            field.requestFocus()
            input.showSoftInput(field, 0)
        } else {
            input.hideSoftInputFromWindow(field.windowToken, 0)
            field.clearFocus()
        }
    }

    private fun switchWay(button: Button) {
        computer.trackpad = !computer.trackpad
        view.trackpad = computer.trackpad
        button.setText(if (computer.trackpad) R.string.trackpad else R.string.touch)
        button.contentDescription = getString(R.string.pointer_way, button.text)
        Computers(this).save(computer)
    }

    // Types the phone's clipboard. Read only on this press, never logged.
    private fun paste() {
        val clip = getSystemService(ClipboardManager::class.java).primaryClip ?: return
        if (clip.itemCount > 0) typing.insert(clip.getItemAt(0).coerceToText(this).toString().take(10_000))
    }

    // What the computer copied, and the way to send it something.
    private fun files() {
        if (offered.isEmpty()) return pick()
        question?.dismiss()
        val names = offered.take(8).joinToString("\n") { (name, size) ->
            if (size == null) name else "$name · ${Formatter.formatShortFileSize(this, size)}"
        }
        question = AlertDialog.Builder(this)
            .setTitle(getString(R.string.files_there, offered.size))
            .setMessage(if (offered.size > 8) "$names\n…" else names)
            .setPositiveButton(R.string.save_downloads) { _, _ -> saver.start(offered.map { it.first }) }
            .setNeutralButton(R.string.send_files) { _, _ -> pick() }
            .setNegativeButton(R.string.not_now, null)
            .show()
    }

    private fun pick() {
        val intent = Intent(Intent.ACTION_OPEN_DOCUMENT).addCategory(Intent.CATEGORY_OPENABLE)
            .setType("*/*").putExtra(Intent.EXTRA_ALLOW_MULTIPLE, true)
        runCatching { startActivityForResult(intent, PICK) }
    }

    @Deprecated("Deprecated in Java")
    override fun onActivityResult(request: Int, result: Int, data: Intent?) {
        if (request != PICK || result != RESULT_OK || data == null) return
        val clip = data.clipData
        val uris = if (clip == null) listOfNotNull(data.data) else List(clip.itemCount) { clip.getItemAt(it).uri }
        Thread {
            val files = openFiles(uris)
            runOnUiThread {
                if (files.isEmpty()) toast(getString(R.string.send_nothing)) else send(files)
            }
        }.start()
    }

    private fun send(files: List<Picked>) {
        clipboard.skip()
        if (session?.send(files) == true) toast(getString(R.string.offered)) else files.forEach { it.file.close() }
    }

    private fun toast(words: String) = Toast.makeText(this, words, Toast.LENGTH_LONG).show()

    private fun showProgress(words: String?) {
        progress.text = words
        progress.visibility = if (words == null) View.GONE else View.VISIBLE
    }

    private fun savedAll(saved: Int, of: Int) =
        toast(if (saved == 0) getString(R.string.save_failed) else getString(R.string.saved_files, saved, of))

    override fun files(list: List<Pair<String, Long?>>) {
        offered = list
        if (!saver.busy && !isFinishing) files()
    }

    override fun saving(percent: Int) = saver.percent(percent)

    override fun saved(whole: Boolean) = saver.result(whole)

    private fun applySize() {
        val (w, h) = desktopSize(this, computer)
        session?.resize(w, h, computer.scale)
    }

    override fun onConfigurationChanged(now: Configuration) {
        super.onConfigurationChanged(now)
        if (now.orientation != turned && ::computer.isInitialized) {
            turned = now.orientation
            if (computer.size == 0) applySize()
        }
    }

    override fun dispatchKeyEvent(event: KeyEvent) =
        HardKeys.handle(event, sticky) { code, down -> session?.key(code, down) } || super.dispatchKeyEvent(event)

    // Back never ends the session: it closes what is open, then it is Esc.
    @Deprecated("Deprecated in Java")
    override fun onBackPressed() {
        val fold = bar.findViewWithTag<Button>("fold")
        when {
            keyboard || keys.visibility == View.VISIBLE -> showKeyboard(false)
            fold.text == "›" -> fold.performClick()
            else -> sticky.press(Scan.ESC)
        }
    }

    override fun picture(bitmap: Bitmap) {
        status.visibility = View.GONE
        view.show(bitmap)
    }

    override fun changed() {
        status.visibility = View.GONE
        view.invalidate()
    }

    override fun reconnecting(attempt: Int) {
        status.text = getString(R.string.reconnecting, attempt)
        status.visibility = View.VISIBLE
    }

    override fun closed(why: String) {
        saver.stop()
        if (why.isEmpty() || isFinishing) return finish()
        AlertDialog.Builder(this)
            .setTitle(R.string.ended)
            .setMessage(why)
            .setPositiveButton(R.string.close) { _, _ -> finish() }
            .setOnCancelListener { finish() }
            .show()
    }

    override fun onResume() {
        super.onResume()
        if (::clipboard.isInitialized) clipboard.start()
        if (session != null) Shared.take().let { if (it.isNotEmpty()) send(it) }
    }

    override fun onPause() {
        if (::clipboard.isInitialized) clipboard.stop()
        super.onPause()
    }

    override fun onWindowFocusChanged(focused: Boolean) {
        super.onWindowFocusChanged(focused)
        if (focused && ::clipboard.isInitialized) clipboard.offer()
    }

    override fun copied(text: String) = clipboard.put(text)

    override fun onStart() {
        super.onStart()
        stopService(Intent(this, KeepAlive::class.java))
        later.removeCallbacks(giveUp)
    }

    override fun onStop() {
        super.onStop()
        session?.releaseAll()
        // Refused by the system in rare states: the timer below still holds.
        if (session != null && !isFinishing) {
            runCatching { startForegroundService(Intent(this, KeepAlive::class.java)) }
        }
        later.postDelayed(giveUp, 10 * 60 * 1000)
    }

    override fun onDestroy() {
        later.removeCallbacks(giveUp)
        question?.dismiss()
        if (session != null) {
            saver.stop()
            open = false
            KeepAlive.disconnect = null
            stopService(Intent(this, KeepAlive::class.java))
        }
        if (session != null) getSystemService(ConnectivityManager::class.java).unregisterNetworkCallback(networks)
        session?.close()
        super.onDestroy()
    }

    companion object {
        /** A session is on screen or in the background. */
        var open = false
            private set
        private const val PICK = 1
    }
}
