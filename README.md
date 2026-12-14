# Markdown Viewer

A simple, friendly viewer for Markdown files. One HTML file, no build step. Install the macOS or Windows app and double-click any `.md` file or open it from the terminal with the `mdview` command, or serve the page to a browser straight from this checkout.

## Features

- GitHub-flavored Markdown: tables, task lists, strikethrough, autolinks, footnotes
- GitHub-style alerts (`> [!NOTE]`, `[!TIP]`, `[!WARNING]`, ...)
- Syntax-highlighted code blocks with a copy button
- Mermaid diagrams (flowcharts, sequence, pie, gantt, class, state, ...); click any diagram or image to pan and zoom it full-window
- LaTeX math via KaTeX (`$...$` and `$$...$$`)
- YAML front matter shown in a collapsible block
- Table of contents sidebar with scroll tracking, heading anchors
- Find in page (⌘F) with every match highlighted, including matches that span formatting
- Review mode: select text and leave comments, with optional suggested replacements, in a sidebar; comments are saved next to the file and can be copied out as Markdown
- Light and dark themes, print / save as PDF
- Works fully offline: all rendering libraries are bundled
- macOS and Windows app (Tauri): opens `.md` files from Finder or Explorer, drag and drop onto the window, live reload, one window per document (or tabs, on macOS), Open Recent, and the open documents come back on relaunch
- Drag and drop, file picker, or paste Markdown straight into the page
- `mdview` command, installed from the app's menu, to open files from the terminal
- Live reload when served to a browser with `bin/mdview.js` (server-sent events, keeps your scroll position)
- Relative links to other `.md` files open inside the viewer; back and forward work

## Usage

### With the macOS app (recommended)

Install the app (below) and choose **Markdown Viewer › Install Command Line Tool…** once. From then on:

```sh
mdview README.md notes/todo.md
```

opens the files in the app, which reloads them whenever they change on disk. `mdview --help` lists the options. The command is a small shell script; the app puts it in `/usr/local/bin` (asking for an administrator password), or, when that is not on your shell's PATH, in Homebrew's bin directory, `~/.local/bin` or `~/bin`. Choosing the menu item again rewrites it, so it is safe to repeat after an update.

On Windows the menu item is **Help › Install Command Line Tool…**. It writes `mdview.cmd` into `%LOCALAPPDATA%\Microsoft\WindowsApps`, which is already on every user's PATH, so no administrator rights are needed.

### In a browser, from this checkout

```sh
node bin/mdview.js path/to/file.md
```

This starts a tiny local server, opens your browser, and reloads the page the moment the file changes, keeping your scroll position. Relative images resolve correctly, and links to other Markdown files in the same tree open in the viewer. It needs Node but not the app, so it also works on Linux and Windows. `npm link` installs it as `mdview` too; do not combine that with the app's command, as they share the name.

### Without a server

Open `index.html` directly in a browser and drop a `.md` file onto it, use **Open…**, or paste Markdown. In Chrome and Edge the **Reload** button re-reads the file from disk.

## Desktop app

