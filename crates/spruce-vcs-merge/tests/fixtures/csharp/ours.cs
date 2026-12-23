using System;

namespace Shop
{
    class Cart
    {
        private int n;

        public Cart(int n)
        {
            this.n = n;
        }

        public Cart() : this(0)
        {
        }

        public int Size { get; set; }

        public int Total(int a)
        {
            return a;
        }

        public bool Empty() => n == 0;
    }

    interface IStore
    {
        void Put(int k);
        void Drop(int k);
    }

    enum Color
    {
        Red
    }
}
