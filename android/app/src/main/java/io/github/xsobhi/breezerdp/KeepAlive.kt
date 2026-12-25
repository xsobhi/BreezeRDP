package io.github.xsobhi.breezerdp

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.Intent
import android.content.pm.ServiceInfo
import android.graphics.drawable.Icon
import android.os.Build
import android.os.IBinder

/** Keeps the connection alive while the app is in the background, and says so. */
class KeepAlive : Service() {
    companion object {
        var disconnect: (() -> Unit)? = null
        private const val STOP = "disconnect"
        private const val CHANNEL = "session"
    }

    override fun onBind(intent: Intent?): IBinder? = null

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        if (intent?.action == STOP) {
            disconnect?.invoke()
            stopSelf()
            return START_NOT_STICKY
        }
        getSystemService(NotificationManager::class.java).createNotificationChannel(
            NotificationChannel(CHANNEL, getString(R.string.connection), NotificationManager.IMPORTANCE_LOW),
        )
        val back = PendingIntent.getActivity(this, 0, packageManager.getLaunchIntentForPackage(packageName), PendingIntent.FLAG_IMMUTABLE)
        val stop = PendingIntent.getService(this, 1, Intent(this, KeepAlive::class.java).setAction(STOP), PendingIntent.FLAG_IMMUTABLE)
        // No address or user name: a notification shows on the lock screen.
        val notification = Notification.Builder(this, CHANNEL)
            .setSmallIcon(android.R.drawable.stat_notify_sync_noanim)
            .setContentTitle(getString(R.string.still_connected))
            .setContentText(getString(R.string.closes_later))
            .setContentIntent(back)
            .addAction(Notification.Action.Builder(null as Icon?, getString(R.string.disconnect), stop).build())
            .build()
        if (Build.VERSION.SDK_INT >= 29) {
            startForeground(1, notification, ServiceInfo.FOREGROUND_SERVICE_TYPE_DATA_SYNC)
        } else {
            startForeground(1, notification)
        }
        return START_NOT_STICKY
    }

    override fun onTimeout(startId: Int, fgsType: Int) = stopSelf()
}
