import Foundation

func total(_ a: Int) -> Int {
    return a
}

func oursTotal(_ a: Int) -> Int {
    return a + 1
}

class Theirs {
    deinit {}
}

struct Cart {
    let n: Int

    init(n: Int) {
        self.n = n
    }

    init() {
        self.n = 0
    }

    init?(text: String) {
        return nil
    }

    func size() -> Int {
        return n
    }

    enum Kind {
        case small
    }

    static func empty() -> Cart {
        return Cart(n: 0)
    }
}

protocol Store {
    func put(_ k: Int)
    func drop(_ k: Int)
    func get(_ k: Int) -> Int
}

extension Cart: Equatable {
    func same() -> Bool { true }
    func ours() {}
    func theirs() {}
}
