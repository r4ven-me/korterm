# Themes

## Built-in themes

- Kornord Dark (default, the Nord palette)
- Kornord Light
- Solarized Dark and Light
- Dracula Dark and Light (the Alucard palette)
- Gruvbox Dark and Light

`Nord` is the old name of Kornord Dark. It still works in `config.yaml`.

The interface follows the active profile's terminal theme by default. To use the desktop
GTK theme for window controls and other interface surfaces, set `interface-colors: gtk`.
See [Configuration](Configuration.md).

| Dark | Light |
| --- | --- |
| ![Kornord Dark](media/workspace-kornord-dark.jpeg) | ![Kornord Light](media/workspace-kornord-light.jpeg) |
| ![Solarized Dark](media/workspace-solarized-dark.jpeg) | ![Solarized Light](media/workspace-solarized-light.jpeg) |
| ![Dracula Dark](media/workspace-dracula-dark.jpeg) | ![Dracula Light](media/workspace-dracula-light.jpeg) |
| ![Gruvbox Dark](media/workspace-gruvbox-dark.jpeg) | ![Gruvbox Light](media/workspace-gruvbox-light.jpeg) |

<details>
  <summary>Minimal default mode (no plugins)</summary>
  <p>
    <img src="media/minimal-kornord-dark.jpeg" alt="Minimal KorTerm window in Kornord Dark" width="49%">
    <img src="media/minimal-kornord-light.jpeg" alt="Minimal KorTerm window in Kornord Light" width="49%">
  </p>
</details>

## User themes

User themes are YAML files in `~/.config/korterm/themes/`.
A user theme with the same name as a built-in theme replaces it.

```yaml
name: My Theme
foreground: "#c0c0c0"
background: "#101010"
cursor: "#ffffff"
ansi:                       # 16 colors: normal 0-7, then bright 8-15
  ["#000000", "#cc0000", "#00cc00", "#cccc00", "#0000cc", "#cc00cc", "#00cccc", "#cccccc",
   "#666666", "#ff0000", "#00ff00", "#ffff00", "#0000ff", "#ff00ff", "#00ffff", "#ffffff"]
```

Optional keys, each `#rrggbb`:

- `selection-background`, `selection-foreground`
- `search-match`, `search-current`
- `scrollbar-track`, `scrollbar-thumb`, `scrollbar-hot`
- `divider`

Without them, the palette derives defaults from the theme.

## Editing colours

Colours belong to shared themes under `~/.config/korterm/themes/`. Each configuration profile picks its active theme.

In Preferences > Appearance:

- **Color scheme** chooses the theme for the active profile.
- **Colors of this theme** edits it. A built-in theme is copied first, as "<name> (custom)".
  The built-in theme stays unchanged.
- **Save as new theme** saves the current colours under a name you choose and selects that copy in the active profile.
- **Export theme...** and **Import theme...** read and write the same YAML file.
  An imported theme with a taken name becomes "<name> (imported)".

![Appearance theme settings](media/preferences-appearance.jpeg)

## Extended palette

**Match extended palette to theme** (`adapt-extended-colors`, default `false`) adapts indexed colours 16 to 255.

- The colour cube mixes the theme's bright ANSI accents. Intermediate shades stay.
- Greys follow a separate ramp between the theme's ANSI black and bright white.
- ANSI 0 to 15, explicit RGB colours and application colour overrides do not change.
- Changes apply to open tabs too.
