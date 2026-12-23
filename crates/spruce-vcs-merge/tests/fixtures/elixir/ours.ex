defmodule Cart do
  alias Shop.Item

  def total([]), do: 1
  def total([a | rest]), do: a + total(rest)

  def one, do: 1

  @doc "The last one."
  def keep, do: 9
end
