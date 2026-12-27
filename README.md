# Eshvi-n

Eshvi-n is a Neovim GUI for macOS. Neovim runs the editor, with your config and plugins;
Eshvi-n draws the window and the tools around it as native views: a file explorer, Source
Control, a diff view, a command palette, an outline, a Markdown preview, terminals and an
optional coding agent panel.

![Eshvi-n with a Rust file and the file picker](docs/screenshots/editor.png)

## Features

- **The editor is Neovim.** Its keys, modes, registers, macros and Ex commands; your Lua
  config and plugins; LSP, tree-sitter and `:help` all work as they do in Neovim.
- **Explorer**: icons, git status, nesting of related files, drag and drop, multi-select,
  file operations.
- **Several folders in a window**: a window is on the folder it was opened on, for as long
  as it is open (a `:cd` doesn't move it). File › Add Folder to Window… (or
  `:EshviAddFolder`) adds others, each a section of the explorer; so does a tab in a folder of
  its own (`:tcd`, Open Folder in New Tab). The file picker and grep cover them all, and
  Claude Code is started with access to them (`--add-dir`). Right-click an added folder's
  title to take it out again. The folder you last clicked in, or whose file you opened, is
  the active one, marked beside its title: Source Control, the title, new terminals and the
  pickers go by it, and Source Control's branch menu lists the folders to switch.
- **Source Control**: stage, commit, push and pull, branches, and a commit graph with
  diffs.
- **Diff view**: several files in one scrolling view, unified or side by side, with
  word-level changes and syntax colors. Stage, unstage or discard a single change, or
  accept or revert an agent's change.
- **Command palette and pickers**: ⌘P for files, ⇧⌘P for commands, plus grep, symbols,
  references, diagnostics, buffers and more.
- **Outline**: your file's symbols from the language server, or a Markdown file's
  headings, following the cursor.
- **Markdown preview**, in place or beside the text, with tables, images (local and
  `https://`), TeX math (`$…$`, `$$…$$`), Mermaid diagrams and the HTML READMEs use
  (`<picture>`, centered blocks, `<kbd>`, folding `<details>`).
- **Terminals** at the bottom, with tabs and a split, built on alacritty's terminal:
  mouse selection, ⌘C/⌘V, copy on select, ⌘F search, a Vi mode and clickable file
  links. Buttons at the right of the tab strip show a **Problems** list of your
  diagnostics and the **Git output**.
- **⌃h/j/k/l moves between everything**: Neovim's windows, the side bar, the terminals and
  the agent panel.
- **Sessions**: a window's tabs, folders and panels come back when you open its folder again, with
  its terminals in the folders they were in, under their last 200 lines, and Claude Code
  in the same conversations. Opened from the Dock, Eshvi-n brings back all the windows you
  quit with, where they were. Saved as you work, so a crash loses little. File › Open
  Recent lists the folders you worked in last. You can save named sessions too. The terminals' lines are in a file only you can read, left out of Time
  Machine and deleted when the terminal is closed; `restore_scrollback = 0` under
  `[terminal]` keeps none.
- **Agent panel** (off unless you turn it on) for Claude Code or another coding agent.
  Its changes open in the diff view for review; it can be maximized over the editor. The
  Changes list has a section for each agent, and one for each git worktree it works in; review
  or accept a section or a single file. What you save in Eshvi-n yourself isn't listed. Telling
  agents apart needs Claude Code: what others change is under "Other changes".
- **Native popups** for completion, hover, signature help and diagnostics, a status bar,
  tabs, a macOS menu bar, smooth scrolling and font ligatures.
