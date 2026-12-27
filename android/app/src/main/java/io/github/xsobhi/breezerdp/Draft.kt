package io.github.xsobhi.breezerdp

import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.saveable.listSaver
import androidx.compose.runtime.setValue

/** A computer while its form is open. It changes only when all of it is right. */
class Draft(val computer: Computer, val new: Boolean) {
    var name by mutableStateOf(computer.name)
    var address by mutableStateOf(computer.host)
    var port by mutableStateOf(computer.port.toString())
    var user by mutableStateOf(computer.user)
    var line by mutableIntStateOf(computer.profile)
    var trackpad by mutableStateOf(computer.trackpad)
    var noAddress by mutableStateOf(false)
        private set
    var noPort by mutableStateOf(false)
        private set

    /** True: [computer] holds what was typed. */
    fun finish(): Boolean {
        val (host, typed) = splitAddress(address)
        // A port written after the address wins over a port field left as it was.
        if (typed != null && (port.isBlank() || port == computer.port.toString())) {
            address = host
            port = typed
        }
        val number = portNumber(port)
        noAddress = host.isEmpty()
        noPort = number == null
        if (noAddress || number == null) return false
        // A kept password belongs to this account on this computer only.
        if (host != computer.host || number != computer.port || user.trim() != computer.user) computer.sealed = ""
        computer.name = name.trim()
        computer.host = host
        computer.port = number
        computer.user = user.trim()
        computer.profile = line
        computer.trackpad = trackpad
        return true
    }

    companion object {
        /** Survives the process; [id] finds the stored computer, so its kept password never gets in here. */
        fun saver(find: (id: String) -> Computer?) = listSaver<Draft?, Any>(
            { d -> if (d == null) emptyList() else listOf(d.computer.id, d.name, d.address, d.port, d.user, d.line, d.trackpad) },
            { s ->
                if (s.isEmpty()) null
                else find(s[0] as String).let { Draft(it ?: Computer(id = s[0] as String), it == null) }.apply {
                    name = s[1] as String; address = s[2] as String; port = s[3] as String
                    user = s[4] as String; line = s[5] as Int; trackpad = s[6] as Boolean
                }
            },
        )
    }
}
