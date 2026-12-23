package shop

import scala.util.Try
import scala.math.max
import scala.io.Source

class Cart {
  def total(a: Int): Int =
    max(a, 0)

  def one: Int = 1

  def two: Int = 2

  // the last one
  def keep: Int = 9
}
