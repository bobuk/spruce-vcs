package shop;

class Cart {
    private int n;

    Cart(int n) {
        this.n = n;
    }

    Cart() {
        this(0);
    }

    int size() {
        return n;
    }

    boolean empty() {
        return n == 0;
    }
}

interface Store {
    void put(int k);
    void drop(int k);
}

enum Color {
    RED, GREEN;

    int code() {
        return ordinal();
    }

    boolean warm() {
        return this == RED;
    }
}

record Point(int x, int y) {
    int sum() {
        return x + y;
    }

    int product() {
        return x * y;
    }
}
