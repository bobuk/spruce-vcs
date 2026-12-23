package shop

fun total(a: Int): Int {
    return a
}

class Cart(val n: Int) {
    fun size(): Int = n
}

interface Store {
    fun put(k: Int)
}

object Registry {
    fun clear() {}
}

fun String.shout(): String = uppercase()
