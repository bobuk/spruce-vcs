use std::fmt;

pub struct Point {
    pub x: i32,
}

impl Point {
    pub fn new() -> Self {
        Point { x: 0 }
    }
}

pub fn long() -> i32 {
    let a = 1;
    let b = 2;
    let c = 3;
    let d = 4;
    a + b + c + d
}
