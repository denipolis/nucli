# Keybindings

Defaults below. Every command can be rebound under Settings, Keybindings, or in `keybindings.json` (palette: "Open Keybindings File"): `{"cmd-t": "new_shell", "cmd-shift-d": null}`. Keys use `cmd`, `ctrl`, `alt`, `shift` and names like `enter`, `escape`, `tab`, `space`, `left`, `pageup`, `f7`; `null` removes a default, and `{"-cmd-d": "split_right"}` removes it from that command only. A command can have several keys. The command palette shows each command's name and current key.

On Linux and Windows every default is the macOS key with `cmd` replaced by `ctrl`: `cmd-t` is `ctrl-t`, `cmd-shift-p` is `ctrl-shift-p`, `cmd-alt-w` is `ctrl-alt-w`, and keys that already use `ctrl` on macOS stay as they are. Exceptions, where the translated key would clash or the platform has its own convention:

- Full screen is `f11`, because `ctrl-cmd-f` would become `ctrl-f`, which is `find`.
- Find next and previous are `f3` and `shift-f3`, because `ctrl-g` is `go_to_line` in the file view, as on macOS.
- Go back and forward are `alt-left` and `alt-right`, because `ctrl--` is `font_smaller`.
- Copy, paste, select all and clear in a terminal are `ctrl-shift-c`, `ctrl-shift-v`, `ctrl-shift-a` and `ctrl-shift-k`, as in Linux terminals and Windows Terminal, because `ctrl-c`, `ctrl-v`, `ctrl-a` and `ctrl-k` belong to the program in the terminal. On Windows `ctrl-c` also copies while text is selected and interrupts otherwise, and `ctrl-v` pastes.
- Minimize, Hide Nucli and Hide Others have no key.

