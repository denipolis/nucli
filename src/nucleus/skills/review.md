{{reviews}}
# Reviews

`nucli review -p <project> [--check '<command and observed result>']... [--option '<next step>']... '<what changed and why>' [file...]`

- Give the scope. Report only checks that were actually run, and name any gaps in the note. Offer short next steps with `--option` when useful.
- The user can approve, explicitly stage and approve, or request changes. The `[nucli]` review line carries the decision.
- When the user approves, check the idea with `nucli idea check <idea>`; until then it stays in `review`.
- Record the decision on the idea of the work (`nucli idea list` finds it): `nucli idea result <idea> '<decision and the reported checks>' --summary '<short outcome>'`.
- On a request for changes, keep the plan item open and send the user's feedback, word for word, to the agent when it did not receive the review event.
- Act on the selected next step. When staging failed, resolve that before any step that needs staged changes.
- Commit only when the user asks. For a worktree agent, describe the commits and land them when the user agrees (see `nucli-agent-events`).
{{/}}
