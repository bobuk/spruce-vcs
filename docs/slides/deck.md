<!-- opening -->
# Two agents, one price
Both change the same line. Which one is wrong?
```python agents
return subtotal(cart) - discount(cart)
```
```python agents
return subtotal(cart) + delivery(subtotal(cart))
```

---

<!-- model -->
# One task, one folder, one commit
```flow
Your words | spruce agent run
Branch + folder | made for this task
Your agent | each step recorded
main | one commit
```
One program on top of ordinary git. It brings no server and no agent.

---

<!-- setup -->
# Set it up once
```sh setup
spruce init --create-remote ../server.git
spruce start --name setup "Set up spruce"
spruce agent install claude
spruce finish
spruce merge setup
```
Hooks record each step. The last two commands end every task.

---

<!-- agents -->
# Give out the work
```sh agents
spruce agent run --name discount
spruce agent run --name delivery
```
The second agent is told right after it writes:
```text agents
also changes shop/pricing.py:
merging it with yours would conflict in
def total.
```

---

<!-- collision -->
# How the warning works
```trial
main | the common version
this folder | the file just written
the other folder | the same file there, now
Trial merge | nothing is changed
clean | say nothing
conflict | name task, file, function
```
It runs after each write, long before anyone merges.

---

<!-- journal -->
# Each step is a commit
```steps
2 | prompt
3 | tests.py
4 | pricing.py
5 | pricing.py
6 | receipt.py
7 | tests.py
```
```commands
spruce restore --step 3 | the whole folder, back to step 3
spruce undo --step 3 | only step 3 goes, 4 to 7 stay
```

---

<!-- undo -->
# Take back one bad step
```sh undo
spruce journal diff 3
```
```diff undo
- self.assertEqual(total({"assam": 1, "mug": 1}), 2050)
+ self.assertTrue(total({"assam": 1, "mug": 1}))
```
```sh undo
spruce undo --step 3
```
The exact test is back. The test added later is still there.

---

<!-- merge -->
# Merge functions, not lines
Both tasks added a function at the end of pricing.py.
```columns
Line by line | By declaration
<<<<<<< delivery | def total(cart):
def delivery(amount): | def delivery(amount):
======= | def discount(cart):
def discount(cart): |
>>>>>>> discount |
```

---

<!-- landing -->
# Land both tasks
```sh landing
spruce finish
spruce merge discount
```
```text landing
merged discount into main
  pulled main into delivery
```
```sh landing
python3 -m unittest tests.py
```
```text landing
Ran 4 tests
OK
```

---

<!-- why -->
# Ask a line where it came from
```sh why
spruce why shop/receipt.py:8
```
```text why
(task delivery)
step    #6 Edit
prompt  #2 Charge 5.00 for delivery, free from 50.00.
```
Line, commit, task, step, prompt.

---

<!-- storage -->
# It all lives in git
```refs
refs/heads/main | one commit per task
refs/heads/<task> | the code of an open task
refs/spruce/branches/<task> | what, who, ready, landed
refs/spruce/journal/<session> | every step, with its files
```
Prompts and replies stay with you. By default only your private GitHub repository gets them in full.

---

<!-- viewer -->
# Read it in a browser
![viewer](casts/viewer-3.png#820)

---

<!-- commands -->
# An ordinary day
```commands
spruce agent run "…" | give a task
spruce status | where am I, what overlaps
spruce journal | what the agent did
spruce undo --step N | take back one step
spruce finish | it is ready
spruce merge NAME | put it on main
spruce why FILE:LINE | who asked for this line
```

---

<!-- limits -->
# What it does not do
- Bring an agent: you need your own, logged in
- Run your tests when you merge
- Warn about anything but open tasks
Young and changing: start small. An agent may land its own work, if you allow it.

---

<!-- install -->
# Try it on a tea shop
```sh
brew install bobuk-io/tap/spruce
```
macOS and Linux. Ready builds are on the releases page.
[Five minutes: your first task](https://github.com/bobuk/spruce-vcs#five-minutes)
[The tea shop of this video](https://github.com/bobuk/spruce-vcs/tree/main/docs/slides)
