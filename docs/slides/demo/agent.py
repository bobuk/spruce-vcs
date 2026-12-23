#!/usr/bin/env python3
"""A scripted stand-in for claude. All event handlers come from spruce agent install."""
import json
from pathlib import Path
import subprocess
import sys

cwd = Path.cwd()
session = cwd.name
settings = json.loads(Path(".claude/settings.json").read_text())


def hook(event, **fields):
    payload = dict(fields, hook_event_name=event, cwd=str(cwd), session_id=session)
    for group in settings["hooks"][event]:
        for handler in group["hooks"]:
            subprocess.run(handler["command"], shell=True, check=True, input=json.dumps(payload), text=True)


def write(name, text):
    Path(name).write_text(text)
    if name == "simple.py":
        subprocess.run(["cat", name], check=True)
    hook("PostToolUse", tool_name="Write", tool_input=dict(file_path=str(cwd / name), content=text),
         tool_response={"type": "write"})


prompt = sys.argv[-1]
print("Assignment:", prompt, flush=True)
print("Scripted agent in", cwd.name, flush=True)
hook("SessionStart", source="startup")
hook("UserPromptSubmit", prompt=prompt)
base = Path("simple.py").read_text()
if session.endswith("-double"):
    write("simple.py", base.replace("number + 1", "1 + number") + "\n\ndef twice(number):\n    return number * 2\n")
elif session.endswith("-square"):
    write("simple.py", base.replace("number + 1", "number - 1"))
    hook("UserPromptSubmit", prompt="Keep add_one intact. Add square instead.")
    write("scratch.txt", "discard this scratch calculation\n")
    write("simple.py", base + "\n\ndef square(number):\n    return number ** 2\n")
else:
    raise ValueError(session)
hook("Stop", last_assistant_message="Scripted edits complete.")
