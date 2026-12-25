# Quick commands

Quick commands is a plugin, off by default. It shows a thin bar under the terminal with one button
per command, similar to XShell.

Turn it on in Preferences > Plugins, or set `quick-commands: true` in `config.yaml`.
The plugin's gear edits the list and sets both keys.

## Using the bar

- A click types the command into the focused pane.
- A text that ends with a line break runs at once.
- A text without a line break is only typed. Press Enter yourself.
- A whole script works too. In bash, zsh and fish it arrives as one paste, so nothing runs before its last line break.
- The vertical mouse wheel scrolls the bar horizontally.
- A group button opens a vertically scrollable popover with its commands.

## All-commands list

**F2** opens a searchable list of every command above the bar, or at the bottom left of the terminal column when the bar is hidden.

- Type to filter.
- Up and Down select a result. Selection scrolls into view and focus stays in the search field.
- Enter sends the selected command.
- Use **⋮** or right-click a row to manage it. Commands marked **Not on bar** are still searchable, editable, and runnable. Choose **Show on bar** to restore a command to its original position or group.
- The plugin’s settings also let you manage the list without sending commands to the terminal.

The list caches its rows and search index. Changes to the commands clear the cache.

![Quick commands bar and F2 search](media/quick-commands.jpeg)

![Quick commands demo](media/plugin_quick_commands.gif)

## Menus

Right-click a command button for:

- Run
- Type without Enter
- Edit
- Duplicate
- Move
- Move to group
- **Remove from bar** immediately hides the button or group entry without deleting the command.
- **Delete from list…** asks for confirmation, then removes the command everywhere.

Right-click the bar to add a command or a new group.

A group has a distinct button with a folder icon. Its menu can change or reset the icon.
Deleting a group asks first. All of its commands disappear from the bar and remain available as ungrouped entries in the all-commands list.

Commands and groups keep their mixed order. Hovering separates the full name, command preview, and click hint.

## Storage

The commands live in `~/.config/korterm/quick-commands.yaml`.
Every window shows a change at once.

The bar's show-or-hide key has no default. You can set one in Shortcuts.
The main menu also has "Quick commands bar".
