package io.github.xsobhi.breezerdp

/** Text and keys on their way to the computer, with the sticky modifiers. */
class Typing(private val sticky: Sticky, private val session: () -> Session?) {
    /** Keys down in order and up in reverse. */
    fun press(codes: List<Int>) {
        sticky.begin()
        codes.forEach { session()?.key(it, true) }
        codes.asReversed().forEach { session()?.key(it, false) }
        sticky.end()
    }

    fun edit(edit: Edit) {
        repeat(edit.backspaces) { sticky.press(Scan.BACKSPACE) }
        insert(edit.insert)
    }

    fun insert(text: String) {
        text.replace("\r", "").split('\n').forEachIndexed { line, content ->
            if (line > 0) sticky.press(Scan.ENTER)
            content.split('\t').forEachIndexed { cell, part ->
                if (cell > 0) sticky.press(Scan.TAB)
                if (part.isNotEmpty()) {
                    val shortcut = sticky.active
                    sticky.begin()
                    session()?.type(part, shortcut)
                    sticky.end()
                }
            }
        }
    }
}
