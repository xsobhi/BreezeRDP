package io.github.xsobhi.breezerdp

import android.app.Activity
import android.net.ConnectivityManager
import android.net.Network
import android.os.Build
import android.os.Handler
import android.os.Looper
import android.view.View
import android.view.WindowInsets
import android.view.WindowInsetsController

/** Tells when the phone moved to another network, say from Wi-Fi to mobile. */
class NetworkWatch(private val moved: () -> Unit) : ConnectivityManager.NetworkCallback() {
    private val main = Handler(Looper.getMainLooper())
    private var network: Network? = null

    override fun onAvailable(now: Network) {
        main.post {
            if (network != null && network != now) moved()
            network = now
        }
    }
}

/** Hide the system bars and keep [root] above the keyboard. */
@Suppress("DEPRECATION")
fun Activity.fullScreen(root: View, keyboardGone: () -> Unit) {
    if (Build.VERSION.SDK_INT < 30) {
        window.decorView.systemUiVisibility = View.SYSTEM_UI_FLAG_HIDE_NAVIGATION or
            View.SYSTEM_UI_FLAG_IMMERSIVE_STICKY
        return
    }
    window.setDecorFitsSystemWindows(false)
    window.insetsController?.run {
        hide(WindowInsets.Type.systemBars())
        systemBarsBehavior = WindowInsetsController.BEHAVIOR_SHOW_TRANSIENT_BARS_BY_SWIPE
    }
    var typing = false
    root.setOnApplyWindowInsetsListener { view, insets ->
        val safe = insets.getInsets(WindowInsets.Type.systemBars() or WindowInsets.Type.displayCutout())
        val keyboard = insets.getInsets(WindowInsets.Type.ime()).bottom
        view.setPadding(safe.left, safe.top, safe.right, maxOf(safe.bottom, keyboard))
        if (typing && keyboard == 0) keyboardGone()
        typing = keyboard > 0
        insets
    }
}
