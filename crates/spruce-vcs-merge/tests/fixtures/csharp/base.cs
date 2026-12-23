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

        public int Size { get; set; }

        public int Total(int a)
        {
            return a;
        }
    }

    interface IStore
    {
        void Put(int k);
    }
}
