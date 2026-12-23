package shop

fun total(a: Int): Int {
    return a
}

fun oursTotal(a: Int): Int {
    return a + 1
}

data class Theirs(val a: Int)

class Cart(val n: Int) {
    fun size(): Int = n
    constructor() : this(0)
    companion object {
        fun of(n: Int) = Cart(n)
    }
    constructor(s: String) : this(s.toInt())
    fun empty() = n == 0
}

interface Store {
    fun put(k: Int)
    fun drop(k: Int)
    fun get(k: Int): Int
}

object Registry {
    fun clear() {}
    fun ours() {}
    object Inner {
        fun theirs() {}
    }
}

fun String.shout(): String = uppercase()
fun List<Int>.shout(): String = joinToString()
fun Int.shout(): String = toString()
