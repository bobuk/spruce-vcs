# Voice-over

Read only the plain paragraphs aloud. A line with `>` says what is on the screen meanwhile: a slide or a terminal recording. The export writes those lines.

## opening

> 00:00 · slide 1

A tiny tea shop, and two coding agents working on it at once. One adds a discount. The other adds a delivery fee. Both need the function called total, and each has put its own change there. Either version is fine alone. Merged, they clash. I'll show you how spruce catches that right after the write, how to take back one bad step of an agent, and how to find out later where a line came from. All in a plain terminal.

## model

> 00:32 · slide 2

First, how it works, because it is short. Spruce is a single program on top of ordinary git. You describe a task in words. Spruce makes a branch and a separate folder for it, and starts your agent there, Claude Code for example. Each step the agent takes goes into a journal: prompts, edits, commands. Once you accept the work, the branch becomes one commit on main. So: one task, one folder, one commit.

## setup

> 01:02 · screencast setup.mp4 · `tail -n 6 shop/pricing.py` · `python3 -m shop assam=2 mug=1`

Here is the project. For now, total just adds up the goods. Two packs of assam and a mug come to twenty-seven. Keep an eye on that function. Everybody is about to want it.

> 01:16 · screencast setup.mp4 · `spruce init --create-remote ../server.git`

We add spruce with init, once per project. The server is a folder next door; yours may be GitHub. Notice the landing line. In this project people put work on main, because its settings say so.

> 01:31 · screencast setup.mp4 · `spruce start --name setup "Set up spruce"` · `spruce agent install claude`

Setting up is our first task. Start makes a branch. Agent install adds hooks and instructions. Hooks are commands Claude Code runs by itself after everything it does, and that is how spruce knows what is going on.

> 01:46 · screencast setup.mp4 · `spruce finish` · `spruce merge setup`

Finish saves the files, pushes the branch and marks it ready. Merge puts it on main as one commit. Every task ends with this pair.

## agents

> 01:56 · screencast agents.mp4 · `spruce agent run --name discount "Give 10% off from three items. Add a test."`

Now some work. Agent run, a name, and the request in plain words: ten percent off from three items. The agent gets a folder of its own, tea-discount. In this video a script plays the agent, so that you can repeat it without an account. The hooks, the journal and every answer from spruce are real.

> 02:19 · screencast agents.mp4 · `spruce agent run --name delivery "Charge 5.00 for delivery, free from 50.00. Show it on the receipt."`

Task two is delivery. Normally that would be another terminal window. The agent changes a test, then total, and right after that write it gets the yellow message. The discount task is changing this file too, and merging would conflict in total. The agent takes it as advice for its next step. It puts total back, and gives delivery its own line on the receipt.

> 02:44 · screencast agents.mp4 · `spruce worktree` · `spruce branch`

From the outside: two open tasks, each in its own folder. Branch shows the overlap, since they touch the same files. But sharing a file is not yet a conflict.

## collision

> 02:57 · slide 5

So how does spruce tell the difference? After each write it takes three versions of the file: the common one from main, yours, and whatever the other task has in its folder right now. It tries to merge them, without touching either folder. If that works, it stays quiet. If not, it names the task, the file and the function. The warning comes after the write, but long before the merge. What to do about it is up to the agent, or you.

## journal

> 03:30 · slide 6

Next, the journal. Each step is a commit of its own, kept beside your branch, not in it. It holds the event and a snapshot of the files afterwards. That gives you two commands. Restore takes the whole folder back to a step. Undo removes what one step did and keeps everything that came later. That second one is what we need now.

## undo

> 03:56 · screencast undo.mp4 · `cd ../tea-delivery` · `spruce journal`

In the delivery folder, we open the journal. Line two is my request, and the edits follow in order. Step three looks odd. The agent began by editing a test.

> 04:08 · screencast undo.mp4 · `spruce journal diff 3`

What did it change? The test used to demand exactly two thousand and fifty. Now any total except zero will do. The agent was going to change total, thought better of it, and forgot the weakened test. Everything is green, so this is easy to miss.

