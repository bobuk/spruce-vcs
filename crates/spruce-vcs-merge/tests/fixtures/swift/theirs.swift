import Foundation

func total(_ a: Int) -> Int {
    return a
}

class Theirs {
    deinit {}
}

struct Cart {
    let n: Int

    init(n: Int) {
        self.n = n
    }

    init?(text: String) {
        return nil
    }

    func size() -> Int {
        return n
    }

    static func empty() -> Cart {
        return Cart(n: 0)
    }
}

protocol Store {
    func put(_ k: Int)
    func get(_ k: Int) -> Int
}

extension Cart: Equatable {
    func same() -> Bool { true }
    func theirs() {}
}
