package io.github.xsobhi.breezerdp

/**
 * "host:3390" and "[ipv6]:3390", as Microsoft's app takes them: the host and
 * the number after it. A bare IPv6 address has no port.
 */
fun splitAddress(address: String): Pair<String, String?> {
    val text = address.trim()
    val match = Regex("""^(?:\[([^\]]*)]|([^:\[\]]*))(?::(\d+))?$""").matchEntire(text) ?: return text to null
    val (bracketed, plain, port) = match.destructured
    return bracketed.ifEmpty { plain }.trim() to port.ifEmpty { null }
}

/** Null when there is no such port. */
fun portNumber(text: String): Int? = text.trim().toIntOrNull()?.takeIf { it in 1..65535 }