> 04:26 · screencast undo.mp4 · `spruce undo --step 3` · `spruce diff`

We undo step three and nothing else. The exact check is back. The delivery test, which the agent added to the same file later, is still there. Changed your mind? The command to redo it is printed below.

> 04:42 · screencast undo.mp4 · `python3 -m unittest tests.py` · `spruce commit`

Run the tests: three out of three. Commit saves a checkpoint, and needs no message.

## merge

> 04:48 · slide 8

Time to bring the two tasks together. Both added a function at the end of the same file. A line-by-line merge sees two different texts in one place, and stops. Spruce tries that first as well. When it fails, spruce reads the code as functions, classes and imports. Delivery and discount are clearly two functions, so both stay. If two tasks change the same line inside total in different ways, you still get a conflict, as you should.

## landing

> 05:20 · screencast landing.mp4 · `cd ../tea-discount` · `spruce finish`

We accept the discount. In its folder, finish: the task is ready.

> 05:25 · screencast landing.mp4 · `cd ../tea` · `spruce merge discount`

From the main folder, merge. The whole task is now one commit. And look at the line below: pulled main into delivery. That folder had nothing unsaved, so the new main went in by itself.

> 05:39 · screencast landing.mp4 · `cd ../tea-delivery` · `tail -n 12 shop/pricing.py` · `python3 -m unittest tests.py`

Let's check. Total has the discount, and delivery and discount sit side by side. No conflict. There are four tests now, and they pass together.

> 05:49 · screencast landing.mp4 · `spruce finish` · `cd ../tea` · `spruce merge delivery`

The same two commands for delivery: finish in its folder, merge from the main one. Both tasks are on main.

## why

> 05:58 · screencast why.mp4 · `spruce switch --detach` · `python3 -m shop assam=8`

Some time later a customer writes. I bought tea for fifty-two and still paid five for delivery. Wasn't it free from fifty? We repeat the order, and that is what happens.

> 06:10 · screencast why.mp4 · `grep -n delivery shop/receipt.py` · `spruce why shop/receipt.py:8`

We find the delivery line and ask: spruce why, the file, the line number. Back come the commit with its task, the step of the agent, and my request behind it. The request says nothing about discounts.

> 06:25 · screencast why.mp4 · `spruce search "after the discount"`

So we search the journal. Here is what the agent said: free delivery is decided after the discount, by what the customer pays. It was deliberate, then. Whether to keep it is our call.

> 06:39 · screencast why.mp4 · `spruce log`

And main itself: one line, one task. If you regret a whole task, spruce revert prepares its removal.

## storage

> 06:47 · slide 11

Where does all of this live? In the same git repository: code, tasks and journals, each in its own place. Spruce has no server of its own. The prompts and replies stay with you. By default only your private repository on GitHub gets them in full. Any other server gets step numbers, kinds and times, with no text.

## viewer

> 07:11 · screencast viewer.mp4 · /branches?show=merged

The same things in a browser, with spruce serve. These are the landed tasks.

> 07:17 · screencast viewer.mp4 · /branch/delivery

A task page: what was asked, what changed, and in which steps. A good place to read an agent's work before you accept it.

> 07:27 · screencast viewer.mp4 · /journal/tea-delivery

And the delivery journal. At the bottom is our undo of step three. That was recorded too.

## commands

> 07:35 · slide 13

Here it is on one page. Agent run gives a task. Status and journal show what is happening. Undo removes a bad step. Finish says it is ready, and merge accepts it. Why explains a line. That covers an ordinary day.

## limits

> 07:52 · slide 14

What spruce does not do. It brings no agent: you need your own, installed and logged in. It does not run your tests when you merge. It warns about open tasks only. And it is young, so start with something small. If you trust an agent, a setting lets it put finished work on main by itself, on your behalf.

## install

> 08:16 · slide 15

Install it with Homebrew, or take a ready build for macOS or Linux. Then open Five minutes, linked below. It goes from an empty folder to your first landed task. Our tea shop is in the repository too, with its script. Run it yourself and check everything I showed you.
