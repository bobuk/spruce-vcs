"""What is typed in the screencasts, in order. A beat is one thing to say: the scripts have one paragraph for each."""
from collections import namedtuple

# command: typed into a real bash. focus: the rows that stay bright afterwards. clear: start on an empty screen.
Step = namedtuple("Step", "command focus clear", defaults=((), False))
Beat = namedtuple("Beat", "caption steps")

DISCOUNT = "Give 10% off from three items. Add a test."
DELIVERY = "Charge 5.00 for delivery, free from 50.00. Show it on the receipt."

SCENES = {
    "setup": [
        Beat("The project: a small tea shop", [
            Step("tail -n 6 shop/pricing.py", ("total", "return subtotal")),
            Step("python3 -m shop assam=2 mug=1", ("Total", "def total", "return subtotal")),
        ]),
        Beat("Any git server will do. Here: a folder", [
            Step("spruce init --create-remote ../server.git", ("spruce ready", "landing: ", "people land"), True),
        ]),
        Beat("Hooks record. Instructions teach", [
            Step('spruce start --name setup "Set up spruce"', ("started setup",), True),
            Step("spruce agent install claude", ("hooks:", "skill:")),
        ]),
        Beat("finish = ready.  merge = on main", [
            Step("spruce finish", ("pushed and ready",), True),
            Step("spruce merge setup", ("merged setup",)),
        ]),
    ],
    "agents": [
        Beat("Task 1: a discount", [
            Step(f'spruce agent run --name discount "{DISCOUNT}"', ("● ", "launching")),
        ]),
        Beat("Task 2 wants the same function", [
            Step(f'spruce agent run --name delivery "{DELIVERY}"',
                 ("▲", "test.*also changes", "conflict in", "if the task allows", "lists the overlaps"), True),
        ]),
        Beat("Two tasks, two folders, one overlap", [
            Step("spruce worktree", ("open",), True),
            Step("spruce branch", ("overlaps", "/tea-")),
        ]),
    ],
    "undo": [
        Beat("Every step the agent took", [
            Step("cd ../tea-delivery"),
            Step("spruce journal", (r"^ +\d+ ",)),
        ]),
        Beat("Step 3 weakened a test", [
            Step("spruce journal diff 3", (r"^[-+] ",), True),
        ]),
        Beat("Undo step 3. Keep steps 4 to 10", [
            Step("spruce undo --step 3", ("undid step 3", "merged"), True),
            Step("spruce diff", (r"^[-+] ",)),
        ]),
        Beat("Test again, then checkpoint", [
            Step("python3 -m unittest tests.py", ("Ran", "OK"), True),
            Step("spruce commit"),
        ]),
    ],
    "landing": [
        Beat("The discount is ready", [
            Step("cd ../tea-discount"),
            Step("spruce finish", ("pushed and ready",)),
        ]),
        Beat("One task becomes one commit on main", [
            Step("cd ../tea", (), True),
            Step("spruce merge discount", ("merged discount", r"^test\.", "pulled main")),
        ]),
        Beat("The other folder already has both", [
            Step("cd ../tea-delivery", (), True),
            Step("tail -n 12 shop/pricing.py", ("def ", "return", "items =")),
            Step("python3 -m unittest tests.py", ("def ", "return", "items =", "Ran", "OK")),
        ]),
        Beat("Land the second task", [
            Step("spruce finish", ("pushed and ready",), True),
            Step("cd ../tea"),
            Step("spruce merge delivery", ("merged delivery",)),
        ]),
    ],
    "why": [
        Beat("52.00 of tea, and delivery is not free?", [
            Step("spruce switch --detach", (), True),
            Step("python3 -m shop assam=8", ("assam", "Delivery")),
        ]),
        Beat("From the line to the task and its prompt", [
            Step("grep -n delivery shop/receipt.py", (), True),
            Step("spruce why shop/receipt.py:8", ("commit", "step ", "prompt")),
        ]),
        Beat("What did the agent say about it?", [
            Step('spruce search "after the discount"', ("Free delivery is", "customer pays"), True),
        ]),
        Beat("main reads like a list of tasks", [
            Step("spruce log", (r"\[(delivery|discount|setup)\]", "Charge"), True),
        ]),
    ],
}

# The viewer is a web page. For each beat: path, what has to be on the page, how far it scrolls (in CSS pixels), caption.
VIEWER = [
    ("/branches?show=merged", "delivery", 0, "spruce serve --open"),
    ("/branch/delivery", "shop/pricing.py", 660, "One task: request, steps, diff"),
    ("/journal/tea-delivery", "undo step 3", 540, "The journal, our undo included"),
]
