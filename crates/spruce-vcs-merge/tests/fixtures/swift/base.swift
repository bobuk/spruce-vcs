import Foundation

func total(_ a: Int) -> Int {
    return a
}

struct Cart {
    let n: Int

    init(n: Int) {
        self.n = n
    }

    func size() -> Int {
        return n
    }
}

protocol Store {
    func put(_ k: Int)
}

extension Cart: Equatable {
    func same() -> Bool { true }
}