- **SystemVerilog design hierarchy and signal trace** with
  [slang-server](https://github.com/hudson-trading/slang-server), as side bar views.
- **`:checkhealth eshvi`** tells you which plugins still draw their own popups, so you
  can replace them with native ones.

![A Markdown file beside its preview, with the Outline of its headings](docs/screenshots/markdown.png)

![Source Control, a Rust file, and two terminals in the bottom panel](docs/screenshots/terminal.png)

![The diff view opened from Source Control, showing the changes in three files](docs/screenshots/diff.png)

![Two Rust files in a horizontal split, each with its file name in a pill](docs/screenshots/splits.png)

![Completion in a Rust file, with rust-analyzer's documentation beside the menu](docs/screenshots/completion.png)

## Install

Eshvi-n runs on macOS 11 or later. Linux and Windows are coming.

You need [Neovim](https://neovim.io) 0.12 or later on your `PATH`
(`brew install neovim`).

**Download** `eshvi-n-macos-arm64.zip` from [Releases](https://github.com/aviyn/eshvi/releases)
(Apple silicon), unzip it and move `Eshvi-n.app` to `/Applications`.

**Or build it** from source with [Rust](https://rustup.rs) 1.85 or later (Intel Macs too):

```sh
git clone https://github.com/aviyn/eshvi
cd eshvi
cargo build --release
scripts/bundle-macos.sh        # makes target/release/Eshvi-n.app
```

Then move `target/release/Eshvi-n.app` to `/Applications`.

The app isn't notarized yet:
the first time, open it from Finder with right-click › Open, or allow it in System
Settings › Privacy & Security.

You can also run it straight from the build: `target/release/eshvi-n [folder | file…]`. A folder starts Eshvi-n rooted there; so does
`open -n -a Eshvi-n --args <folder>`.

All windows are one app: with Eshvi-n running, `eshvi-n <folder>` in a terminal opens another window in it, or brings the
window that has the folder forward (File › Open Folder… does the same). It waits until its window closes, so `EDITOR=eshvi-n git commit` works.
`--new-instance` starts a separate Eshvi-n.

### Coming from Eshvi

Eshvi-n was called Eshvi up to version 0.1.30, and kept its things in `eshvi` folders. To take
your settings, Neovim config, plugins and sessions along, quit both and run

```sh
/Applications/Eshvi-n.app/Contents/MacOS/eshvi-n --move-old-folders
```

It moves the folders to `eshvi-n` ones, says what it moved, and replaces nothing. Everything
your Neovim config uses keeps its name: the `Eshvi` Lua functions, the `:Eshvi…` commands and
`g:eshvi_…`. macOS sees a new app, so it may ask for permissions again.

## Your Neovim config

Eshvi-n keeps its own Neovim config, separate from your terminal Neovim, in
`~/.config/eshvi-n/nvim`. That's where the native completion menu, status bar and pickers
are switched on. To start:

- **Bring your own config.** Copy it in:
  `mkdir -p ~/.config/eshvi-n && cp -RL ~/.config/nvim ~/.config/eshvi-n/nvim`.
  Eshvi-n's completion, status bar and picker replace plugins like nvim-cmp, lualine and
  Telescope; `:checkhealth eshvi` lists what to remove.
- **Or use the included one**: `config/nvim` in this repo, a lazy.nvim setup made for Eshvi-n:
  `mkdir -p ~/.config/eshvi-n && ln -s "$PWD/config/nvim" ~/.config/eshvi-n/nvim`.
- **Or share your terminal config as it is**, with `config = "shared"` under `[neovim]`
  in `~/.config/eshvi-n/config.toml`. The panels all work; completion, the status bar and
  pickers stay your plugins'.

With no config there, Eshvi-n is plain Neovim with its native features on.

## Settings

`~/.config/eshvi-n/config.toml`, opened by Eshvi-n › Settings… (⌘,). Every key is optional and most
apply while it runs: fonts, the explorer, the panels, popups, colors. Neovim's own settings stay
in your Neovim config.

[`config/config.example.toml`](config/config.example.toml) lists every setting with its default
and what else it takes. Copy it as a starting point:

```sh
mkdir -p ~/.config/eshvi-n && cp config/config.example.toml ~/.config/eshvi-n/config.toml
```

A few you may want first:

```toml
font = "JetBrains_Mono:h14"   # or set 'guifont' in your Neovim config

[agent]
enabled = true                # the agent panel (⌥⌘B); Claude Code by default
command = ["claude"]

[terminal]
shell = "/opt/homebrew/bin/bash"   # default: your $SHELL
```

## Keys

Neovim's keys are all yours. Eshvi-n adds the Mac ones around them:

| | |
|---|---|
| ⌘P / ⇧⌘P | files / commands |
| ⌘B, ⇧⌘E | explorer: show or hide, focus |
| ⌃⇧G | Source Control |
| ⌘J | bottom panel (the terminals) |
| ⌃\` | terminal |
| ⇧⌘M | Problems |
| ⇧⌘U | Git output |
| ⌥⌘B | agent panel |
| ⇧⌥⌘B | maximize the agent panel |
| ⌃h ⌃j ⌃k ⌃l | move between windows and panels |
| ⌘= / ⌘− | zoom |
| ⌘, | settings |

## Status

Eshvi-n is young. Expect rough edges, and please report
them.

## License

MIT. Icons: [Material Icon Theme](https://github.com/material-extensions/vscode-material-icon-theme)
and [Codicons](https://github.com/microsoft/vscode-codicons). SystemVerilog grammar:
[TheClams/SystemVerilog](https://github.com/TheClams/SystemVerilog), Apache-2.0. See `assets/`.
