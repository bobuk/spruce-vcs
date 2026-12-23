<?php

namespace Shop;

function total($a)
{
    return $a;
}

interface Store
{
    public function put($k);
}

trait Counts
{
    public function count() { return 1; }
}

class Cart
{
    use Counts;

    private $n;

    public function __construct($n)
    {
        $this->n = $n;
    }
}
