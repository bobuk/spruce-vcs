package shop

fun total(a: Int): Int {
    return a
}

data class Theirs(val a: Int)

class Cart(val n: Int) {
    fun size(): Int = n
    constructor(s: String) : this(s.toInt())
    fun empty() = n == 0
}

interface Store {
    fun put(k: Int)
    fun get(k: Int): Int
}

object Registry {
    fun clear() {}
    object Inner {
        fun theirs() {}
    }
}

fun String.shout(): String = uppercase()
fun Int.shout(): String = toString()
