const std = @import("std");

pub const Cart = struct {
    items: u32,

    pub fn total(self: Cart) u32 {
        return self.items;
    }
};

pub fn two() u32 {
    return 2;
}

/// The last one.
pub fn keep() u32 {
    return 10;
}
