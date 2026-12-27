package io.github.xsobhi.breezerdp

import android.content.Intent
import android.os.Build
import android.os.Bundle
import androidx.activity.ComponentActivity
import androidx.activity.compose.BackHandler
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.compose.animation.AnimatedContent
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.slideInVertically
import androidx.compose.animation.slideOutVertically
import androidx.compose.animation.togetherWith
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier

/** The list of computers and the form behind it. */
class ComputersActivity : ComponentActivity() {
    private lateinit var computers: Computers
    private var list by mutableStateOf(emptyList<Computer>())
    private var crash by mutableStateOf<String?>(null)

    override fun onCreate(saved: Bundle?) {
        super.onCreate(saved)
        enableEdgeToEdge()
        computers = Computers(this)
        setContent {
            BreezeTheme {
                var draft: Draft? by rememberSaveable(stateSaver = Draft.saver { id -> computers.all().find { it.id == id } }) { mutableStateOf(null) }
                BackHandler(draft != null) { draft = null }
                Surface(Modifier.fillMaxSize(), color = MaterialTheme.colorScheme.background) {
                    AnimatedContent(
                        draft, contentKey = { it != null }, label = "screen",
                        transitionSpec = {
                            if (targetState != null) fadeIn(quick()) + slideInVertically(quick()) { it / 12 } togetherWith fadeOut(quick())
                            else fadeIn(quick()) togetherWith fadeOut(quick()) + slideOutVertically(quick()) { it / 12 }
                        },
                    ) { now ->
                        if (now != null) EditScreen(now, { draft = null }) { save(now.computer); draft = null }
                        else ComputersScreen(list, ::connect, { draft = Draft(it.copy(), list.none { c -> c.id == it.id }) }, ::delete, ::save)
                    }
                }
                crash?.let { CrashNote(it) { crash = null } }
            }
        }
    }

    override fun onResume() {
        super.onResume()
        show()
        crash = takeCrash() ?: crash
    }

    private fun show() {
        list = computers.all().sortedByDescending { it.used }
    }

    private fun save(computer: Computer) {
        // For the notice that a connection stays open in the background: asked once there is something to connect to.
        if (Build.VERSION.SDK_INT >= 33 && list.isEmpty()) requestPermissions(arrayOf(android.Manifest.permission.POST_NOTIFICATIONS), 0)
        computers.save(computer)
        show()
    }

    private fun delete(computer: Computer) {
        computers.delete(computer)
        // Parts of its desktop the engine kept. The others' are only fetched again.
        filesDir.resolve("pictures").deleteRecursively()
        show()
    }

    private fun connect(computer: Computer) =
        startActivity(Intent(this, DesktopActivity::class.java).putExtra(DesktopActivity.COMPUTER, computer.id))
}
