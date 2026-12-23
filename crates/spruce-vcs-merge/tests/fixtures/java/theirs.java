package shop;

class Cart {
    private int n;

    Cart(int n) {
        this.n = n;
    }

    Cart(String n) {
        this(Integer.parseInt(n));
    }

    int size() {
        return n;
    }

    void clear() {
        n = 0;
    }
}

interface Store {
    void put(int k);
    int get(int k);
}

enum Color {
    RED, GREEN;

    int code() {
        return ordinal();
    }

    String label() {
        return name().toLowerCase();
    }
}

record Point(int x, int y) {
    int sum() {
        return x + y;
    }

    Point flipped() {
        return new Point(y, x);
    }
}
