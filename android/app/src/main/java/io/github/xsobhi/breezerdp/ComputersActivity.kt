package io.github.xsobhi.breezerdp

import android.app.Activity
import android.app.AlertDialog
import android.os.Bundle
import android.text.format.DateUtils
import android.view.View
import android.view.ViewGroup
import android.widget.ArrayAdapter
import android.widget.FrameLayout
import android.widget.LinearLayout
import android.widget.ListView
import android.widget.TextView

class ComputersActivity : Activity() {
    private lateinit var computers: Computers
    private lateinit var list: ListView
    private lateinit var empty: TextView

    override fun onCreate(saved: Bundle?) {
        super.onCreate(saved)
        computers = Computers(this)
        // For the notice that a connection stays open in the background.
        if (android.os.Build.VERSION.SDK_INT >= 33) {
            requestPermissions(arrayOf(android.Manifest.permission.POST_NOTIFICATIONS), 0)
        }
        list = ListView(this)
        empty = TextView(this).apply {
            setText(R.string.empty)
            setPadding(dp(24), dp(24), dp(24), dp(24))
        }
        val add = button(getString(R.string.add)) { edit(this, computers, Computer()) { show() } }
        val content = column().apply {
            addView(empty)
            addView(list, LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, 0, 1f))
            addView(add)
            fitsSystemWindows = true
        }
        setContentView(FrameLayout(this).apply { addView(content); fitsSystemWindows = true })
    }

    override fun onResume() {
        super.onResume()
        show()
        showLastCrash()
    }

    fun show() {
        val items = computers.all().sortedByDescending { it.used }
        empty.visibility = if (items.isEmpty()) View.VISIBLE else View.GONE
        list.adapter = object : ArrayAdapter<Computer>(this, 0, items) {
            override fun getView(position: Int, reused: View?, parent: ViewGroup) = row(items[position])
        }
    }

    private fun row(computer: Computer): View {
        val used = if (computer.used == 0L) getString(R.string.never)
        else getString(R.string.last_used, DateUtils.getRelativeTimeSpanString(computer.used))
        val title = TextView(this).apply { text = computer.title; textSize = 18f }
        val details = TextView(this).apply {
            text = "${computer.user} · ${computer.host}:${computer.port}\n$used"
        }
        val texts = column(title, details, padding = 16).apply {
            isClickable = true
            isFocusable = true
            setOnClickListener { Connect(this@ComputersActivity, computers, computer).start() }
        }
        val more = button("⋮") { options(computer) }.apply {
            contentDescription = getString(R.string.options_for, computer.title)
        }
        return LinearLayout(this).apply {
            gravity = android.view.Gravity.CENTER_VERTICAL
            addView(texts, LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f))
            addView(more)
        }
    }

    private fun options(computer: Computer) {
        val choices = arrayOf(getString(R.string.edit), getString(R.string.delete))
        AlertDialog.Builder(this).setTitle(computer.title).setItems(choices) { _, which ->
            if (which == 0) edit(this, computers, computer) { show() }
            else AlertDialog.Builder(this)
                .setMessage(getString(R.string.delete_question, computer.title))
                .setPositiveButton(R.string.delete) { _, _ -> computers.delete(computer); show() }
                .setNegativeButton(R.string.cancel, null)
                .show()
        }.show()
    }
}
