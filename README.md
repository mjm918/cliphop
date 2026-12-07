<p align="center">
  <img src="src-tauri/icons/128x128@2x.png" width="96" height="96" alt="ClipHop icon">
</p>

<h1 align="center">ClipHop</h1>

<p align="center">
  <b>Copy on one computer. Paste on another.</b><br>
  Clipboard and file sharing for Mac, Windows and Linux. No account. No server of ours.
</p>

<p align="center">
  <a href="https://github.com/mjm918/cliphop/releases/latest"><img src="https://img.shields.io/github/v/release/mjm918/cliphop?label=download" alt="Download the latest release"></a>
  <a href="https://github.com/mjm918/cliphop/actions/workflows/ci.yml"><img src="https://github.com/mjm918/cliphop/actions/workflows/ci.yml/badge.svg" alt="CI"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-MIT-blue" alt="MIT license"></a>
</p>

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/screens-dark.png">
  <img src="docs/screens-light.png" alt="Three views of the ClipHop panel: a session code, a request to join, and a list of copied things shared between three computers">
</picture>

## What it does

- **Copy here, paste there.** Text, pictures, files and whole folders. You keep
  using the normal copy and paste keys.
- **No account.** One computer shows a 12-digit code. You type it on the other.
- **No server of ours.** Nothing you copy is stored anywhere. Your computers
  connect straight to each other when they can. When they cannot, the data
  goes through public relays run by the [iroh](https://iroh.computer) project,
  encrypted so the relays cannot read it.
- **Any network.** The computers do not have to be on the same Wi-Fi. One at
  home and one at the office works.
- **Mac, Windows and Linux**, in any mix.

## Get it

**[Download the latest release](https://github.com/mjm918/cliphop/releases/latest)**
and pick the file for your computer:

| Your computer | File ending in |
| --- | --- |
| Mac (Apple silicon or Intel) | `.dmg` |
| Windows | `-setup.exe` (or `.msi`) |
| Linux | `.AppImage`, `.deb` or `.rpm` |

The apps are not signed with paid certificates, so your system asks before the
first open:

- **Mac:** open the app once and close the warning. Then go to
  System Settings → Privacy & Security and click **Open Anyway**.
  Or run this once in Terminal:
  `xattr -dr com.apple.quarantine /Applications/ClipHop.app`
- **Windows:** on the blue "Windows protected your PC" box, click
  **More info**, then **Run anyway**.
- **Linux (AppImage):** make the file runnable first:
  `chmod +x ClipHop*.AppImage`

## Use it

ClipHop lives in the menu bar (Mac) or the tray (Windows). Click its icon and
the app drops down from it. Click anywhere else and it goes away again. There
is no Dock icon and no other window. (On Linux it is a normal window, see
[Limits](#limits).)

1. Open ClipHop on the first computer and click **Start a Session**. It shows a
   12-digit code.
2. Open ClipHop on the other computer, click **Join with a Code** and type the
   code.
3. Back on the first computer, click **Allow**.
4. Copy on one computer. Paste on the other.

Good to know:

- The session stays on for as long as the first computer keeps the app running.
  Putting the panel away does not stop it. To stop the app, click **⋯** in the
  panel and choose **Quit ClipHop**.
- When another computer asks to join, the panel opens by itself with the
  question. It does not take the keyboard from what you are typing.
- More computers can join with the same code. Each one needs one **Allow**.
- A file bigger than 100 MB waits for you to click **Send** first.
- Turn off **Share My Clipboard** when you want to copy something only for
  yourself.

## Privacy

- **The code is the key.** Both computers turn the same code into the same
  secret key. That is how they find each other and how the joining computer
  proves it knows the code. Treat the code like a password.
- **You say who gets in.** Knowing the code is not enough. The first computer
  must click **Allow** for every new computer.
- **Direct and encrypted.** The computers connect to each other with
  [iroh](https://iroh.computer), encrypted from end to end. Only your computers
  hold the keys.
- **What the public helpers see.** ClipHop runs no servers, but it does use two
  free public services from the iroh project: one helps your computers find
  each other, and one passes the encrypted data along when a direct link is not
  possible. They can see the internet addresses of your computers. They cannot
  see what you copy.
- **Passwords are left out.** A copy that a password manager marks as private is
  not shared.
- **Nothing is kept anywhere else.** There is no ClipHop server, no account and
  no tracking in the app.

## Limits

- Written and used on a Mac. The Windows and Linux builds are made and tested
  by machines on every change (see [Tests](#tests)), but have had little use on
  real desks so far. If something is off, please
  [open an issue](https://github.com/mjm918/cliphop/issues).
- Linux trays do not say when they are clicked or where they are, and some
  Linux desktops show no tray at all. So on Linux ClipHop is a normal window
  with a taskbar button, and the tray icon shows a small menu.
- Linux has no frosted glass, so the window is solid there.
- Between two different networks it needs the internet, and iroh's public
  services to be up. On one shared network the computers find each other
  without them.
- On Linux with Wayland, the app may only notice new copies while its window is
  in front.
- Pictures are sent only when the copy holds no text.
- A few characters in file names (like `?` and `*`) are swapped for `_`, so the
  name works on every system.

## Build it yourself

You need [Rust](https://rustup.rs), [Node](https://nodejs.org) with
[pnpm](https://pnpm.io), and the
[Tauri system packages](https://tauri.app/start/prerequisites/) for your system.

```sh
pnpm install
pnpm tauri dev      # run the app
pnpm tauri build    # make an installer for this system
```

## Tests

```sh
cargo test --workspace
```

The session tests start a real host and two joiners and move text, a picture
and files between them, so they need a network.

On every change, GitHub builds the app on Mac, Windows and Linux, runs these
tests, then starts two copies of the app on the same machine, joins them with a
code and checks that copied text gets from one to the other
([`scripts/ci-smoke.sh`](scripts/ci-smoke.sh)).

To try two copies on your own computer (test builds only):

```sh
CLIPHOP_PROFILE=a pnpm tauri dev
CLIPHOP_PROFILE=b ./target/debug/cliphop
```

## How it is put together

- `crates/core` – sessions, the join check, moving clips. No windows, no
  clipboard.
- `src-tauri` – the desktop app ([Tauri](https://tauri.app)): clipboard,
  windows, tray.
- `src` – the screens (React).

## Making a release

1. Set the new version in `package.json`, `src-tauri/Cargo.toml` and
   `src-tauri/tauri.conf.json`.
2. Commit, then tag and push: `git tag v0.2.0 && git push origin main v0.2.0`

GitHub then builds the installers for all three systems and publishes the
release once every build is done.

## License

[MIT](LICENSE)
