use std::fmt;
use std::io;
use std::collections::HashMap;

pub struct Point {
    pub x: i32,
}

impl Point {
    pub fn new() -> Self {
        Point { x: 0 }
    }

    pub fn left(&self) -> Self {
        Point { x: self.x - 1 }
    }

    pub fn right(&self) -> Self {
        Point { x: self.x + 1 }
    }
}

pub fn long() -> i32 {
    let a = 10;
    let b = 2;
    let c = 3;
    let d = 40;
    a + b + c + d
}

pub fn read() -> io::Result<()> {
    Ok(())
}

pub fn table() -> HashMap<i32, i32> {
    HashMap::new()
}