The same page, wrapped in a small [Tauri](https://tauri.app) shell (`src-tauri/`). It registers as a viewer for `.md`, `.markdown`, `.mdown` and `.mkd`, so files open from Finder, from the Dock icon, by drag and drop onto the window, with **File › Open…** (⌘O), or from the terminal:

```sh
mdview README.md                     # after Markdown Viewer › Install Command Line Tool…
open -a "Markdown Viewer" README.md  # works without it
```

Edits to the open file show up immediately, relative images resolve against the file, links to other Markdown files open in the app, and external links open in your browser.

Each document opens in its own window; **File › New Window** (⌘N) gives an empty one and **File › Open Recent** lists the last ten files. Turn on **View › Open Documents in Tabs** to have new documents join the front window as tabs instead; windows and tabs can be mixed freely with the usual macOS **Window** menu commands (Merge All Windows, Move Tab to New Window). Whatever is open when you quit, or when an update relaunches the app, is reopened next time.

The app registers as a viewer for `.md`, `.markdown`, `.mdown` and `.mkd`, so it appears in Finder's Open With menu. To make double-click open files here, choose **Markdown Viewer › Make Default Markdown Viewer** once (the same as Get Info › Open with › Change All). It only claims types that are purely Markdown: an editor such as Ulysses or iA Writer may map `.mdown` to its own type that also covers `.txt` or `.text`, and those are left alone so plain text files keep their current app.

**Download:** the latest `.dmg` is on the [Releases page](https://github.com/dthornley/MarkdownViewer/releases) (Apple Silicon). The app checks for a newer release a few seconds after launch and offers to install it; **Markdown Viewer › Check for Updates…** does the same on demand.

### Windows

The Windows app is the same shell and does the same things, with these differences:

- Install it with `Markdown-Viewer-<version>-x64-setup.exe` (or `-arm64-` for Windows on ARM) from the [Releases page](https://github.com/dthornley/MarkdownViewer/releases). It installs for the current user without administrator rights. The installer is not code signed, so SmartScreen warns on first run: choose **More info**, then **Run anyway**.
- Shortcuts use `Ctrl` where the Mac uses `⌘` (`Ctrl+W` closes a window). **Full Screen** is `F11` and **Exit** is `Ctrl+Q`.
- What the Mac keeps in its application menu is under **Help**: Check for Updates, Make Default Markdown Viewer, Install Command Line Tool and About.
- Windows does not let an app make itself the default, so **Make Default Markdown Viewer…** explains the two clicks needed and opens Settings › Default apps. The installer registers the app for `.md`, `.markdown`, `.mdown` and `.mkd`, so it is listed under **Open with**; where you have never chosen an app for one of those types, Windows opens it with Markdown Viewer from then on.
- There are no window tabs (they are a macOS feature); each document has its own window.
- Closing the last window exits the app, and that document is reopened on the next launch.
- Network paths are only read from the share the open document is on: a document on your own disk cannot load images from, or link to, a network share. Open the file on the share directly instead.
- Uninstalling leaves `mdview.cmd` behind; delete it from `%LOCALAPPDATA%\Microsoft\WindowsApps` if you installed the command.

### Building the app

Requires Node, Rust (`brew install rustup && rustup-init`) and the Xcode command line tools.

```sh
npm install
npm run app:dev           # run the app with debug logging and live rebuilds
npm run dist:unsigned     # ad-hoc signed .app and .dmg in release/ (fine for your own Mac)
npm run dist              # signed + notarized .app, .dmg and .zip using your Apple Developer account
```

`npm run dist` signs with the *Developer ID Application* certificate in the login keychain (discovered
automatically, or set `APPLE_SIGNING_IDENTITY`) and notarizes with the `notarytool` keychain profile named
`MarkdownViewer`. To use a different profile:

```sh
APPLE_KEYCHAIN_PROFILE=MyProfile npm run dist
```

If the profile is missing (new Mac, or first release), create it once. You will be prompted for an
app-specific password from https://account.apple.com (Sign-In and Security › App-Specific Passwords):

```sh
xcrun notarytool store-credentials "MarkdownViewer" --apple-id <your-apple-id> --team-id <team-id>
```

Verify a build with `codesign --verify --deep --strict "release/Markdown Viewer.app"`,
`spctl --assess --type execute "release/Markdown Viewer.app"` (expect `Notarized Developer ID`)
and `xcrun stapler validate release/*.dmg`.

### Building the Windows app

The Windows installers are cross-compiled on the Mac with [cargo-xwin](https://github.com/rust-cross/cargo-xwin):

```sh
brew install llvm lld nsis
rustup target add x86_64-pc-windows-msvc aarch64-pc-windows-msvc
cargo install --locked cargo-xwin
npm run dist:windows      # x64 and ARM64 installers in release/ (or: npm run dist:windows -- x64)
```

The first build downloads the Microsoft C runtime and Windows SDK, which means accepting [their licence](https://go.microsoft.com/fwlink/?LinkId=2086102). Tauri treats cross-compilation as experimental, so try an installer on a real Windows machine or VM before publishing it. On Windows itself, `npm install` and `npx tauri build --bundles nsis` build it natively (Rust, the MSVC build tools and Node required).

### Publishing a release

Releases are built locally and uploaded to GitHub Releases; there is no CI build.

```sh
npm run release -- 1.1.0   # bump, build, sign, notarize, tag, push and publish
npm run release            # same, using the version already in package.json
```

`scripts/release.sh` runs `npm run dist`, then adds the two files the in-app updater needs: the notarized
app as `Markdown-Viewer-<version>-arm64.app.tar.gz` with a detached signature, and `latest.json`, which
the app downloads from `releases/latest/download/latest.json` to learn about new versions. Release notes
come from `RELEASE_NOTES.md` when present, otherwise from the commits since the previous tag.

`WINDOWS=1 npm run release` also builds the Windows installers, signs them with the same update key and
lists them in `latest.json`, so the Windows app can update itself. A release made without it has no
Windows entry: Windows users stay on their current version, and **Check for Updates…** there reports an
error instead of an update.

The update signature uses a key pair separate from Apple's: the private key lives at
`~/.tauri/markdownviewer.key` (or `TAURI_SIGNING_PRIVATE_KEY_PATH`) and the public key is in
`src-tauri/tauri.conf.json` under `plugins.updater.pubkey`. Back the private key up somewhere safe; the
updater refuses archives signed with any other key, so losing it means shipping the next version by hand.
To set up a new Mac, copy that file over, or generate a fresh pair and commit the new public key:

```sh
npx tauri signer generate -w ~/.tauri/markdownviewer.key
```

## Review mode

Click **Review** (or press `c`; **View › Review Mode** in the app) to open the review sidebar. Select any text in the document and click the **Comment** button that appears above it to leave a comment. The quoted text is prefilled as a *suggested replacement* that you can edit, or clear if you only want to comment. **+ Note** adds a comment about the whole document. Comments can be edited, resolved and deleted; resolved ones are hidden unless you ask to see them. Clicking a highlighted passage selects its comment, and clicking a comment scrolls to its passage.

Comments are stored beside the document as `<file>.review.json` (in the app and when served with `mdview`; in the browser's local storage when the page opened the file itself). They are anchored by the quoted text with a little surrounding context and the block's source line, so they stay attached while the rest of the file changes; a comment whose text has been removed is kept and marked as such. **Copy** puts the whole review on the clipboard as Markdown, handy for pasting into a pull request or handing to whoever (or whatever) edits the file. Review mode never changes the Markdown file.

## Keyboard shortcuts

| Key | Action |
|-----|--------|
| `r` | Reload file |
| `t` | Toggle table of contents |
| `⌘F`, `f` or `/` | Find in page; `↩` / `⇧↩` (or `⌘G` / `⌘⇧G`) step through matches, `Esc` closes |
| `c` | Toggle review mode (`⌘⇧R` in the app; `⌘⇧M` comments on the selection) |
| `d` | Toggle dark mode |
| `w` | Toggle fitting wide tables to the window (`⌘⇧W` in the app) |
| `p` | Print |
| `⌘[` / `⌘]` | Back / forward between documents opened by following links (app; the browser's own history does this when served) |
| click a diagram or image | Open it full-window: scroll to zoom, drag to pan, `+` `-` `0`, `Esc` to close |

A table wider than the text column is centred on it and spreads into the side margins, as far as the window allows, before it has to scroll; **Fit Wide Tables** (`w`) turns that off so wide tables stay within the column and scroll, as on GitHub. The choice is remembered.

In the desktop app, **View › Zoom In / Zoom Out / Actual Size** (⌘+ ⌘− ⌘0) scale the document; the browser's own zoom does the same when served by `mdview`.

## Notes

All rendering libraries (markdown-it, highlight.js, Mermaid, KaTeX, DOMPurify) are bundled in `vendor/`, so the viewer works fully offline. Rendered HTML is sanitized with DOMPurify.

The bundled versions are pinned in `scripts/vendor.js`. To upgrade, bump a version there, run `node scripts/vendor.js`, and check `sample.md` still renders.

If a library fails to load (for example `index.html` was copied somewhere without its `vendor/` folder), the page shows a clear error listing the failed files instead of staying blank. Only markdown-it is required: when optional libraries are missing the viewer still renders, with a dismissable warning naming the unavailable features, and inline HTML is disabled when DOMPurify is absent.

## Layout

```
index.html            the whole viewer: markup, styles and script
vendor/               bundled rendering libraries (markdown-it, highlight.js, KaTeX, DOMPurify, Mermaid)
bin/mdview.js         browser mode: tiny local server with live reload (fs.watch + server-sent events)
src-tauri/            desktop app shell: Rust side (mdv:// file protocol, watcher, menu), config, icons
src-tauri/cli/mdview  the `mdview` shell script the app installs (opens files via `open -b`)
src-tauri/cli/mdview.cmd    the Windows `mdview` batch file the app installs
scripts/stage-frontend.js   copies index.html + vendor/ into dist/ for the app build
scripts/vendor.js           downloads the pinned rendering libraries into vendor/
scripts/dist.sh       builds, signs, notarizes and packages the macOS app into release/
scripts/dist-windows.sh     cross-compiles the Windows installers into release/
scripts/release.sh    runs dist.sh, signs the update archive and publishes a GitHub release
```
