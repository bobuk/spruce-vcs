Sessions of real clients with a mock model server, in throwaway homes and repositories: two turns with the same prompt, each
an intermediate reply, a command, an edit and a final reply. Paths and ids are replaced (`@REPO@`, `@HOME@`, `@HISTORY@`,
numbered UUIDs), and what spruce does not read (instructions, the model's own view of the talk) is cut out.

- `<agent>/hooks.jsonl`: what each hook got on stdin, and how many `lines` the history had at that moment. Codex ran no hook
  for the edit of the second turn (a patch applied through the shell): only its history has it.
- `<agent>/history.jsonl`: the client's session history at the end.
- `cursor/hooks.jsonl`: written after Cursor's hook documentation, not recorded (no client, no account).
- `capabilities.json`: what is expected of each agent, as the README's table says it.
