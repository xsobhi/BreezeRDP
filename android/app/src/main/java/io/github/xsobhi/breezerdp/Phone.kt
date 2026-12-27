package io.github.xsobhi.breezerdp

import android.app.Activity
import android.net.ConnectivityManager
import android.net.Network
import android.os.Build
import android.os.Handler
import android.os.Looper
import android.util.DisplayMetrics
import android.view.WindowInsets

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

/** "This screen" is its whole window the way it is turned now, keyboard or not, but for a camera in it. */
@Suppress("DEPRECATION")
fun desktopSize(activity: Activity, computer: Computer): Pair<Int, Int> {
    if (computer.size != 0) return Computer.SIZES[computer.size]
    var width: Int
    var height: Int
    if (Build.VERSION.SDK_INT >= 30) {
        val window = activity.windowManager.currentWindowMetrics
        val cut = window.windowInsets.getInsets(WindowInsets.Type.displayCutout())
        width = window.bounds.width() - cut.left - cut.right
        height = window.bounds.height() - cut.top - cut.bottom
    } else {
        val real = DisplayMetrics().also(activity.windowManager.defaultDisplay::getRealMetrics)
        width = real.widthPixels; height = real.heightPixels
        if (Build.VERSION.SDK_INT >= 28) activity.window.decorView.rootWindowInsets?.displayCutout?.let {
            width -= it.safeInsetLeft + it.safeInsetRight; height -= it.safeInsetTop + it.safeInsetBottom
        }
    }
    return (width and 3.inv()) to (height and 1.inv())
}
