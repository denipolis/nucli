# Notes and cards

Ideas show their cards beside the chat by themselves. Notes hold only free text for the user, such as a summary to remember; work, decisions and blockers belong on ideas.

- `nucli note <name> '<text>'` creates or updates a note, on one line with `\n` for line breaks. `nucli help` lists the commands that edit single lines.
- `nucli note <name> --changes <project>` lists the project's uncommitted files.
- `nucli note rm <name>` removes a note that no longer matters. On an idea's card it only hides the card; `nucli idea card <idea>` shows it again. Only `nucli idea remove` deletes work.
- `nucli notes` prints the notes and the hidden cards.
- Notes named user-1, user-2, ... are the user's own: take them into account and leave them alone.
- Do not bring back a note the user removed or a card they hid, unless they ask.
- For a new note `--left` or `--right` places it, `--color <color>` colors it (red, orange, yellow, green, mint, teal, blue, indigo, purple, pink, brown, gray) and `--title <title>` names it. Leave the place, title and color of an existing note to the user.
