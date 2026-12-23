package shop

import scala.util.Try
import scala.math.max

class Cart {
  def total(a: Int): Int =
    max(a, 0)

  def one: Int = 1

  // the last one
  def keep: Int = 9
}
