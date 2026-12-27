package io.github.xsobhi.breezerdp

import android.annotation.TargetApi
import android.app.Activity
import android.hardware.biometrics.BiometricPrompt
import android.os.Build
import android.os.CancellationSignal
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue

/** Where a connection stands. The screen shows this and nothing else. */
sealed interface Stage {
    /** Waiting for the fingerprint, or for the first look at the screen. */
    data object Waiting : Stage

    /** [wrong] is what the computer said to the last try. */
    data class SignIn(val wrong: String? = null) : Stage
    data object Looking : Stage
    class Asking(val question: Question) : Stage
    data object Connecting : Stage
    data object Live : Stage
    data class Reconnecting(val attempt: Int) : Stage
    data class Ended(val why: String) : Stage

    /** The desktop is in sight, though the line may be away. */
    val shows get() = this == Live || this is Reconnecting
}

/** What [Native.probe] found and a person must answer. */
class Question(texts: Array<String>) {
    val handle = texts[0].toLong()
    val title = texts[1]
    val warning = texts[2].isNotEmpty()
    val address = texts[3]
    val name = texts[4]
    val issuer = texts[5]
    val valid = texts[6]
    val fingerprint = texts[7]
    val before = texts[8]
    val explanations = texts.drop(9)
}

/** The computer said no to the account, not to the line: worth another try with other words. */
fun aboutTheAccount(why: String) = Regex("password|account", RegexOption.IGNORE_CASE).containsMatchIn(why)

/** A plain no to the password. A line that drops while signing in only asks to check it. */
fun wrongPassword(why: String) = why.startsWith("Wrong ")

/**
 * Password, then the certificate question if there is one, then the desktop.
 * The password stays here, in memory, only until the desktop shows.
 */
class Connect(
    private val activity: Activity,
    private val computers: Computers,
    private val current: () -> Computer,
    private val open: (password: String) -> Unit,
) {
    private val computer get() = current()
    var stage by mutableStateOf<Stage>(Stage.Waiting)
        private set
    /** The tick in the sheet; it comes back as it was after a wrong password. */
    var keep = computer.sealed.isNotEmpty()
        private set
    private val trusted = activity.filesDir.resolve("trusted.txt").path
    private var password: String? = null
    private var round = 0

    fun start() {
        val sealed = computer.sealed
        stage = Stage.Waiting
        if (Build.VERSION.SDK_INT >= 28 && Vault.locked(sealed)) return unlock(sealed)
        val kept = sealed.takeIf { it.isNotEmpty() }?.let(Vault::open) ?: return ask()
        // Saved before the phone had a fingerprint, or before 0.2: sealed anew once it proved right.
        look(kept)
    }

    // The saved password, after the finger or face. Anything else: type it.
    @TargetApi(28)
    private fun unlock(sealed: String) {
        val cipher = Vault.unlocker() ?: return ask()
        BiometricPrompt.Builder(activity)
            .setTitle(activity.getString(R.string.password_for, computer.title))
            .setNegativeButton(activity.getString(R.string.type_password), activity.mainExecutor) { _, _ -> ask() }
            .build()
            .authenticate(
                BiometricPrompt.CryptoObject(cipher), CancellationSignal(), activity.mainExecutor,
                object : BiometricPrompt.AuthenticationCallback() {
                    override fun onAuthenticationSucceeded(result: BiometricPrompt.AuthenticationResult) {
                        val password = result.cryptoObject.cipher?.let { Vault.unlocked(it, sealed) }
                        if (password != null) look(password) else ask()
                    }

                    // Leaving the prompt leaves the computer. Too many tries, or no sensor now: type it.
                    override fun onAuthenticationError(code: Int, words: CharSequence) {
                        if (code == BiometricPrompt.BIOMETRIC_ERROR_USER_CANCELED ||
                            code == BiometricPrompt.BIOMETRIC_ERROR_CANCELED
                        ) activity.finish() else ask()
                    }
                },
            )
    }

    private fun ask(wrong: String? = null) {
        password = null
        stage = Stage.SignIn(wrong)
    }

    fun signIn(user: String, typed: String, keep: Boolean) {
        if (stage !is Stage.SignIn) return // a second tap on the button
        this.keep = keep
        computer.user = user
        computer.sealed = ""
        computers.save(computer)
        look(typed)
    }

    private fun look(password: String) {
        this.password = password
        // Known: the core itself refuses any other certificate, before it sends anything.
        if (Native.known(computer.host, computer.port, trusted)) connect(password) else probe()
    }

    // Looks without signing in. The password waits here until trust is settled.
    private fun probe(untrusted: Boolean = false) {
        val now = ++round
        stage = Stage.Looking
        Thread {
            val result = runCatching { Native.probe(computer.host, computer.port, trusted) }
            activity.runOnUiThread {
                val question = result.getOrNull()?.let(::Question)
                if (now != round || activity.isDestroyed) {
                    question?.let { Native.answer(it.handle, false, trusted) }
                    return@runOnUiThread
                }
                result.onFailure { stage = Stage.Ended(it.message.orEmpty()) }
                result.onSuccess {
                    if (question != null) stage = Stage.Asking(question)
                    // Refused a moment ago, and now it is the trusted one again: going on would turn in circles.
                    else if (untrusted) stage = Stage.Ended(activity.getString(R.string.two_certificates))
                    else go()
                }
            }
        }.start()
    }

    fun answer(yes: Boolean) {
        val question = (stage as? Stage.Asking)?.question ?: return
        val saved = runCatching { Native.answer(question.handle, yes, trusted) }
        stage = Stage.Waiting
        if (!yes) activity.finish()
        else saved.onSuccess { go() }.onFailure { stage = Stage.Ended(it.message.orEmpty()) }
    }

    private fun go() = password?.let(::connect) ?: start()

    private fun connect(password: String) {
        stage = Stage.Connecting
        open(password)
    }

    /** The desktop is there: the password was right. */
    fun live() {
        val right = password
        password = null
        if (stage == Stage.Live) return
        stage = Stage.Live
        if (right == null) return
        computer.used = System.currentTimeMillis()
        computers.save(computer)
        if (keep && !Vault.locked(computer.sealed)) Thread { // the first key of a phone can take a second
            val sealed = Vault.seal(right)
            activity.runOnUiThread { computer.sealed = sealed; computers.save(computer) }
        }.start()
    }

    fun reconnecting(attempt: Int) {
        // Before the first picture it is still the same wait.
        if (stage != Stage.Connecting) stage = Stage.Reconnecting(attempt)
    }

    /** Another certificate than the trusted one. Nothing was sent to it. */
    fun untrusted() = probe(untrusted = true)

    fun closed(why: String) {
        if (why.isEmpty()) return activity.finish()
        if (stage == Stage.Connecting && aboutTheAccount(why)) {
            if (wrongPassword(why)) computers.save(computer.apply { sealed = "" })
            ask(why)
        } else stage = Stage.Ended(why)
    }

    /** The screen goes away: whatever still comes is not wanted. */
    fun cancel() {
        round++
        (stage as? Stage.Asking)?.let { runCatching { Native.answer(it.question.handle, false, trusted) } }
        stage = Stage.Waiting
        password = null
    }
}
