# Voice-over

Read only the plain paragraphs aloud. A line with `>` says what is on the screen meanwhile: a slide or a terminal recording. The export writes those lines.

## opening

> 00:00 · slide 1

Two coding agents, one tiny tea shop. One adds a discount, the other a delivery fee. Both change the function called total. Either version is fine alone. Merged, they clash. I'll show how spruce catches that right after the write, how to take back one bad step, and how to learn later where a line came from. All in a plain terminal.

## model

> 00:26 · slide 2

First, how it works. Spruce is one program on top of ordinary git. You describe a task in words. Spruce makes a branch and a separate folder for it, and starts your agent there, say Claude Code. Each step goes into a journal: prompts, edits, commands. When you accept the work, the branch becomes one commit on main. So: one task, one folder, one commit.

## setup

> 00:52 · screencast setup.mp4 · `tail -n 6 shop/pricing.py` · `python3 -m shop assam=2 mug=1`

Here is the project. For now, total just adds up the goods: two packs of assam and a mug, twenty-seven. Keep an eye on that function.

> 01:03 · screencast setup.mp4 · `spruce init --create-remote ../server.git`

We add spruce with init, once per project. The server is a folder next door; yours may be GitHub. Notice the landing line. In this project people put work on main, because its settings say so.

> 01:18 · screencast setup.mp4 · `spruce start --name setup "Set up spruce"` · `spruce agent install claude`

Setting up is our first task. Start makes a branch. Agent install adds hooks and instructions. Hooks are commands Claude Code runs by itself after everything it does. That is how spruce knows what is going on.

> 01:33 · screencast setup.mp4 · `spruce finish` · `spruce merge setup`

Finish saves the files, pushes the branch and marks it ready. Merge makes it one commit on main. Every task ends this way.

## agents

> 01:42 · screencast agents.mp4 · `spruce agent run --name discount "Give 10% off from three items. Add a test."`

Now some work. Agent run, a name, and the request in plain words: ten percent off from three items. The agent gets its own folder, tea-discount. Here a script plays the agent, so you can repeat it without an account. The hooks, journal and spruce's answers are real.

> 02:02 · screencast agents.mp4 · `spruce agent run --name delivery "Charge 5.00 for delivery, free from 50.00. Show it on the receipt."`

Task two is delivery, normally in another terminal window. The agent changes a test, then total, and right after that write gets the yellow message. The discount task is changing this file too, and merging would conflict in total. That is advice. The agent puts total back, and gives delivery its own line on the receipt.

> 02:24 · screencast agents.mp4 · `spruce worktree` · `spruce branch`

From the outside: two open tasks, each in its own folder. Branch shows the overlap, since they touch the same files. But sharing a file is not yet a conflict.

## collision

> 02:37 · slide 5

How does spruce tell the difference? After each write it takes three versions of the file: the common one from main, yours, and what the other task has in its folder now. It tries to merge them, without touching either folder. If that works, it stays quiet. If not, it names the task, the file and the function. The warning comes after the write, but long before the merge. You or the agent decide what to do.

## journal

> 03:08 · slide 6

Next, the journal. Each step is a commit of its own, kept beside your branch, not in it. It holds the event and a snapshot of the files afterwards. Hence two commands. Restore takes the whole folder back to a step. Undo removes what one step did and keeps everything that came later. That is what we need now.

## undo

> 03:32 · screencast undo.mp4 · `cd ../tea-delivery` · `spruce journal`

In the delivery folder, we open the journal. Line two is my request, and the edits follow in order. Step three looks odd: the agent began by editing a test.

> 03:44 · screencast undo.mp4 · `spruce journal diff 3`

The test used to demand exactly two thousand and fifty. Now any total except zero will do. The agent gave up on changing total, and forgot the weakened test. Everything is green, so this is easy to miss.

> 04:00 · screencast undo.mp4 · `spruce undo --step 3` · `spruce diff`

We undo step three and nothing else. The exact check is back. The delivery test, added to the same file later, is still there. Changed your mind? The command to redo it is printed below.

> 04:14 · screencast undo.mp4 · `python3 -m unittest tests.py` · `spruce commit`

Run the tests: three out of three. Commit saves a checkpoint, and needs no message.

## merge

> 04:20 · slide 8

Time to bring the two tasks together. Both added a function at the end of the same file. A line-by-line merge sees two different texts in one place, and stops. Spruce tries that first too. If it fails, spruce reads the code as functions, classes and imports. Delivery and discount are two functions, so both stay. If two tasks change the same line inside total differently, you still get a conflict, as you should.

## landing

> 04:50 · screencast landing.mp4 · `cd ../tea-discount` · `spruce finish`

We accept the discount. In its folder, finish: it's ready.

> 04:55 · screencast landing.mp4 · `cd ../tea` · `spruce merge discount`

From the main folder, merge. The whole task is now one commit. And look at the line below: pulled main into delivery. That folder had nothing unsaved, so the new main went in by itself.

> 05:09 · screencast landing.mp4 · `cd ../tea-delivery` · `tail -n 12 shop/pricing.py` · `python3 -m unittest tests.py`

Let's check. Total has the discount, delivery and discount sit side by side. No conflict. All four tests pass together.

> 05:17 · screencast landing.mp4 · `spruce finish` · `cd ../tea` · `spruce merge delivery`

The same two commands for delivery: finish in its folder, merge from the main one. Both tasks are on main.

## why

> 05:26 · screencast why.mp4 · `spruce switch --detach` · `python3 -m shop assam=8`

Later a customer writes. I bought tea for fifty-two and still paid five for delivery. Wasn't it free from fifty? We repeat the order, and that is what happens.

> 05:38 · screencast why.mp4 · `grep -n delivery shop/receipt.py` · `spruce why shop/receipt.py:8`

We find the delivery line and ask: spruce why, file, line number. Back come the commit with its task, the agent's step, and my request behind it. The request says nothing about discounts.

> 05:52 · screencast why.mp4 · `spruce search "after the discount"`

So we search the journal. The agent said: free delivery is decided after the discount, by what the customer pays. It was deliberate, then. Whether to keep it is our call.

> 06:04 · screencast why.mp4 · `spruce log`

And main itself: one line, one task. If you regret a whole task, spruce revert prepares its removal.

## storage

> 06:12 · slide 11

Where does all this live? In the same git repository: code, tasks and journals, each in its own place. Spruce has no server of its own. The prompts and replies stay with you. By default only your private repository on GitHub gets them in full. Any other server gets step numbers, kinds and times, with no text.

## viewer

> 06:36 · screencast viewer.mp4 · /branches?show=merged

The same things in a browser, with spruce serve. These are the landed tasks.

> 06:42 · screencast viewer.mp4 · /branch/delivery

A task page: what was asked, what changed, and in which steps. Read it before you accept the work.

> 06:50 · screencast viewer.mp4 · /journal/tea-delivery

And the delivery journal. At the bottom, our undo of step three, recorded too.

## commands

> 06:56 · slide 13

Here it is on one page. Agent run gives a task. Status and journal show what is happening. Undo removes a bad step. Finish says it is ready, merge accepts it. Why explains a line.

## limits

> 07:11 · slide 14

What spruce does not do. It brings no agent: you need your own, installed and logged in. It does not run your tests when you merge. It warns about open tasks only. And it is young, so start small. If you trust an agent, a setting lets it put finished work on main itself, on your behalf.

## install

> 07:35 · slide 15

Install it with Homebrew, or take a ready build for macOS or Linux. Then open Five minutes, linked below. It goes from an empty folder to your first landed task. Our tea shop is in the repository too, with its script. Run it yourself and check everything I showed you.
