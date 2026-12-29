# Installing Telar

There are no packages to download yet: you make them from the [repository](https://github.com/Mucaro-AI/telar), or run Telar straight from its build folder. These pages cover Linux on x86_64. Telar is not tried or packaged on macOS and Windows yet.

- [What you need](#what-you-need)
- [A package](#a-package)
- [Without a package](#without-a-package)
- [Updating](#updating)
- [Removing](#removing)
- [Where your data is](#where-your-data-is)

## What you need

To run it:

| | Needed for | |
| --- | --- | --- |
| git | everything | required |
| WebKitGTK 4.1, GTK 3 and D-Bus | the app, and the `telar` of the packages | required there; `telar` [on its own](#only-the-command) needs none of them |
| bubblewrap | [the sandbox](permissions.md#the-sandbox) and [searches for better instructions](improving.md) | optional |
| a keyring, such as GNOME Keyring or KWallet | keeping API keys. Without one, put them in [environment variables](reference.md#environment-variables) | optional |
| xdg-utils | opening sign-in pages in your browser | optional |
| gh | pull requests from the app | optional |
| systemd | [schedules](extending.md#recipes-and-schedules) | optional |

To build it, also:

- Rust 1.92 or newer, a C compiler and pkg-config.
- For the app and the packages, Node.js 22.13 or newer in the 22 series, or 24 and newer, with npm, and the development files of WebKitGTK 4.1 and D-Bus: `libwebkit2gtk-4.1-dev libdbus-1-dev` on Debian and Ubuntu, `webkit2gtk4.1-devel dbus-devel` on Fedora. On Arch they come with `webkit2gtk-4.1`.

The first build downloads Telar's libraries from crates.io and npm.

## A package

Each package holds the app, its menu entry and the command `telar`.

**Debian, Ubuntu, Fedora and openSUSE.** In the `app` folder:

```sh
npm ci
npx tauri build --bundles deb    # or rpm
```

The package is then in `target/release/bundle` of the repository. From the top folder, install it with your package manager, which gets what it needs:

```sh
sudo apt install ./target/release/bundle/deb/telar_0.1.0_amd64.deb
sudo dnf install ./target/release/bundle/rpm/telar-0.1.0-1.x86_64.rpm
```

A package runs on the system it was built on and newer ones, not on much older ones: build it on the oldest system that is to use it.

**Arch.** The `PKGBUILD` builds from the folder it is in, so leave it where it is:

```sh
cd packaging/arch
makepkg -si
```

There is no AppImage and no Flatpak.

`telar` in a package is the app's own program, started as a command. That is why it needs the app's libraries, also where there is no screen.

## Without a package

### Only the command

```sh
cargo build --release -p telar
```

Put `target/release/telar` in a folder on your `PATH`. It needs nothing but git, which makes it the one for servers and containers.

### The app

```sh
cd app
npm ci
npx tauri build --no-bundle
```

The program is `target/release/telar-app`. Keep it anywhere; it is one file.

## Updating

Telar doesn't look for new versions and doesn't update itself. Get the new source, build again, and install the new package over the old one, or replace the file. Close the app first, and let a running `telar` finish: one that is still open can't start its background work once its file is replaced.

Settings, sessions and keys stay. Schedules go on if `telar` is still in the same place.

## Removing

Removing the package leaves your data and your keys. To take everything away, do this *before* you remove it:

1. Schedules: `telar schedule list`, then `telar schedule remove <name>` for each. Otherwise systemd goes on trying to start them.
2. Keys: `telar connect openrouter --forget`, and the same for the others that `telar connect` shows; `telar mcp logout <server>` for each MCP server you signed in to.

Then remove the package with `sudo apt remove telar`, `sudo dnf remove telar` or `sudo pacman -R telar`, and delete [these folders](#where-your-data-is). Look in `worktrees` first: work that you haven't applied to your projects is there.

## Where your data is

| Folder | What |
| --- | --- |
| `~/.config/telar` | Settings, your extensions, which folders you trust |
| `~/.local/share/telar` | Sessions, snapshots for undoing, worktrees, deleted sessions |
| `~/.local/share/dev.mucaro.telar` | The app's own: the look, the language, what you picked last |
| `.telar` in a project | What belongs to that project. Telar writes there only its memory, and skills you accept |

`telar doctor` prints the first two, which you can [move](reference.md#environment-variables). Keys are in your system's keyring, in none of these. Worktree sessions also leave a branch `telar/<id>` in the project's repository.

To back Telar up or move it to another computer, copy the first two folders and connect your providers again there.
