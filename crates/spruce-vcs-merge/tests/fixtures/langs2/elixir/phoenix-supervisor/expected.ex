defmodule Phoenix.Supervisor do
  use Supervisor

  def start_link do
    Supervisor.start_link(__MODULE__, [], name: __MODULE__)
  end

  def init([]) do
    children = [
      worker(Phoenix.Transports.LongPoller.Supervisor, [])
    ]

<<<<<<< ours (def init/1)
    supervise(children, strategy: :one_for_one)
||||||| base
    []
    |> child(Phoenix.CodeReloader.Server, [], code_reloader)
    |> child(Phoenix.Transports.LongPoller.Supervisor, [], true)
    |> supervise(strategy: :one_for_one)
=======
    []
    |> child(Phoenix.CodeReloader.Server, [], code_reloader)
    |> child(Phoenix.Transports.LongPoller.Supervisor, [], true)
    |> child(Phoenix.Channel.Supervisor, [], true)
    |> supervise(strategy: :one_for_one)
>>>>>>> theirs
  end
end
