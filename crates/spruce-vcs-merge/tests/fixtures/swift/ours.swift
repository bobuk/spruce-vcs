import Foundation

func total(_ a: Int) -> Int {
    return a
}

func oursTotal(_ a: Int) -> Int {
    return a + 1
}

struct Cart {
    let n: Int

    init(n: Int) {
        self.n = n
    }

    init() {
        self.n = 0
    }

    func size() -> Int {
        return n
    }

    enum Kind {
        case small
    }
}

protocol Store {
    func put(_ k: Int)
    func drop(_ k: Int)
}

extension Cart: Equatable {
    func same() -> Bool { true }
    func ours() {}
}
