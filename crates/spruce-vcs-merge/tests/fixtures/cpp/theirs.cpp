#include <vector>

namespace shop {

class Cart {
public:
    Cart(int n) : n_(n) {}
    Cart(const Cart& c) = default;
    ~Cart() {}

    int size() const { return n_; }
    void clear() { n_ = 0; }

private:
    int n_;
    std::vector<int> theirs_;
};

template <typename T>
T twice(T a) {
    return a + a;
}

template <typename T>
struct Box {
    T value;
};

int total(int a) {
    return a;
}

namespace detail {
int theirs();
}

int Cart::sum() {
    return 0;
}

Cart::Cart(const char* s) : n_(1) {}

}  // namespace shop
