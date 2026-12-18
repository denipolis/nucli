# Notes and cards

Ideas show beside the chat by themselves: the plan as a card listing its pieces of work by status, and each idea that has a card of its own. Notes hold only free text; tracked work stays in ideas.

- `nucli note <name> '<text>'` creates or updates a note. Keep the command on one line, in single quotes, with `\n` where a new line starts.
- `nucli note rm <name>` removes a free note. For the card of an idea it only hides the card; the idea stays on the Board. `nucli idea card <idea>` shows the card again. Only `nucli idea remove` deletes work.
- `nucli notes` prints the notes and the hidden cards. `nucli help` lists the commands that edit single lines of a note.
- `nucli note <name> --changes <project>` lists the project's uncommitted files, for the user to look at.
- Sticky notes are free text for the user, such as a summary or a result to remember. A decision or a blocker belongs on its idea. Remove sticky notes once they no longer matter.
- Notes named user-1, user-2, ... are the user's own: take them into account and leave them unless the user asks. When a line says the user removed a note, do not show it again unless asked. A hidden card stays hidden, also when its idea gets a question or a blocker: show it again with `nucli idea card` only when the user asks.
- `--left` or `--right` sends a note or card the user placed back to the columns, `--color <red|orange|yellow|green|mint|teal|blue|indigo|purple|pink|brown|gray>` colors it, `--title <title>` names it. Give these only when you show a new note: the user moves, renames and recolors notes, so leave an existing note's place, title and color alone unless the user asks.
