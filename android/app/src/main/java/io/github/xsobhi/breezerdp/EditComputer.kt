package io.github.xsobhi.breezerdp

import android.app.Activity
import android.app.AlertDialog
import android.text.InputType
import android.view.View
import android.widget.ArrayAdapter
import android.widget.EditText
import android.widget.ScrollView
import android.widget.Spinner
import android.widget.TextView
import android.widget.Toast

private fun Activity.field(hint: Int, value: String, type: Int) = EditText(this).apply {
    setHint(hint)
    setText(value)
    inputType = type
    textDirection = View.TEXT_DIRECTION_LTR
    minHeight = dp(48)
}

fun edit(activity: Activity, computers: Computers, computer: Computer, done: () -> Unit) = activity.run {
    val plain = InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_FLAG_NO_SUGGESTIONS
    val name = field(R.string.name, computer.name, InputType.TYPE_CLASS_TEXT)
    val host = field(R.string.address, computer.host, plain or InputType.TYPE_TEXT_VARIATION_URI)
    val port = field(R.string.port, computer.port.toString(), InputType.TYPE_CLASS_NUMBER)
    val user = field(R.string.user, computer.user, plain)
    val line = Spinner(this).apply {
        adapter = ArrayAdapter(context, android.R.layout.simple_spinner_dropdown_item, resources.getStringArray(R.array.profiles))
        setSelection(computer.profile)
        contentDescription = getString(R.string.profile)
        minimumHeight = dp(48)
    }
    // The hint is gone once a field is filled: the port keeps its name in sight.
    port.id = View.generateViewId()
    val portLabel = TextView(this).apply { setText(R.string.port); labelFor = port.id }
    val label = TextView(this).apply { setText(R.string.profile) }
    val view = ScrollView(this).apply { addView(column(name, host, portLabel, port, user, label, line, padding = 20)) }
    val dialog = AlertDialog.Builder(this)
        .setView(view)
        .setPositiveButton(R.string.save, null)
        .setNegativeButton(R.string.cancel, null)
        .show()
    dialog.getButton(AlertDialog.BUTTON_POSITIVE).setOnClickListener {
        val (address, typed) = splitAddress(host.text.toString())
        // A port written after the address wins over a port field left as it was.
        if (typed != null && (port.text.isBlank() || port.text.toString() == computer.port.toString())) {
            host.setText(address)
            port.setText(typed)
        }
        if (address.isEmpty() || user.text.isBlank()) {
            Toast.makeText(this, R.string.need_address, Toast.LENGTH_SHORT).show()
            return@setOnClickListener
        }
        val number = portNumber(port.text.toString())
        if (number == null) {
            port.error = getString(R.string.need_port)
            port.requestFocus()
            return@setOnClickListener
        }
        // A kept password belongs to this account on this computer only.
        if (address != computer.host || number != computer.port || user.text.toString().trim() != computer.user) {
            computer.sealed = ""
        }
        computer.name = name.text.toString().trim()
        computer.host = address
        computer.port = number
        computer.user = user.text.toString().trim()
        computer.profile = line.selectedItemPosition
        computers.save(computer)
        dialog.dismiss()
        done()
    }
}
