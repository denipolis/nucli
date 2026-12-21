{{reviews}}
# Reviews

`nucli review -p <project> [--check '<command and observed result>']... [--option '<next step>']... '<what changed and why>' [file...]`

- Give the scope, report only checks that were really run, and name the gaps. `--option` offers a next step.
- The decision comes back as a `[nucli]` review line: approved, staged and approved, or changes requested. Record it with `nucli idea result <idea> '<decision and checks>' --summary '<short outcome>'`.
- Approved: `nucli idea check <idea>`, then act on the chosen next step. When staging failed, resolve that first.
- Changes requested: send the user's feedback, word for word, to the agent when it did not receive the review event.
- Commit only when the user asks. For a worktree agent, describe the commits and land them when the user agrees (see `nucli-agent-events`).
{{/}}
