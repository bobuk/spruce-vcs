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

        public Cart(string n)
        {
            this.n = int.Parse(n);
        }

        public int Size { get; set; }

        public int Total(int a)
        {
            return a;
        }

        public struct Inner
        {
            public int X { get; }
        }
    }

    interface IStore
    {
        void Put(int k);
        int Get(int k);
    }

    record Theirs(int A);
}

namespace Other
{
    class Theirs { }
}
