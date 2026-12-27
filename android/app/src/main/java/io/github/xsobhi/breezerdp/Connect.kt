package io.github.xsobhi.breezerdp

import android.app.Activity
import android.app.AlertDialog
import android.content.Intent
import android.graphics.Typeface
import android.hardware.biometrics.BiometricPrompt
import android.os.Build
import android.os.CancellationSignal
import android.text.InputType
import android.view.View
import android.widget.CheckBox
import android.widget.EditText
import android.widget.ProgressBar
import android.widget.ScrollView
import android.widget.TextView
import android.annotation.TargetApi

/** What the desktop screen needs. Kept in memory only: never in an Intent or saved state. */
class Target(val computer: Computer, val password: String) {
    companion object {
        var next: Target? = null
    }
}

/** Password, then the certificate question if there is one, then the desktop. */
class Connect(private val activity: Activity, private val computers: Computers, private val computer: Computer) {
    private val trusted = activity.filesDir.resolve("trusted.txt").path

    fun start() {
        val sealed = computer.sealed
        if (Build.VERSION.SDK_INT >= 28 && Vault.locked(sealed)) return unlock(sealed)
        val kept = sealed.takeIf { it.isNotEmpty() }?.let(Vault::open) ?: return ask()
        // Saved before the phone had a fingerprint, or before this version.
        computer.sealed = Vault.seal(kept)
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

                    // Too many tries, or no sensor now. Leaving the prompt stays left.
                    override fun onAuthenticationError(code: Int, words: CharSequence) {
                        if (code != BiometricPrompt.BIOMETRIC_ERROR_USER_CANCELED &&
                            code != BiometricPrompt.BIOMETRIC_ERROR_CANCELED
                        ) ask()
                    }
                },
            )
    }

    private fun ask(): Unit = activity.run {
        val password = EditText(this).apply {
            setHint(R.string.password)
            inputType = InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_VARIATION_PASSWORD
            isSaveEnabled = false
            importantForAutofill = View.IMPORTANT_FOR_AUTOFILL_NO
            textDirection = View.TEXT_DIRECTION_LTR
            minHeight = dp(48)
        }
        val keep = CheckBox(this).apply { setText(R.string.keep_password); minHeight = dp(48) }
        AlertDialog.Builder(this)
            .setTitle(getString(R.string.password_for, computer.title))
            .setView(column(password, keep, padding = 20))
            .setPositiveButton(R.string.connect) { _, _ ->
                val typed = password.text.toString()
                if (typed.isEmpty()) return@setPositiveButton
                computer.sealed = if (keep.isChecked) Vault.seal(typed) else ""
                computers.save(computer)
                look(typed)
            }
            .setNegativeButton(R.string.cancel, null)
            .show()
            .also { password.requestFocus() }
        Unit
    }

    // Looks without signing in. The password waits here until trust is settled.
    private fun look(password: String) {
        var cancelled = false
        val waiting = AlertDialog.Builder(activity)
            .setTitle(R.string.looking)
            .setView(ProgressBar(activity))
            .setNegativeButton(R.string.cancel) { _, _ -> cancelled = true }
            .setCancelable(false)
            .show()
        Thread {
            val result = runCatching { Native.probe(computer.host, computer.port, trusted) }
            activity.runOnUiThread {
                val question = result.getOrNull()
                if (cancelled || activity.isDestroyed) {
                    question?.let { Native.answer(it[0].toLong(), false, trusted) }
                    return@runOnUiThread
                }
                waiting.dismiss()
                result.onFailure { failed(it.message) }
                result.onSuccess { if (it == null) open(password) else question(it, password) }
            }
        }.start()
    }

    private fun failed(message: String?) {
        AlertDialog.Builder(activity).setMessage(message).setPositiveButton(R.string.close, null).show()
    }

    // [handle, title, warning, address, name, issuer, valid, fingerprint, old fingerprint, explanations…]
    private fun question(q: Array<String>, password: String) = activity.run {
        fun line(text: CharSequence, mono: Boolean = false) = TextView(this).apply {
            this.text = text
            textSize = 14f
            setPadding(0, dp(8), 0, 0)
            if (mono) {
                typeface = Typeface.MONOSPACE
                textDirection = View.TEXT_DIRECTION_LTR
            }
        }
        val lines = mutableListOf<View>()
        fun row(label: Int, value: String, mono: Boolean = false) {
            lines += line(getString(label)).apply { alpha = 0.7f }
            lines += line(value, mono).apply { setPadding(0, 0, 0, 0) }
        }
        row(R.string.computer, q[3])
        row(R.string.cert_name, q[4])
        row(R.string.issued_by, q[5])
        row(R.string.valid, q[6])
        lines += line("SHA-256").apply { alpha = 0.7f }
        lines += line(q[7], true)
        if (q[8].isNotEmpty()) row(R.string.trusted_before, q[8], true)
        q.drop(9).forEach { lines += line(it) }
        var yes = false
        val dialog = AlertDialog.Builder(this)
            .setTitle(q[1])
            .setView(ScrollView(this).apply { addView(column(*lines.toTypedArray(), padding = 20)) })
            .setPositiveButton(R.string.trust) { _, _ -> yes = true }
            .setNegativeButton(R.string.cancel, null)
        if (q[2].isNotEmpty()) dialog.setIcon(android.R.drawable.ic_dialog_alert)
        dialog.setOnDismissListener {
            val saved = runCatching { Native.answer(q[0].toLong(), yes, trusted) }
            saved.onFailure { failed(it.message) }
            if (yes && saved.isSuccess) open(password)
        }.show()
    }

    private fun open(password: String) {
        computer.used = System.currentTimeMillis()
        computers.save(computer)
        Target.next = Target(computer, password)
        activity.startActivity(Intent(activity, DesktopActivity::class.java))
    }
}
