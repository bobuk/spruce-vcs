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

interface Theirs {}

interface Store
{
    public function put($k);
    public function drop($k);
    public function get($k);
}

trait Counts
{
    public function count() { return 1; }
    public function ours() {}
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

    public function ours()
    {
        return 1;
    }

    public static function theirs()
    {
        return 2;
    }
}