While a terminal shows and has focus, `ctrl-d`, `ctrl-e`, `ctrl-l`, `ctrl-o` and `ctrl-w` go to the program in it (end of input, end of line, clear screen, an agent's transcript, delete word), like every `ctrl` letter Nucli does not bind (`ctrl-a`, `ctrl-b`, `ctrl-c`, `ctrl-g`, `ctrl-k`, `ctrl-r`, `ctrl-u`, …). There `toggle_chat` is `ctrl-shift-e`, `add_to_chat` is `ctrl-shift-l` and `close` is `ctrl-f4`; split right and open project are in the menus and the palette. `ctrl-f`, `ctrl-j`, `ctrl-n`, `ctrl-p`, `ctrl-q` and `ctrl-t` keep their commands in a terminal; the arrows and `shift-enter` do their shell jobs. An agent tab's chat view keeps these keys for Nucli, also while a question card sends other keys to the agent. A key bound in `keybindings.json` takes precedence over the terminal. Inside the file view and text inputs the usual `ctrl-c`, `ctrl-v`, `ctrl-x`, `ctrl-a`, `ctrl-z`, `ctrl-shift-z` and `ctrl-s` work.

| Command | Name | macOS | Linux, Windows |
|---|---|---|---|
| New workspace | `new_workspace` | `cmd-n` | `ctrl-n` |
| New shell (last used), hold for the shell picker | `new_shell` | `cmd-t` | `ctrl-t` |
| New agent (last used), hold for the agent picker | `new_agent` | `cmd-shift-t` | `ctrl-shift-t` |
| Shell picker | `new_shell_picker` | | |
| Agent picker | `new_agent_picker` | | |
| New tab picker | `new_tab_picker` | | |
| New tab in another folder | `new_tab_in_folder` | `cmd-alt-shift-t` | `ctrl-alt-shift-t` |
| New tab without project | `new_tab_without_project` | | |
| Move tab or panel terminal out of its project | `move_out_of_project` | | |
| Go to Nucleus Chat | `toggle_nucleus` | `cmd-j` | `ctrl-j` |
| Nucleus: ask from anywhere (in Nucleus mode: back to its chat) | `ask_nucleus` | `cmd-shift-j` | `ctrl-shift-j` |
| Agent tab: switch between chat and terminal | `toggle_chat` | `cmd-e` | `ctrl-e` |
| Add the file or its selected lines, or a terminal's selected text, to the agent's chat; a file in Nucleus mode goes to the Nucleus chat | `add_to_chat` | `cmd-l` | `ctrl-l` |
| Mark up the last picture or video attached to the chat | `mark_up` | `cmd-shift-m` | `ctrl-shift-m` |
| Copy the shown agent tab's conversation as Markdown | `copy_chat` | | |
| Nucleus: resume its conversation in a new process | `restart_nucleus` | | |
| Nucleus: start an empty conversation | `new_nucleus_conversation` | | |
| Nucleus: choose the agent that runs it | `choose_nucleus_agent` | | |
| Nucleus: Memory | `nucleus_memory` | | |
| Nucleus: pin a note of your own | `new_nucleus_note` | | |
| Attach a note as a quote to the message you send | `attach_note` | | |
| Nucleus: flash the note of an idea | `show_idea` | | |
| Nucleus: answer an agent's idea question | `answer_idea_question` | `cmd-alt-j` | `ctrl-alt-j` |
| Open project | `open_project` | `cmd-o` | `ctrl-o` |
| Open project on another computer | `open_project_elsewhere` | | |
| Command palette: commands, files, tabs, projects, workspaces, agents and conversations | `command_palette` (also `quick_open`) | `cmd-p` | `ctrl-p` |
| Command palette on commands only (`>`) | `show_commands` | `cmd-shift-p` | `ctrl-shift-p` |
| Close file tab, else tab | `close` | `cmd-w` | `ctrl-w` |
| Close project | `close_project` | `cmd-shift-w` | `ctrl-shift-w` |
| Rename tab | `rename_tab` | | |
| Split right / down (file view: active file into a new group) | `split_right` / `split_down` | `cmd-d` / `cmd-shift-d` | `ctrl-d` / `ctrl-shift-d` |
| Close split (file view: merge the group) | `close_split` | `cmd-alt-w` | `ctrl-alt-w` |
| Focus split left / right / up / down | `focus_left` … | `cmd-alt-left` … | `ctrl-alt-left` … |
| Terminal panel: show and focus or hide (Nucleus: expand and focus, or collapse to its top bar) | `toggle_terminal` | ``ctrl-` `` | ``ctrl-` `` |
| New terminal in the panel | `new_terminal` | ``ctrl-shift-` `` | ``ctrl-shift-` `` |
| Tab switcher (hold the modifier, release to switch) | `tab_switcher` / `tab_switcher_back` | `ctrl-tab` / `ctrl-shift-tab` | `ctrl-tab` / `ctrl-shift-tab` |
| Next / previous tab | `next_tab` / `previous_tab` | `cmd-shift-]` / `cmd-shift-[` | `ctrl-shift-]` / `ctrl-shift-[` |
| Collapse or expand a dock | `toggle_left_dock` / `toggle_right_dock` / `toggle_top_dock` / `toggle_bottom_dock` | | |
| Reset the panel layout | `reset_layout` | | |
| Filter the shown list | `filter_list` | `cmd-alt-f` | `ctrl-alt-f` |
| Show Projects / Agents / History (conversations) | `show_projects` / `show_agents` / `show_history` | | |
| Turn Uplink on or off | `toggle_uplink` | | |
| Uplink: add a device to the network (shows a one-time code) | `pair_device` | | |
| Show Files / Changes / History (commits) | `show_files` / `show_changes` / `show_commits` | | |
| Find in files (shows Search) / replace in files | `find_in_files` / `replace_in_files` | `cmd-shift-f` / `cmd-shift-h` | `ctrl-shift-f` / `ctrl-shift-h` |
| Next / previous search result (file view and Search) | `next_search_result` / `previous_search_result` | `f4` / `shift-f4` | `f4` / `shift-f4` |
| Full screen | `toggle_full_screen` | `ctrl-cmd-f` | `f11` |
| Font bigger / smaller / reset | `font_bigger` … | `cmd-=` / `cmd--` / `cmd-0` | `ctrl-=` / `ctrl--` / `ctrl-0` |
| Image zoom in / out / fit (focused image view) | `font_bigger` … | `cmd-=` / `cmd--` / `cmd-0` | `ctrl-=` / `ctrl--` / `ctrl-0` |
| Play or pause, back / forward 5 seconds, sound on or off (focused video view, fixed keys) | | `space`, `left` / `right`, `m` | `space`, `left` / `right`, `m` |
| Markup editor: tools / colors, undo / redo, confirm, cancel (fixed keys) | | `1` to `6` / `7` to `9`, `cmd-z` / `cmd-shift-z`, `enter`, `escape` | `1` to `6` / `7` to `9`, `ctrl-z` / `ctrl-shift-z`, `enter`, `escape` |
| Markup editor of a video: play or pause, back / forward 1 second (with `shift` 0.1 second) (fixed keys) | | `space`, `left` / `right` | `space`, `left` / `right` |
| Clear terminal and scrollback | `clear` | `cmd-k` | `ctrl-shift-k` |
| Find / next / previous | `find` / `find_next` / `find_previous` | `cmd-f` / `cmd-g` / `cmd-shift-g` | `ctrl-f` / `f3` / `shift-f3` |
| Replace in the file view | `replace` | `cmd-r` | `ctrl-r` |
| Copy / paste / select all in a terminal (on Windows `ctrl-c` also copies while text is selected, otherwise it interrupts, and `ctrl-v` pastes) | `copy` / `paste` / `select_all` | `cmd-c` / `cmd-v` / `cmd-a` | `ctrl-shift-c` / `ctrl-shift-v` / `ctrl-shift-a` |
| Undo / redo / cut in the file view | `undo` / `redo` / `cut` | `cmd-z` / `cmd-shift-z` / `cmd-x` | `ctrl-z` / `ctrl-shift-z` / `ctrl-x` |
| Save file | `save` | `cmd-s` | `ctrl-s` |
| Next / previous change | `next_change` / `previous_change` | `f7` / `shift-f7` | `f7` / `shift-f7` |
| Go to definition (also `cmd`-click, `cmd-alt`-click opens it to the right) | `go_to_definition` | `f12` | `f12` |
| Find references (a list of the name's matches in the project) | `find_references` | `shift-f12` | `shift-f12` |
| Go to symbol in file | `go_to_symbol` | `cmd-shift-o` | `ctrl-shift-o` |
| Go to line (`line` or `line:column`) | `go_to_line` | `ctrl-g` | `ctrl-g` |
| Browse the folder of the shown file (the breadcrumbs' list) | `browse_folder` | `cmd-shift-.` | `ctrl-shift-.` |
| Show the Markdown file formatted or as source | `toggle_formatted` | `cmd-shift-v` | `ctrl-alt-v` |
| Go back / forward (also the mouse's back and forward buttons) | `go_back` / `go_forward` | `ctrl--` / `ctrl-shift--` | `alt-left` / `alt-right` |
| Hide the file view | `hide_file_view` | `escape` | `escape` |
| Settings (opens and closes) | `open_settings` | `cmd-,` | `ctrl-,` |
| Settings file | `open_settings_file` | | |
| Settings of the current project | `project_settings` | | |
| Keybindings in settings | `open_keybindings` | | |
| Keybindings file | `open_keybindings_file` | | |
| Select theme | `select_theme` | | |
| Import theme / open themes folder | `import_theme` / `open_themes_folder` | | |
| Select language of the shown file | `select_language` | | |
| Rename / delete workspace | `rename_workspace` / `delete_workspace` | | |
| Detect agents / shells | `detect_agents` / `detect_shells` | | |
| Toggle notifications | `toggle_notifications` | | |
| Turn keep awake on or off | `toggle_keep_awake` | | |
| Quit | `quit` | `cmd-q` | `ctrl-q` |

In Direct, ``ctrl-` `` hides the terminal panel when focused. While a shell in the terminal panel has focus, `close`, `tab_switcher`, `tab_switcher_back`, `next_tab` and `previous_tab` act on the panel's shells instead of the tabs.

In Nucleus mode, `next_tab` and `tab_switcher` cycle forward through the open tabs, including the pinned Chat tab. `previous_tab` and `tab_switcher_back` cycle backward. `close` closes the active view and leaves a watched session running. Chat stays pinned. `toggle_nucleus` selects Chat from either mode. `toggle_terminal` collapses the terminal panel to its top bar whenever it is expanded, and expands and focuses it when it is collapsed.

For idea questions, `answer_idea_question` offers a picker when several are pending, then flashes the idea note and opens the answer dialog. Use `up` and `down` to choose a suggestion or type an answer. `enter` sends and `esc` cancels.

Terminal keys on macOS (fixed): `cmd-left` / `cmd-right` line start / end, `cmd-backspace` delete to line start, `alt-left` / `alt-right` word back / forward, `alt-backspace` delete word back, `alt` + key sends Meta (`ESC` prefix).

Find and replace in the file view: `enter` / `shift-enter` next and previous match, `tab` moves between the fields, `enter` in the replace field replaces and moves on, `cmd-enter` (`ctrl-enter`) replaces all, `esc` closes. Toggles: `cmd-alt-c` match case, `cmd-alt-w` whole word, `cmd-alt-r` regular expression, `cmd-alt-p` preserve case, `cmd-alt-l` in selection (`ctrl-alt-c`, `ctrl-alt-w`, `ctrl-alt-r`, `ctrl-alt-p`, `ctrl-alt-l` on Linux and Windows).

Search view: `enter` searches at once, `tab` moves between the fields, `cmd-enter` (`ctrl-enter`) replaces all, `esc` returns focus to the viewport. The toggles use the same keys as the file view's find bar, without `cmd-alt-l`.

Chat input of an agent tab: `enter` sends (queues while the agent works), `cmd-enter` (`ctrl-enter` on Linux and Windows) sends at once, also the queued messages, while Claude Code, Codex or pi works (`send now`), `shift-enter` or `alt-enter` starts a new line (with "Send with" on the Chat page of Settings set to `Cmd Enter`, `enter` starts a new line, `cmd-enter` sends and `cmd-shift-enter` sends at once), `up` and `down` move between lines and recall earlier messages from the first or last line, `down` past the latest one brings back the draft and never clears it (`up` in the empty input takes the queued messages back while Claude Code or pi works), `esc` interrupts a working agent, else drops the selection, then the quote. While the `@` file or `/` command list shows, `up` and `down` move in it, `tab` or `enter` inserts the chosen one and `esc` closes it. In the dialog that opens when Claude Code's prompt cache expired, `up` and `down` move, `enter` chooses, `1` to `3` choose at once and `esc` cancels. `cmd-c` copies the chat's selection when the input has none. `pageup` and `pagedown` scroll the conversation by most of its height; `cmd-up` and `cmd-down` (`ctrl-up` and `ctrl-down` on Linux and Windows) scroll to the previous or next message of the user, `cmd-down` past the last one to the end; on macOS they first move the cursor to the start or end of the input when it is not there yet.

Text inputs (the chat input, the find and search fields, the palette) edit like native text fields: `alt-left` / `alt-right` move by word, `cmd-left` / `cmd-right` or `home` / `end` to the start or end of the line, `cmd-up` / `cmd-down` to the start or end of the text, and `shift` with any move selects. `alt-backspace` / `alt-delete` delete a word, `cmd-backspace` / `cmd-delete` delete to the start or end of the line, `cmd-z` / `cmd-shift-z` undo and redo, and the Emacs keys `ctrl-a`, `ctrl-e`, `ctrl-b`, `ctrl-f`, `ctrl-d`, `ctrl-h` and `ctrl-k` work. On Linux and Windows the word keys use `ctrl`, the text start and end are `ctrl-home` / `ctrl-end`, undo is `ctrl-z` and redo `ctrl-shift-z` or `ctrl-y`.

Command palette: `up` and `down` move, `pageup` and `pagedown` move by 10 rows, `enter` runs or opens, `cmd-enter` (`ctrl-enter`) opens a file in the default app, `esc` closes. A query that starts with `>` searches commands only.

Board: `cmd-f` (`ctrl-f`) goes to the search field. There, `enter` or `down` goes to the first card found, `tab` opens the project list, and `esc` clears the text, then the projects, then goes back to the cards, where `esc` also clears the filters.

Settings: typing searches, and `cmd-f` (`ctrl-f`) goes back to the search field. `down` goes from the search to the rows, `up` and `down` move between them, and `up` on the first row returns to the search. `left` and `right` change a value, `space` flips a switch, `enter` opens a list or edits a field, `backspace` resets the row, `tab` and `shift-tab` go to the next and previous page, in search results to the next and previous group (inside a field, to the next and previous field), `cmd-enter` (`ctrl-enter`) opens the page of the selected result, `esc` clears the search and then closes. On the Agents page `enter` or `right` goes from the list into the agent, `up` from its first row goes back, `space` turns it off or on, and `alt-up` and `alt-down` move it. On the Status chips page `space` shows or hides the selected chip, and `left` and `right` move it. On the Keybindings page `enter` records a new key: press it, `backspace` clears the key, `esc` cancels.

Memory of the Nucleus: typing searches, `up` and `down` move, `pageup` and `pagedown` move by 10 rows, `enter` opens, and `esc` clears the search and then closes. On a memory `enter` edits it, `backspace` deletes it, `esc` or `left` goes back to the table, and the arrow and page keys scroll; while editing, `cmd-s` or `cmd-enter` (`ctrl-s`, `ctrl-enter`) saves and `esc` cancels.

Model picker in the settings: typing filters or names a model, `enter` chooses it and `esc` closes. Where several models can be chosen, `enter` ticks and unticks with the list open, and `cmd-enter` (`ctrl-enter`) makes the selected one the default.

New tab picker: arrows, `enter`, `1`–`9` launch the numbered agent or shell, `esc` closes. Rows under CONVERSATIONS resume that conversation.

Projects view: double-click a project or tab to rename it inline (`enter` saves, `esc` cancels, empty restores the default name).
