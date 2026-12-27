package io.github.xsobhi.breezerdp

import android.content.Context
import android.text.Editable
import android.text.InputType
import android.text.TextWatcher
import android.view.View
import android.view.inputmethod.EditorInfo
import android.view.inputmethod.InputMethodManager
import android.widget.EditText

/**
 * An unseen text field for the phone's keyboard. What the keyboard changes in
 * it is replayed on the computer, so any language works and suggestions do not
 * type twice. Its content is never saved.
 */
class TypeField(context: Context, private val typed: (Edit) -> Unit) : EditText(context) {
    // Something to delete when Backspace is pressed on an empty line.
    private val start = ". . . . . . . . "
    private var before = start
    private var resetting = false

    init {
        inputType = InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_FLAG_MULTI_LINE or
            InputType.TYPE_TEXT_FLAG_NO_SUGGESTIONS
        imeOptions = EditorInfo.IME_FLAG_NO_FULLSCREEN or EditorInfo.IME_FLAG_NO_EXTRACT_UI or
            EditorInfo.IME_FLAG_NO_PERSONALIZED_LEARNING
        isSaveEnabled = false
        importantForAutofill = View.IMPORTANT_FOR_AUTOFILL_NO
        alpha = 0f
        reset()
        // Not the class itself: TextView has an onTextChanged of its own.
        addTextChangedListener(object : TextWatcher {
            override fun beforeTextChanged(s: CharSequence?, at: Int, count: Int, after: Int) {}
            override fun onTextChanged(s: CharSequence?, at: Int, was: Int, count: Int) {}
            override fun afterTextChanged(text: Editable) = replay(text)
        })
    }

    /** The phone's keyboard, with this field behind it. */
    fun show(on: Boolean) {
        val input = context.getSystemService(InputMethodManager::class.java)
        if (on) {
            reset()
            requestFocus()
            input.showSoftInput(this, 0)
        } else {
            input.hideSoftInputFromWindow(windowToken, 0)
            clearFocus()
        }
    }

    private fun reset() {
        resetting = true
        before = start
        setText(start)
        setSelection(start.length)
        resetting = false
    }

    private fun replay(text: Editable) {
        if (resetting) return
        val now = text.toString()
        val edit = textEdit(before, now)
        before = now
        typed(edit)
        if (now.length < start.length / 2 || now.length > 400 || now.endsWith("\n")) post { reset() }
    }
}
