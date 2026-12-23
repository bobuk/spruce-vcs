defmodule Cart do
  alias Shop.Item

  def total([]), do: 0
  def total([a | rest]), do: a + total(rest)

  def two, do: 2

  @doc "The last one."
  def keep, do: 10
end
