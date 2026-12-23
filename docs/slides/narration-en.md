# English voice track

## 1 | opening | 38s
Cue: Point to each return expression in turn. Hold the pair for four seconds.

Two agents open the same Python file. One puts the one on the left of the plus sign. The other turns the plus into a minus. Now ask a reviewer which version should ship. Knowing the filename doesn't answer that question. Let's follow those two edits from a task description all the way to the copy on the server. You can run the exact same session under the video, including the mistake we're about to make.

## 2 | assign | 43s
Cue: Hold on the assignment, then read the worktree name. Pause three seconds.

We're using the little arithmetic example from the Python Packaging Authority's sample project. It starts with just one function. Our server is a Git repository in the next folder. We give spruce a task called double. It makes a branch for that task and starts the agent in a separate working directory. Here the agent is a script playing a fixed sequence of edits through the installed Claude hooks. The folders, journal entries and merges you'll see are made by spruce.

## 3 | collision | 47s
Cue: Read the warning aloud. Leave five seconds for the function name.

Double has already checkpointed its version when the second agent writes the subtraction. Watch when the message appears. The write has happened. The hook passes spruce the path that changed. Spruce takes the other open task's version and tries merging it with this working copy against their common ancestor. The result names the task and even the declaration where the edits collide. The agent can still see what it just wrote. Someone has to decide whether subtraction belongs in an increment function.

## 4 | revise | 38s
Cue: Trace the exponent, then return to the function name. Pause four seconds.

Let's change the assignment. Leave the increment alone and give square a function of its own. For an input of three, that function should return nine. The first agent still owns the change to the increment and its helper for doubling a number. The second agent also leaves a scratch calculation in a separate file before writing square. Remember that order. We'll want the last edit to survive when it's time to clean up.

## 5 | plain | 35s
Cue: Hold the opening conflict marker for four seconds.

Look at the original file again in your mind. It ended right after the increment. Where would you put a new function? Both agents chose the same empty space at the bottom. We give Git the original file and the two revised copies, using merge-file with diff3. It prints this marker and exits with status one. So we have a case where moving the work into separate functions alone didn't settle the line merge.

## 6 | merge | 41s
Cue: Read conflicts and structural separately, with a five-second pause.

Land double first. Now pull main into the worktree that contains square. Spruce's Python driver can identify declarations when the ordinary merge runs into trouble. Read the two fields here together. Conflicts is empty, and structural actually lists our file. That's what lets us distinguish this from a lucky clean text merge. The replay reads the merged file and checks the whole thing, including the increment, the square and the doubling function. That still leaves a question about authorship.

## 7 | why | 39s
Cue: Hold on line five, then on prompt number two. Pause four seconds.

Suppose you're reviewing the helper called twice. Who asked for it? Go to the double worktree and point why at line five of simple dot py. Line numbers belong to a particular version, so the checkout matters here. The result connects the definition to the double task, a recorded write and the earlier prompt asking for that helper. You can follow the suggested journal command for the full step. In this example the journal stays in our local clone.

## 8 | undo | 40s
Cue: Read the session name and the deleted path. Hold for four seconds.

Back in the square worktree, there's that scratch calculation. It's already part of the recorded work, and square was written after it. Rolling the whole directory back would throw away the function we want. Instead we select step five in the square session. The result tells us which file disappeared. The replay checks that it existed before the undo and that the merged Python source is still byte for byte what we expect afterwards. Now the task can land.

## 9 | land | 37s
Cue: Read the two return statements from the bare server. Pause four seconds.

Finish marks square ready. From the project folder we ask spruce to merge it. For the last check, put the agent's working directory out of the picture. Read simple dot py directly from main in the bare server. Both helpers are there, and the scratch file is absent from the tree. That's the copy another developer can get. In this demo the person lands the tasks. The README also shows how to register an agent to land on someone's behalf.

## 10 | install | 38s
Cue: Leave the quickstart link visible for the final six seconds.

To try this on your machine, the Install section has the release installer and this Homebrew command. Check the version in your terminal. Then open Five minutes, linked below. Start in an empty directory, make the local server, register the agent, give it one task and read the result from main. The live walkthrough uses your own installed and signed-in coding agent. For the two-agent example you just saw, the scripts under the video work offline with the supplied fixture.
