# SSH hosts

The SSH hosts plugin is off by default. Turn it on in Preferences > Plugins, or set
`ssh-manager: true` in `config.yaml`. The gear next to the plugin holds its own settings.

## The panel

The header button with a server icon opens a side panel. It lists the hosts of `~/.ssh/config`.

- Each host is a card with its name and `user@host:port`.
- Groups are coloured sections. You can collapse them.
- Drag the divider between the panel and the terminal to change the panel width. KorTerm remembers it.
- **F3** shows or hides the panel. You can change the key in the gear or in Shortcuts. F1 shows About.

![SSH hosts side panel](media/ssh-manager.jpeg)

![SSH hosts demo](media/plugin_ssh_manager.gif)

## Connecting

- Double-click a host, or press Enter, to connect in a new tab named after the host.
- Typing `user@host` in the search field and pressing Enter connects to an address that is not listed.
- Up and Down select visible hosts without leaving the search field. Enter connects to the selected host.
- The panel scrolls to the selection. It skips hosts in collapsed groups.

A host is connected to by its name, as if you typed `ssh server`. Everything in its block applies.

## Host menu (right-click)

- Connect
- Edit
- Duplicate
- Move to group
- Copy address or ssh command
- Open SFTP in file manager
- Delete (asks first)

**Open SFTP in file manager** opens `sftp://<name>/` in the system file manager. You can also set
a command with `ssh-file-manager`, for example `nautilus --new-window`.

## Groups

Right-click a group to:

- Add a host to it
- Rename it
- Pick its colour or icon
- Move it up or down
- Delete it

Group icons default to a folder. Reset them in the icon picker.
Hovering a group shows its full name.

Drag a card onto a group to move it. Drop a card on another host's card to join that card's group.
The card lands next to it.

## Where the data lives

- `~/.ssh/config` is the source of truth. The panel changes only the block of the host you edit.
  It changes only `HostName`, `User`, `Port`, `IdentityFile` and `ProxyJump`.
  Comments and other keys stay.
- The first write in a run leaves a copy as `config.korterm.bak`.
- Changes made to the file elsewhere appear at once.
- Hosts that share a `Host a b` line are shown but cannot be edited in the panel.
- Groups and their colours live in `~/.config/korterm/hosts.yaml`.

## Authentication

Authentication uses `ssh` and `ssh-agent`.

### Saved passwords (optional)

A host can keep a password. Enter it in the host's dialog (Password field).

- The password goes to the system keyring (Secret Service: GNOME Keyring or KWallet).
- KorTerm does not save SSH passwords when the keyring is missing or refuses access.
- A key icon on the card marks hosts with a saved password.
- When ssh asks for a password, KorTerm types the saved one. It does this once, only in that tab,
  and only within 30 seconds of opening it.
- The host key question (`yes/no`) is left to you. So is a second prompt after a wrong password.

## Failed connections

A tab from the panel is titled `user@host`. Its bottom edge shows a stripe in the group colour.
A host without a group uses blue-grey.

A failed connection keeps its tab open. It shows the error text from ssh.
Press any key, or close the tab, to dismiss it.
