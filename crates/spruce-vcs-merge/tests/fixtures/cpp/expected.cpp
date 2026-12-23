#include <vector>

namespace shop {

class Cart {
public:
    Cart(int n) : n_(n) {}
    Cart() : n_(0) {}
    Cart(const Cart& c) = default;
    ~Cart() {}

    int size() const { return n_; }
    bool empty() const { return n_ == 0; }
    void clear() { n_ = 0; }

private:
    int n_;
    int ours_;
    std::vector<int> theirs_;
};

template <typename T>
T twice(T a) {
    return a + a;
}

template <typename T, typename U>
T twice(T a, U b) {
    return a + b;
}

template <typename T>
struct Box {
    T value;
};

int total(int a) {
    return a;
}

int total(long a) {
    return 1;
}

namespace detail {
int theirs();
}

int Cart::sum() {
    return 0;
}

int Cart::ours() {
    return 1;
}

Cart::Cart(const char* s) : n_(1) {}

}  // namespace shop
