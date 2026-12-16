Hand development over to CM: AGENTS.md for CM Workers, .spruce/people.toml

## What

spruce is now developed in CM (Project `spruce`, Repository `spruce-vcs`): Tickets run in CM slots and CM's merge
train lands them on `main`.

- `AGENTS.md` rewritten for that: in a CM Run the Worker commits with plain git and leaves branches, landing and
  pushing to CM (the spruce commands that move refs here are listed as off-limits; trying spruce happens in temporary
  repositories, as the tests do); the checks the train runs; the What / Checked / Left report; spruce's own workflow
  kept for work by hand outside CM; installing the binary after a landing is a person's step. New in "Things to keep
  in mind": CM uses `spruce-vcs-core` as a library (struct literals of `Options` / `Identity` / `Adopt`, the calls it
  makes): API changes need a CHANGELOG note saying what CM must change; `people.toml`; what is not planned for now
  (server mode, large-file chunks, Windows).
- `.spruce/people.toml`: the person (`bobuk@rubedo.cloud`, the committer of every landing so far), CM
  (`cm@localhost`) as an `external_agent` on the person's behalf, Claude as an `agent`. From now on `spruce verify`
  checks who landed what.
- README: the "there are no stacks" sentence in Core concepts was out of date (`start --on`).

## Checked

- `spruce verify` before the change: the only violations are the four commits CM landed in jj mode without trailers
  (accepted by a separate task, `verify-accept`); every other landing is by the person listed here.
- Text only: no code changed. `cargo fmt --all -- --check` clean.

## Left

- CM still runs this Repository in `jj` mode with delivery `main_only`: switching it to `spruce` mode (landings with
  spruce trailers, `branch_adopt` of `cm/<ticket>`) and to `push` delivery is a CM setting for the person.
- CM's pin `spruce-vcs-core = "=0.2.0"` lacks branch names with `/`; a release is needed before CM drops its
  `write_adopt` workaround.