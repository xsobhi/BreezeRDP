package io.github.xsobhi.breezerdp

import android.content.Context
import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyProperties
import android.util.Base64
import org.json.JSONArray
import org.json.JSONObject
import java.security.KeyStore
import javax.crypto.Cipher
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey
import javax.crypto.spec.GCMParameterSpec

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

/** Passwords at rest, under a key that never leaves the Android Keystore. */
object Vault {
    private const val ALIAS = "passwords"

    private fun key(): SecretKey {
        val store = KeyStore.getInstance("AndroidKeyStore").apply { load(null) }
        (store.getKey(ALIAS, null) as SecretKey?)?.let { return it }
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

    fun seal(password: String): String {
        val cipher = Cipher.getInstance("AES/GCM/NoPadding").apply { init(Cipher.ENCRYPT_MODE, key()) }
        val bytes = cipher.iv + cipher.doFinal(password.toByteArray())
        return Base64.encodeToString(bytes, Base64.NO_WRAP)
    }

    /** Null when it cannot be read any more: ask for the password again. */
    fun open(sealed: String): String? = runCatching {
        val bytes = Base64.decode(sealed, Base64.NO_WRAP)
        val cipher = Cipher.getInstance("AES/GCM/NoPadding")
        cipher.init(Cipher.DECRYPT_MODE, key(), GCMParameterSpec(128, bytes, 0, 12))
        String(cipher.doFinal(bytes, 12, bytes.size - 12))
    }.getOrNull()
}
