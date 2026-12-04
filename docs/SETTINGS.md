# BubbleSettings

BubbleSettings is the graphical control center for BubbleWM and its optional desktop components. It is a separate application, not a window embedded into the compositor.

## Appearance

Launch `bubble-settings` from the desktop menu or application launcher. The
Appearance tab previews the wallpaper, the actual BubbleColor palette,
contrast ratios and sample window effects without changing the desktop.
**Clarté du verre** adjusts the shared BubbleColor tint of the bar and
the compositor's window decorations. The scene beneath the bar and the
front window on each output is blurred with Dual Kawase. A window's
translucent pixels reveal its backdrop. Fullscreen and lock screens keep
their own rendering.
**Apply** writes the edited preferences and asks the running session to
reload. The preview uses sample windows to illustrate the effects.

BubbleSession loads the administrator's `/etc/bubblewm/session.toml` and
overlays the logged-in user's preferences from
`$XDG_CONFIG_HOME/bubblewm/config.toml` or `~/.config/bubblewm/config.toml`.
The administrator selects the session backend and lock PAM service. Invalid
preferences at login fall back to the system defaults. A failed live reload
reports the error and keeps the active settings. Output arrangement and
scale changes are read at the next native login.

BubbleColor publishes a complete palette even with a manual accent or a
missing wallpaper. BubblePanel uses the runtime palette over IPC, and
BubbleSettings generates draft colors with the same code. Before sign-in,
BubbleGreeter uses the BubbleColor palette derived from the system
configuration.

## Icons, pointer and transitions

The **Icônes** tab displays the 64 BubbleWM symbols in the current draft
palette. Every symbol uses the same BubbleColor accent, with a tone adjustment
for contrast where needed. The launcher selects a shape using each desktop
entry’s icon name and categories. The bar, window controls and menus use the
same accent. Inactive controls use lower opacity. The `bubble` pointer follows
the BubbleColor accent, foreground and glass highlight. Its size is specified
in logical pixels.

**Animations** is available in the desktop menu and in BubbleSettings.
Configure the duration, easing and the opening, closing, minimizing and
workspace transitions. The preview samples the compositor's animation
engine. The cube effect is a scale-and-slide transition and the wobble is a
decaying oscillation.

**Autres réglages** searches the supported compositor sections, including
outputs, input, decorations, the built-in bar, notifications and power.
System-owned settings and planned settings are identified in the interface.
The Wi-Fi and Bluetooth capsules open separate animated connection menus.
The menus depend on NetworkManager and BlueZ respectively.

## User experience

The application must make common changes discoverable without requiring users to know configuration keys or edit files manually.

### Main sections

1. **Appearance** — wallpaper, adaptive palette, accent color, contrast, light/dark mode and transitions.
2. **Windows** — floating or tiling layout, focus policy, placement, snapping and application rules.
3. **Decorations** — titlebar visibility, button layout, borders, corner radius and client/server decoration preference.
4. **Effects** — blur, transparency, shadows, fade, zoom, slide, wobble and workspace transitions.
5. **Workspaces** — number, names, navigation and per-workspace layout.
6. **Panel** — enablement, Classic/Floating/Compact profiles, position, dimensions, monitors, modules, ordering, styling and interactions.
7. **Input** — keyboard shortcuts, pointer options, gestures and repeat behavior.
8. **Displays** — scale, refresh rate, arrangement and per-monitor preferences.
9. **Performance** — quality presets, reduced motion, frame pacing and low-resource mode.
10. **Advanced** — diagnostics, configuration location, IPC state and logs.

## Panel settings

The Panel section manages BubblePanel without requiring manual configuration editing:

- Enable or disable the independent panel process.
- Choose Classic, Floating or Compact as a starting preset.
- Set top, bottom, left or right placement and configure dimensions, margins and spacing.
- Select outputs and configure per-monitor behavior.
- Add, remove, reorder and configure available modules.
- Configure module visibility, alignment, icons, labels, tooltips and supported click/scroll actions.
- Adjust colors, opacity, blur where supported, borders, radius, typography and separators.
- Configure autohide, exclusive zone and reduced-motion behavior.
- Preview changes and apply them live when safe.
- Display clear explanations when a module requires an unavailable protocol or system service.

## Interaction requirements

- Search settings by name and keyword.
- Explain technical options in plain language.
- Provide sensible presets without hiding individual controls.
- Offer reset for a setting, section and complete configuration.
- Preview visual changes before committing when practical.
- Clearly distinguish immediate changes from changes requiring restart.
- Show a useful error and preserve the last known-good configuration if an apply fails.
- Support keyboard navigation, accessible labels and scalable UI.

## Configuration contract

Each setting must have:
- A stable, documented key.
- A type, default and validation rule.
- A supported-value range or enumeration.
- A live-apply or restart-required policy.
- A capability fallback when hardware or protocol support is missing.

The GUI edits a candidate configuration. The owning component validates the candidate, applies it transactionally, and acknowledges success or returns a structured error. Invalid changes must never partially corrupt the active state.

## Persistence and safety

- Compositor configuration: `$XDG_CONFIG_HOME/bubblewm/config.toml`, falling back to `~/.config/bubblewm/config.toml`.
- Panel configuration: `$XDG_CONFIG_HOME/bubblewm/panel.toml`, falling back to `~/.config/bubblewm/panel.toml`.
- Write atomically; never truncate the active file before validation succeeds.
- Keep a recoverable backup of the last valid configuration.
- Version the schema and provide explicit migrations.
- Do not require the GUI or panel to be running for the compositor to start.
- Do not require manual TOML editing for normal operation.

## Implementation order

1. Typed schemas and validation.
2. Atomic persistence, backup and migration.
3. Versioned IPC with structured acknowledgements.
4. Settings UI and searchable categories, including Panel.
5. Live previews and per-setting restart indicators.
