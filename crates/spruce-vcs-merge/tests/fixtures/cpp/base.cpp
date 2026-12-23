#include <vector>

namespace shop {

class Cart {
public:
    Cart(int n) : n_(n) {}
    ~Cart() {}

    int size() const { return n_; }

private:
    int n_;
};

template <typename T>
T twice(T a) {
    return a + a;
}

int total(int a) {
    return a;
}

int Cart::sum() {
    return 0;
}

}  // namespace shop
