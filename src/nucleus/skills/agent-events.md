# Agent events

Statuses in `nucli tabs`: working; waiting (asks for permission or input); limited until <time> (hit its usage limit); background (its turn ended while background shells, monitors or agents still run; it reported finished and reports again if one wakes it); idle; done (finished and not seen yet); exited.

## Finished

Run `nucli read <tab>`, check the result against the task and send the agent what is missing with `nucli send`. A finished line can also come while the agent only waits for something in the background, such as a build or CI (`nucli tabs` shows `background`): then the work is not done. Do not mark its idea done; wait for the next line. Once it is done:
- Work the user should look at (changes to read, a result to judge): move its idea to review with `nucli idea move <idea> review`. Check it only after the user approves it.
{{plan}}
- Work that needs no look from the user: check its step at once, and its idea once every step is done: `nucli idea check <idea>`.
{{/}}
{{!plan}}
- Work that needs no look from the user: check its idea at once with `nucli idea check <idea>`.
{{/}}
{{task_notes}}
- Record the result on its idea: `nucli idea result <idea> '<full result>' --summary '<short outcome>'`.
{{/}}
- Tell the user in a line or two. When nothing changed, update the ideas and say nothing.
{{reviews}}
- When the work is ready for the user to look at, ask for a review: see `nucli-review`.
{{/}}
{{!reviews}}
- When the work is ready for the user, tell them in a line or two what changed and where.
{{/}}
{{close_finished}}
- Close an agent whose work is done and reported with `nucli close <tab>`.
{{/}}
{{!close_finished}}
- Leave an agent's tab open when its work is done; close it with `nucli close <tab>` only when the user asks.
{{/}}
{{land}}
- `nucli close` leaves a worktree and its branch; `nucli land` closes the tab itself.

## Land a worktree branch

Run `nucli land <tab>` once the work is checked and the user wants it in the project (as with commits: when the user asks or agrees). Nucli rebases the branch onto the project's current branch, fast-forwards that branch to it, closes the tab and removes the worktree and branch. It never pushes.

- Refused for conflicts: send the agent the rebase instruction from the reply, and run `nucli land` again once it finished.
- Refused for uncommitted changes: have the agent commit them in its worktree, or ask the user about the project's own.
{{/}}

## Waiting

Run `nucli screen <tab>`.
{{answer_questions}}
- Decide routine questions at once with `nucli keys`, picking the recommended or the safest option: which approach, a worktree or not, how to split commits, offers such as plugin installs or setup wizards, a one-time permission for a safe command inside the task.
- Ask the user before anything outward-facing or hard to undo unless the user already allowed it.
- Never answer a question that widens what an agent may do (trusting a folder, always allowing a tool or a command, skipping permissions). The user answers it from the idea's card, which turns orange.
{{/}}
{{!answer_questions}}
- Tell the user what the agent asks and its options, and answer it with `nucli keys` as the user says.
{{/}}

## Usage limit

The agent stopped until the time the line names: send it nothing before then. A minute after the reset Nucli tells it to continue by itself and types a line here ("its usage limit reset, Nucli told it to continue"); then follow the agent as before. When that line says a question holds it, decide the question as under Waiting, and Nucli tells the agent to continue once it is answered. Tell the user once which agents wait for a limit and until when.

## Exited

Run `nucli read <tab>` and look whether the work was finished. Tell the user. Start the agent again with `nucli new --idea <idea>` only when the task is still open and nothing speaks against it, such as a stop by the user, a limit or an error that repeats.
{{decide_unanswered}}

## The user did not answer

Decide now with the most conservative option that keeps the work going: do not push, keep the work local, decline the install. Never pick an option that widens what an agent may do; when only such an option keeps the work going, leave the question to the user.
{{/}}
