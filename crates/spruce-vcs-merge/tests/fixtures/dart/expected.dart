import 'dart:io';
import 'dart:math';
import 'dart:async';

class Cart {
  int total(int a) {
    return max(a, 0);
  }

  int one() => 1;

  int two() => 2;

  /// The last one.
  int keep() => 9;
}
