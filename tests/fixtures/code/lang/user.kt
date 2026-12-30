data class User(val name: String, var age: Int = 0) { fun String.foo(x: Int): Boolean = name == "Hi $x ${age + 1}" }
val u = User("a", 1); when (x) { is Foo -> 1; else -> null }
