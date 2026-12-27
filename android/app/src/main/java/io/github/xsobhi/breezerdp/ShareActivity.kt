package io.github.xsobhi.breezerdp

import android.app.Activity
import android.content.Intent
import android.net.Uri
import android.os.Bundle
import android.widget.Toast

/** "Share" in another app: takes the files to the open session, or keeps them. */
class ShareActivity : Activity() {
    override fun onCreate(saved: Bundle?) {
        super.onCreate(saved)
        @Suppress("DEPRECATION")
        val uris = when (intent.action) {
            Intent.ACTION_SEND -> listOfNotNull(intent.getParcelableExtra<Uri>(Intent.EXTRA_STREAM))
            Intent.ACTION_SEND_MULTIPLE -> intent.getParcelableArrayListExtra<Uri>(Intent.EXTRA_STREAM).orEmpty()
            else -> emptyList()
        }
        Thread {
            val files = openFiles(uris)
            runOnUiThread { hand(files) }
        }.start()
    }

    private fun hand(files: List<Picked>) {
        if (files.isEmpty()) {
            Toast.makeText(this, R.string.send_nothing, Toast.LENGTH_LONG).show()
        } else {
            Shared.keep(files)
            val open = DesktopActivity.isOpen
            if (!open) Toast.makeText(this, R.string.send_waits, Toast.LENGTH_LONG).show()
            val to = if (open) DesktopActivity::class.java else ComputersActivity::class.java
            startActivity(Intent(this, to).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_REORDER_TO_FRONT))
        }
        finish()
    }
}
