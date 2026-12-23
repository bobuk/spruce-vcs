import 'dart:io';
import 'dart:math';

class Cart {
  int total(int a) {
    return max(a, 0);
  }

  int one() => 1;

  /// The last one.
  int keep() => 9;
}
