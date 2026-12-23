package shop;

class Cart {
    private int n;

    Cart(int n) {
        this.n = n;
    }

    Cart() {
        this(0);
    }

    Cart(String n) {
        this(Integer.parseInt(n));
    }

    int size() {
        return n;
    }

    boolean empty() {
        return n == 0;
    }

    void clear() {
        n = 0;
    }
}

interface Store {
    void put(int k);
    void drop(int k);
    int get(int k);
}

enum Color {
    RED, GREEN;

    int code() {
        return ordinal();
    }

    boolean warm() {
        return this == RED;
    }

    String label() {
        return name().toLowerCase();
    }
}

record Point(int x, int y) {
    int sum() {
        return x + y;
    }

    int product() {
        return x * y;
    }

    Point flipped() {
        return new Point(y, x);
    }
}
