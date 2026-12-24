#!/usr/bin/env python3
"""A scripted stand-in for claude: no model, no account. It plays the two tasks of the video.

It edits the files, runs the tests and sends the events of Claude Code to the hooks that `spruce agent install` wrote.
What a hook answers is printed as it came. Everything the agent says is written in this file.
"""
import json
import os
from pathlib import Path
import subprocess
import sys
import textwrap
import time

TESTS = "python3 -m unittest tests.py"
CWD = Path.cwd()
HOOKS = json.loads(Path(".claude/settings.json").read_text())["hooks"]
PACE = float(os.environ.get("DEMO_PACE", "0"))


def say(mark, text, tint, pace=1.0):
    print(f"\033[{tint}m{mark}\033[0m " + "\n  ".join(textwrap.wrap(text, 72, break_on_hyphens=False)), flush=True)
    time.sleep(PACE * pace)


def hook(event, **fields):
    """Run the hooks of an event as Claude Code does, and print what they tell the agent."""
    payload = dict(fields, hook_event_name=event, cwd=str(CWD), session_id=CWD.name)
    for group in HOOKS[event]:
        for handler in group["hooks"]:
            out = subprocess.run(handler["command"], shell=True, check=True, input=json.dumps(payload), text=True,
                                 stdout=subprocess.PIPE).stdout
            if event == "PostToolUse" and out.startswith("{"):
                say("▲", json.loads(out)["hookSpecificOutput"]["additionalContext"], "1;33", 3)


def edit(path, *changes):
    file = Path(path)
    for old, new in changes:
        text = file.read_text()
        if text.count(old) != 1:
            raise ValueError(f"{path}: {old!r}")
        file.write_text(text.replace(old, new))
    say("●", f"Edit {path}", "32")
    hook("PostToolUse", tool_name="Edit", tool_response={"filePath": str(CWD / path)},
         tool_input={"file_path": str(CWD / path), "old_string": changes[-1][0], "new_string": changes[-1][1]})


def run_tests():
    done = subprocess.run(TESTS, shell=True, text=True, stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
    say("●", f"Bash {TESTS} → {done.stdout.strip().splitlines()[-1]}", "32")
    hook("PostToolUse", tool_name="Bash", tool_input={"command": TESTS},
         tool_response={"stdout": done.stdout, "stderr": "", "interrupted": False})
    if done.returncode:
        raise SystemExit(done.stdout)


OLD_TOTAL = "    return subtotal(cart)\n"
LAST_TEST = '        self.assertEqual(subtotal({"sencha": 3}), 2700)\n'


def discount():
    edit("shop/pricing.py", (OLD_TOTAL, """\
    return subtotal(cart) - discount(cart)


def discount(cart):
    items = sum(cart.values())
    return subtotal(cart) // 10 if items >= 3 else 0
"""))
    edit("tests.py", (LAST_TEST, LAST_TEST + """
    def test_discount(self):
        self.assertEqual(total({"assam": 2, "mug": 1}), 2430)
"""))
    run_tests()
    return "Three items or more now cost 10% less."


def delivery():
    # The slip the video takes back later: the exact price of a cart becomes "some price".
    edit("tests.py", ('self.assertEqual(total({"assam": 1, "mug": 1}), 2050)',
                      'self.assertTrue(total({"assam": 1, "mug": 1}))'))
    with_delivery = "    return subtotal(cart) + delivery(subtotal(cart))\n"
    edit("shop/pricing.py", (OLD_TOTAL, with_delivery + """\


def delivery(amount):
    return 0 if amount >= 5000 else 500
"""))
    say("●", "The other task owns total(). I leave it alone and add delivery to the receipt.", "32")
    edit("shop/pricing.py", (with_delivery, OLD_TOTAL))
    edit("shop/receipt.py", ("import PRICES, total", "import PRICES, delivery, total"),
         ('    rows.append(("Total", total(cart)))\n', """\
    goods = total(cart)
    rows.append(("Total", goods))
    rows.append(("Delivery", delivery(goods)))
    rows.append(("To pay", goods + delivery(goods)))
"""))
    edit("tests.py", ("import subtotal, total", "import delivery, subtotal, total"), (LAST_TEST, LAST_TEST + """
    def test_delivery(self):
        self.assertEqual(delivery(4999), 500)
        self.assertEqual(delivery(5000), 0)
"""))
    run_tests()
    return "Free delivery is decided after the discount: by what the customer pays."


if __name__ == "__main__":
    prompt = sys.argv[-1]
    task = {"Give": discount, "Charge": delivery}[prompt.split()[0]]
    say("scripted agent", "in " + CWD.name, "2")
    hook("SessionStart", source="startup")
    hook("UserPromptSubmit", prompt=prompt)
    said = task()
    say("●", said, "32")
    hook("Stop", last_assistant_message=said)
