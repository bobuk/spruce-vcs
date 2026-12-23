package shop

fun total(a: Int): Int {
    return a
}

fun oursTotal(a: Int): Int {
    return a + 1
}

class Cart(val n: Int) {
    fun size(): Int = n
    constructor() : this(0)
    companion object {
        fun of(n: Int) = Cart(n)
    }
}

interface Store {
    fun put(k: Int)
    fun drop(k: Int)
}

object Registry {
    fun clear() {}
    fun ours() {}
}

fun String.shout(): String = uppercase()
fun List<Int>.shout(): String = joinToString()
