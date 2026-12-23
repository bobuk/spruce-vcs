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

        public Cart(string n)
        {
            this.n = int.Parse(n);
        }

        public int Size { get; set; }

        public int Total(int a)
        {
            return a;
        }

        public bool Empty() => n == 0;

        public struct Inner
        {
            public int X { get; }
        }
    }

    interface IStore
    {
        void Put(int k);
        void Drop(int k);
        int Get(int k);
    }

    enum Color
    {
        Red
    }

    record Theirs(int A);
}

namespace Other
{
    class Theirs { }
}
