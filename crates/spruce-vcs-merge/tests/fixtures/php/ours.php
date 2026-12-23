<?php

namespace Shop;

function total($a)
{
    return $a;
}

function ours_total($a)
{
    return $a + 1;
}

interface Store
{
    public function put($k);
    public function drop($k);
}

trait Counts
{
    public function count() { return 1; }
    public function ours() {}
}

class Cart
{
    use Counts;

    private $n;

    public function __construct($n)
    {
        $this->n = $n;
    }

    public function ours()
    {
        return 1;
    }
}
