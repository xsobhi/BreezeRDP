package io.github.xsobhi.breezerdp

import android.content.Context
import android.os.Build
import android.security.keystore.KeyPermanentlyInvalidatedException
import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyProperties
import android.util.Base64
import org.json.JSONArray
import org.json.JSONObject
import java.security.KeyFactory
import java.security.KeyPairGenerator
import java.security.KeyStore
import java.security.PrivateKey
import java.security.PublicKey
import java.security.spec.MGF1ParameterSpec
import java.security.spec.X509EncodedKeySpec
import javax.crypto.Cipher
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey
import javax.crypto.spec.GCMParameterSpec
import javax.crypto.spec.OAEPParameterSpec
import javax.crypto.spec.PSource

data class Computer(
    var id: String = java.util.UUID.randomUUID().toString(),
    var name: String = "",
    var host: String = "",
    var port: Int = 3389,
    var user: String = "",
    var profile: Int = 1,
    /** 0: this phone, else an entry of [SIZES]. */
    var size: Int = 0,
    var scale: Int = 150,
    var trackpad: Boolean = false,
    var used: Long = 0,
    /** The password under the Keystore key, only if he ticked it. */
    var sealed: String = "",
) {
    val title get() = name.ifBlank { host }
    val address get() = (if (':' in host) "[$host]" else host) + if (port == 3389) "" else ":$port"
    val domain get() = user.substringBefore('\\', "")
    val account get() = user.substringAfter('\\')

    companion object {
        val SIZES = listOf(0 to 0, 1280 to 720, 1600 to 900, 1920 to 1080)
    }
}

class Computers(context: Context) {
    private val prefs = context.getSharedPreferences("computers", Context.MODE_PRIVATE)

    fun all(): List<Computer> {
        val array = JSONArray(prefs.getString("list", "[]"))
        return (0 until array.length()).map { array.getJSONObject(it) }.map { o ->
            Computer(
                o.getString("id"), o.getString("name"), o.getString("host"), o.getInt("port"), o.getString("user"),
                o.getInt("profile"), o.getInt("size"), o.getInt("scale"), o.getBoolean("trackpad"),
                o.getLong("used"), o.getString("sealed"),
            ).also(::repair)
        }
    }

    // Saved by 0.1.0 with the port still in the address.
    private fun repair(computer: Computer) {
        val (host, typed) = splitAddress(computer.host)
        val port = typed?.let(::portNumber) ?: return
        computer.host = host
        if (computer.port == 3389) computer.port = port
    }

    fun save(computer: Computer) {
        val list = all().toMutableList()
        val at = list.indexOfFirst { it.id == computer.id }
        if (at < 0) list.add(computer) else list[at] = computer
        write(list)
    }

    fun delete(computer: Computer) = write(all().filter { it.id != computer.id })

    private fun write(list: List<Computer>) {
        val array = JSONArray()
        list.forEach {
            array.put(
                JSONObject().put("id", it.id).put("name", it.name).put("host", it.host).put("port", it.port)
                    .put("user", it.user).put("profile", it.profile).put("size", it.size).put("scale", it.scale)
                    .put("trackpad", it.trackpad).put("used", it.used).put("sealed", it.sealed),
            )
        }
        prefs.edit().putString("list", array.toString()).apply()
    }
}

/**
 * Passwords at rest, under keys that never leave the Android Keystore. With a
 * fingerprint or face on the phone, reading one needs it: saving does not, as
 * that uses the public half. A newly added finger makes the private half
 * useless for good, and the password is asked again.
 */
object Vault {
    private const val ALIAS = "passwords"
    private const val LOCKED_ALIAS = "passwords-locked"
    private const val LOCKED = "b:"
    private const val RSA = "RSA/ECB/OAEPWithSHA-256AndMGF1Padding"

    // The keystore does the mask with SHA-1 only.
    private val OAEP = OAEPParameterSpec("SHA-256", "MGF1", MGF1ParameterSpec.SHA1, PSource.PSpecified.DEFAULT)

    fun locked(sealed: String) = sealed.startsWith(LOCKED)

    private fun store() = KeyStore.getInstance("AndroidKeyStore").apply { load(null) }

    private fun key(): SecretKey {
        (store().getKey(ALIAS, null) as SecretKey?)?.let { return it }
        val purposes = KeyProperties.PURPOSE_ENCRYPT or KeyProperties.PURPOSE_DECRYPT
        val spec = KeyGenParameterSpec.Builder(ALIAS, purposes)
            .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
            .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
            .build()
        return KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, "AndroidKeyStore").run {
            init(spec)
            generateKey()
        }
    }

    // Throws without an enrolled fingerprint or face that is strong enough.
    private fun lockedPublicKey(): PublicKey {
        val kept = store().getCertificate(LOCKED_ALIAS)?.publicKey ?: KeyPairGenerator
            .getInstance(KeyProperties.KEY_ALGORITHM_RSA, "AndroidKeyStore").run {
                initialize(
                    KeyGenParameterSpec.Builder(LOCKED_ALIAS, KeyProperties.PURPOSE_DECRYPT)
                        .setDigests(KeyProperties.DIGEST_SHA256)
                        .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_RSA_OAEP)
                        .setUserAuthenticationRequired(true)
                        .setInvalidatedByBiometricEnrollment(true)
                        .build(),
                )
                generateKeyPair().public
            }
        // A copy outside the keystore: some phones ask for the finger to encrypt too.
        return KeyFactory.getInstance("RSA").generatePublic(X509EncodedKeySpec(kept.encoded))
    }

    fun seal(password: String): String {
        if (Build.VERSION.SDK_INT >= 28) {
            runCatching {
                val cipher = Cipher.getInstance(RSA).apply { init(Cipher.ENCRYPT_MODE, lockedPublicKey(), OAEP) }
                return LOCKED + Base64.encodeToString(cipher.doFinal(password.toByteArray()), Base64.NO_WRAP)
            }
        }
        val cipher = Cipher.getInstance("AES/GCM/NoPadding").apply { init(Cipher.ENCRYPT_MODE, key()) }
        val bytes = cipher.iv + cipher.doFinal(password.toByteArray())
        return Base64.encodeToString(bytes, Base64.NO_WRAP)
    }

    /** A password not [locked]. Null: it cannot be read any more. */
    fun open(sealed: String): String? = runCatching {
        val bytes = Base64.decode(sealed, Base64.NO_WRAP)
        val cipher = Cipher.getInstance("AES/GCM/NoPadding")
        cipher.init(Cipher.DECRYPT_MODE, key(), GCMParameterSpec(128, bytes, 0, 12))
        String(cipher.doFinal(bytes, 12, bytes.size - 12))
    }.getOrNull()

    /** The cipher for the fingerprint prompt. Null: the key is gone or void. */
    fun unlocker(): Cipher? = runCatching {
        val key = store().getKey(LOCKED_ALIAS, null) as PrivateKey
        Cipher.getInstance(RSA).apply { init(Cipher.DECRYPT_MODE, key, OAEP) }
    }.onFailure {
        // A void key is replaced at the next save.
        if (it is KeyPermanentlyInvalidatedException) runCatching { store().deleteEntry(LOCKED_ALIAS) }
    }.getOrNull()

    fun unlocked(cipher: Cipher, sealed: String): String? = runCatching {
        String(cipher.doFinal(Base64.decode(sealed.removePrefix(LOCKED), Base64.NO_WRAP)))
    }.getOrNull()
}
