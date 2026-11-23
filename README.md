# vpaper

Rice your apps with your wallpaper's colors. vpaper finds the wallpaper that's on screen and
takes its colors: a primary, a secondary and a tertiary accent, a background and text tinted to
match, and all 16 terminal colors. Then it puts them into the apps you pick. It changes only the
colors and leaves fonts, padding, keybinds and everything else as they are. It backs up each app's
config folder before touching it, and `vpaper --restore` puts the original colors back.

Pick apps in a GTK 4 window or in the terminal. Both are drawn in the colors being made, so you
see the rice before you apply it.

## Install

```sh
make install                  # ~/.local/bin
sudo make install             # /usr/bin
```

Building needs a Rust toolchain (edition 2024). `make` includes the GTK 4 window if GTK 4's
development files are installed (`libgtk-4-dev` on Debian and Ubuntu, `gtk4` on Arch, `gtk4-devel`
on Fedora). Without them it builds the terminal version. You can choose:

```sh
make tui                      # terminal only: no GTK needed, to build or to run
make gui                      # with the window
cargo build --release                  # the same, by hand
cargo build --release --features gui
```

## Usage

```sh
vpaper                        # pick apps: a window in a graphical session, else the terminal
vpaper --tui                  # the terminal interface, even with a screen
vpaper -i ~/Pictures/wall.png # another picture (when the wallpaper can't be found, too)
vpaper -b material -m light   # Material You's colors, light
vpaper -p                     # just show the palette
vpaper -a kitty,waybar        # rice these now, no interface
vpaper -a installed           # rice every installed app it knows
vpaper -a all -n              # show which files would change
vpaper -r                     # put back every color vpaper changed
vpaper -r kitty               # only kitty's
vpaper -r kitty --full        # kitty's whole config folder, from before vpaper first touched it
vpaper -l                     # the apps: installed? configured? riced?
```

In the window, or the terminal interface:

| key | |
|-|-|
| `space` | pick an app or not |
| `a` | pick **all installed** apps |
| `A` | pick **all** apps in the list |
| `n` | pick none |
| `⏎` | rice the picked apps (asks first) |
| `r` / `R` | restore their colors / their whole folders |
| `b` / `B` | next / previous backend |
| `m` | dark or light |
| `t` | terminal colors: semantic or the picture's own |
| `s` `S` / `c` `C` | saturation / contrast up and down |
| `i` | colors from another picture (`Tab` completes file names) |
| `:` | commands: `image`, `backend`, `mode`, `ansi`, `saturation`, `contrast`, `select`, `rice`, `restore`, `restore!`, `export`, `quit` |
| `?` | help |

The window has the same things as buttons, menus and sliders: *All installed*, *All*, *None*,
*Picture…*, *Rice* and *Restore…*.

## Finding the wallpaper

vpaper asks, in order: swww, hyprpaper, a running swaybg, waypaper, KDE Plasma, XFCE, GNOME (the
light or dark picture, whichever is showing, and the first picture of a slideshow), Cinnamon, MATE,
feh's `~/.fehbg`, nitrogen, the sway, i3 and hyprpaper configs, and finally `~/.config/background`.
If none of them knows, give the picture with `--image`.

## Taking colors from the picture

Each backend finds the picture's colors in its own way. Try a few with `b`:

| backend | |
|-|-|
| `kmeans` | k-means clustering in OKLab: the picture's main color groups (what pywal does) |
| `mediancut` | median cut: keeps splitting the colors into boxes of equal population, the classic quantizer |
| `dominant` | a hue histogram: the hues the picture uses most, however they're lit |
| `vibrant` | Android's Palette: the most vivid and the most muted colors at three lightnesses |
| `material` | Material You: one source color, scored for being common *and* colorful, then tonal palettes from it |

The primary color is whichever is common and colorful at once. The secondary and tertiary are
the best ones that are a different hue. When a picture is mostly one hue (a purple night sky, a
blue sea), they come from its neighbours on the color wheel, so a rice never gets three
purples or a grey "accent".

The rest of the scheme is made in OKLCH, where lightness looks like lightness. The background
and text take a little of the primary's hue. The accents and terminal colors are set to
lightnesses that stay readable on that background (each terminal color gets at least 4:1
contrast). With `--ansi semantic` (the default), red stays reddish and green greenish, pulled
toward the nearest wallpaper hue, so errors still look like errors and diffs still look like
diffs. `--ansi image` uses the picture's own colors as pywal does, whatever their hue.

## What it changes

| app | how |
|-|-|
| Alacritty, kitty, foot, Ghostty | their color keys: background, foreground, cursor, selection, the 16 colors (kitty: borders and tabs too) |
| Hyprland, sway, i3, niri, labwc, MangoWC | every color in the config, remapped (below) |
| Waybar, Polybar, rofi, wofi, SwayNC, tmux | every color, remapped |
| fuzzel, dunst, mako, zathura | their color keys |
| btop | a `vpaper` theme in `btop/themes`, chosen in `btop.conf` |
| cava | an 8-color gradient, secondary to primary to tertiary |
| GTK 3 / 4 | `@define-color` in `gtk.css`: the accent and surfaces of libadwaita apps |
| Neovim | `colors/vpaper.lua`: `:colorscheme vpaper` |
| vrain, vbars, vtop, vimgram | `color` (vimgram: `colorscheme`) set to primary:secondary |

Apps with known color keys get them changed where they are. Keys the config doesn't have yet are
added in the right `[section]`. If the app has no config, a config with just the colors is made
(window managers and bars are only changed, never made).

Window managers, bars and CSS name their colors however they like (`$wm_color_border_active_bg`,
`@define-color bg-alt`, `col.active_border`). There, every color is **remapped by its role**,
written in the same format (`#rrggbb`, `#rrggbbaa`, `rgba(…)`, hyprland's `0xAARRGGBB`, mango's
`0xRRGGBBAA`) with the same transparency:

- greys move to the same place between the new background and text as they had between the old
  ones (vpaper works out which grey was the background and which was the text)
- the config's main accent, the hue it uses most, becomes the wallpaper's primary, lighter or
  darker as it was
- reds stay red, greens green, and so on; keys named `urgent`, `warning`, `secondary`… get those
  colors
- black, white and fully transparent colors are left alone

Running apps that can reload are told to (kitty, Ghostty, Hyprland, sway, i3, labwc, Waybar,
Polybar, dunst, mako, SwayNC, cava). Use `--no-reload` to skip that.

The palette is also written to `~/.cache/vpaper/colors.json`, `colors.sh` (to `source`) and
`colors.css` (CSS variables and `@define-color`), for your own scripts.

## Backups and restoring

Before vpaper changes an app for the first time, it copies the app's whole config folder to
`~/.local/share/vpaper/backups/APP/original`. Every later change makes a dated copy too, and the
last five are kept.

It also records the original value of every color it changed, and every line it added, in
`~/.local/share/vpaper/state.json`. So `vpaper --restore` puts back only what vpaper changed. A
font you changed after ricing stays changed. Lines vpaper added are removed, and files and folders
it made are deleted. `--restore --full` puts the whole folder back from `original` instead, after
copying what's there now to one more backup.

Ricing again with a new wallpaper always works from your original colors, never from the previous
rice, so nothing drifts.
