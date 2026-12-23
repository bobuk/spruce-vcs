<!-- opening -->
# Two agents, one file
Two versions of the same return statement.
Which edits can land together?
```python
return 1 + number
```
```python
return number - 1
```

---

<!-- assign -->
# Give each task a worktree
A scripted agent gets its own checkout.
```text
Assignment: Rewrite the increment and add twice.
Scripted agent in sample-double
```

---

<!-- collision -->
# The warning follows the write
The post-write hook tries the merge and names the collision.
```text
merging it with yours would
conflict in def add_one.
```

---

<!-- revise -->
# Give square its own function
Leave the increment to double. Keep both tasks in simple.py.
```python
def square(number):
    return number ** 2
```

---

<!-- plain -->
# Two additions, one insertion point
Both branches append at the end. A line merge stops here.
```text
<<<<<<< sample-double/simple.py
```

---

<!-- merge -->
# Merge by declaration
Pull main into square. The result names the resolved file.
```json
"conflicts": [],
"structural": [
  "simple.py"
]
```

---

<!-- why -->
# Which prompt wrote this line?
In the double worktree, ask spruce why simple.py:5.
```text
simple.py:5  def twice(number):
prompt  #2 Rewrite the increment and add twice.
```

---

<!-- undo -->
# Undo just the scratch step
Step 5 created a scratch file. Step 6 added square.
```sh
spruce undo --step 5 --session sample-square
```
```text
deleted   scratch.txt
```

---

<!-- land -->
# Read the server's copy
After spruce merge square, inspect main:simple.py.
```python
def square(number):
    return number ** 2
```
```python
def twice(number):
    return number * 2
```

---

<!-- install -->
# Try the five-minute walkthrough
Install spruce, then give one agent a task.
```sh
brew install bobuk-io/tap/spruce
```
[Open the quickstart](https://github.com/bobuk/spruce-vcs#five-minutes)
