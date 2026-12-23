<?php

namespace Shop;

function total($a)
{
    return $a;
}

interface Theirs {}

interface Store
{
    public function put($k);
    public function get($k);
}

trait Counts
{
    public function count() { return 1; }
    public function theirs() {}
}

class Cart
{
    use Counts;

    private $n;

    public function __construct($n)
    {
        $this->n = $n;
    }

    public static function theirs()
    {
        return 2;
    }
}
