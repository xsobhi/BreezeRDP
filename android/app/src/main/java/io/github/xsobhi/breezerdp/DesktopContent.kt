package io.github.xsobhi.breezerdp

import android.graphics.Color
import android.view.View
import android.view.ViewGroup.MarginLayoutParams
import android.widget.FrameLayout
import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.EnterTransition
import androidx.compose.animation.fadeOut
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.key
import androidx.compose.runtime.remember
import androidx.compose.ui.platform.ComposeView
import androidx.core.view.ViewCompat
import androidx.core.view.WindowInsetsCompat

/** The picture and the unseen text field are plain views. Compose lies over them and takes no part in their work. */
fun DesktopActivity.lay(view: View, field: View, sized: () -> Unit) {
    val root = FrameLayout(this).apply {
        setBackgroundColor(Color.BLACK)
        // All fingers of a gesture belong to where the first one went down.
        isMotionEventSplittingEnabled = false
        addView(view)
        addView(field, 1, 1)
        addView(ComposeView(context).apply { setContent { BreezeTheme { Screens() } } })
    }
    ViewCompat.setOnApplyWindowInsetsListener(view) { _, insets ->
        val cut = insets.getInsets(WindowInsetsCompat.Type.displayCutout())
        (view.layoutParams as MarginLayoutParams).setMargins(cut.left, cut.top, cut.right, cut.bottom)
        view.requestLayout()
        sized()
        insets
    }
    setContentView(root)
}

@Composable
private fun DesktopActivity.Screens() {
    val stage = connect.stage
    val shows = stage.shows
    LaunchedEffect(shows) { hideBars(window, window.decorView, shows) }
    if (shows) SessionScreen(
        stage, controls, this, { KeyRow(controls, this, { sticky.version; sticky.state(it) }, ::tap) }, transfers::stop, view::visible,
    )
    // While it fades it still says what it said.
    val last = remember { arrayOf(stage) }
    if (!shows) last[0] = stage
    AnimatedVisibility(!shows, enter = EnterTransition.None, exit = fadeOut(quick())) {
        ConnectScreen(computer, last[0], connect::start, ::disconnect)
    }
    // A new sheet for each try: the last one went down with the button.
    if (stage is Stage.SignIn) key(stage) { SignInSheet(computer, stage.wrong, connect.keep, ::finish, connect::signIn) }
    if (stage is Stage.Asking) CertificateSheet(stage.question, connect::answer)
    if (controls.more) MoreSheet(computer, this) { controls.more = false }
    if (controls.files) FilesSheet(transfers.offered, { controls.files = false }, transfers::save, transfers::pick)
}
