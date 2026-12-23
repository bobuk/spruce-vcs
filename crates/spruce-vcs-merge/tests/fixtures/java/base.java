package shop;

class Cart {
    private int n;

    Cart(int n) {
        this.n = n;
    }

    int size() {
        return n;
    }
}

interface Store {
    void put(int k);
}

enum Color {
    RED, GREEN;

    int code() {
        return ordinal();
    }
}

record Point(int x, int y) {
    int sum() {
        return x + y;
    }
}
