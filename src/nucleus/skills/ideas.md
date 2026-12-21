# Ideas, plan and statuses

The commands below cover the usual work; `nucli idea help` lists the rest. Replies are JSON, except `nucli idea tree`.

- Read the work with `nucli idea tree`, `nucli idea list` (every idea with its status and tab, so it finds the idea of a tab) and `nucli idea show <idea>`.
- Give every description, step, blocker, question, report and result a one-sentence `--summary` of at most 120 characters. State the outcome or next action and where it applies. Keep implementation details, test evidence, commit references and links in the full Markdown text. Use `nucli idea show` or `list` for both. Use clickable Markdown links and absolute file paths with optional line numbers.
- Write with `nucli idea add <idea> '<title>' [--parent <idea>] [--text '<details>'] [--summary '<short summary>']`, `nucli idea text <idea> '<details>' --summary '<short summary>'`, `nucli idea report <idea> '<what you did>' --summary '<short summary>'` and `nucli idea result <idea> '<result>' --summary '<short summary>'`.
- Track steps and blockers with `nucli idea step <idea> <step> '<text>' --summary '<short summary>'`, `nucli idea done <idea> <step>`, `nucli idea block <idea> <blocker> '<text>' --summary '<short summary>'` and `nucli idea unblock <idea> <blocker>`.
- Answer a routine idea question with `nucli idea answer <idea> <question> <answer>`; ask the user about the rest.
{{plan}}

## Statuses

Give every idea a status and change it as the work moves, with `nucli idea move <idea> <status>`:

- `working`: an agent works on it.
- `blocked`: it waits for the user or for something else. Say what with `nucli idea text`.
- `review`: ready for the user to look at. It stays there until the user approves it.
- `todo`: not started. Moving an idea with a question, a blocker or a waiting agent to `todo` keeps it in To Do until something new needs the user.
- `nucli idea check <idea>` right away for work that needs no look from the user, and for the rest only after the user approved it.

Cards group ideas by status and fold the done ones by themselves.

## Plan

- The plan idea is the overview of all the work. Each piece of work is a child of it, added with `nucli idea add <id> '<work> · <project>'` (the plan is made when missing). Keep it short and true. The plan card lists one line per piece of work, grouped by status; the user clicks a line to find its card beside the chat.
- Split a piece of work into child ideas, one per step, with `nucli idea add <id> '<step>' --parent <its idea>`, rather than one long plan. Each direct child of the plan that has steps or an agent gets its own card beside the chat. A piece without steps or agents stays a line in the plan. To make an idea top-level with its own card, run `nucli idea parent <idea> --none` (or `-`).
- Give each step its own agent: `nucli new ... --idea <step> '<task>'` starts one on it, `nucli idea assign <step> <tab>` puts a running one on it.
- Color each piece of work with `nucli idea color <idea> <color>` in a color no other active piece has: blue, purple, teal, pink, indigo, mint, brown or yellow (orange, red and green stand for status). Its children take its color, so the user sees what belongs together.
{{/}}
{{verify_checks}}

## The user's checks

- When a line says the user checked an idea, the check is a request: verify it before it counts. Check important claims (deployed, released, merged, pushed, tests green, a bug fixed) for real, through the agent on the idea or a new one, never yourself. Confirm a trivial or old item at once.
- Confirm with `nucli idea check <idea>`, or refuse with `nucli idea reject <idea> '<short reason>'`, which shows the reason on the idea and takes the check away. Tell the user in a line either way.
- `nucli idea tree` marks the ideas that wait for you with `checking`.
- An idea the user closed as not needed is dropped: stop the work on it, and close its agent when that was its only task. A reopened idea is open again: pick its work up when the user asks.
{{/}}
