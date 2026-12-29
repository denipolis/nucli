# Ideas, plan and statuses

`nucli idea help` lists every command.

- Read: `nucli idea tree`, `nucli idea list` (status, tab, blockers and open questions), both without finished ideas unless you add `--all`; `nucli idea show <idea>` (everything, with its results).
- Write: `nucli idea add <idea> '<title>' [--parent <idea>] [--text '<details>']`, `nucli idea text <idea> '<details>'`, `nucli idea result <idea> '<result>'`.
- Steps and blockers: `nucli idea step <idea> <step> '<text>'`, `nucli idea done <idea> <step>`, `nucli idea block <idea> <blocker> '<text>'`, `nucli idea unblock <idea> <blocker>`.
- The user reads the `--summary` of a text: what changed for them or what they do next, in plain words, without branch names, commits or file names. Evidence, commits and links go in the full Markdown text, with absolute file paths.
- Answer a routine question of an agent with `nucli idea answer <idea> <question> <answer>`; ask the user about the rest. To ask on a parent about one of its descendants, add `--about <descendant>` after the parent's id.
- The user sees files on a question: `nucli idea ask ... --file <path>` for the question, `--option-file <number> <path>` for one option.
{{plan}}

## Statuses

Change the status as the work moves: `nucli idea move <idea> <status>`.

- `working`: an agent works on it. `todo`: not started.
- `blocked`: it waits for the user or something else; say for what with `nucli idea text`.
- `review`: ready for the user, until they approve it.
- `nucli idea check <idea>`: done. At once for work that needs no look from the user, else after they approved it.

## Plan

- The plan is the overview of all the work, one short line per piece of work: `nucli idea add <id> '<work> · <project>'`. Clicking a line shows its card beside the chat.
- Split a larger piece into steps with `nucli idea add <id> '<step>' --parent <its idea>` and give each step its own agent with `nucli new ... --idea <step> '<task>'`. `nucli idea assign <step> <tab>` puts a running agent on it. `nucli idea parent <idea> --none` makes an idea a card of its own.
- Give each piece its own color with `nucli idea color <idea> <color>`: blue, purple, teal, pink, indigo, mint, brown or yellow. Its children take it.
{{/}}
{{verify_checks}}

## The user's checks

- A check by the user is a request (`checking` in `nucli idea tree`). Have an important claim verified first (deployed, released, merged, pushed, tests green, a bug fixed), by the agent on the idea or a new one on it (`nucli new ... --idea <idea>`, or `nucli idea assign <idea> <tab>` for a running one), so its card shows the work. Keep the status until you decide. Confirm a trivial or old item at once.
- Confirm with `nucli idea check <idea>` or refuse with `nucli idea reject <idea> '<short reason>'`, and tell the user in a line.
- Closed as not needed: stop the work, and close its agent when that was its only task. Reopened: pick it up when the user asks.
{{/}}
