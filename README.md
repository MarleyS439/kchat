<div align="center">
  <img src="app/kchat/assets/kchat.svg" width="96" height="96" alt="KChat icon" />
  <h1>KChat</h1>
  <p><strong>Chat with people nearby over Bluetooth, no internet needed, right from KDE Plasma</strong></p>
  <p>
    <img src="https://img.shields.io/badge/Desktop-KDE%20Plasma%206-1D99F3.svg" alt="KDE Plasma 6" />
    <img src="https://img.shields.io/badge/Core-Rust-B7410E.svg" alt="Rust core" />
    <img src="https://img.shields.io/badge/UI-PySide6-41CD52.svg" alt="PySide6 interface" />
    <img src="https://img.shields.io/badge/Network-BitChat%20%2B%20Nostr-8A2BE2.svg" alt="BitChat and Nostr" />
    <a href="LICENSE"><img src="https://img.shields.io/badge/License-Proprietary%2C%20free%20to%20use-lightgrey.svg" alt="License: proprietary, free to use" /></a>
  </p>
  <p>
    <a href="https://marleys439.github.io/kchat/"><strong>Website</strong></a> ·
    <a href="https://marleys439.github.io/">More apps</a> ·
    <a href="#install"><strong>Download / Install</strong></a> ·
    <a href="README.pt-BR.md">Português (Brasil)</a>
  </p>
</div>

---

**KChat** is a chat app for **KDE Plasma 6** that talks to people nearby over **Bluetooth LE**, with no internet, mobile network or account, in the public `#mesh` channel or in end-to-end encrypted private chats. It is compatible with the **BitChat** mesh network, so it talks to the BitChat apps for Android and iOS. Over the internet, it also joins regional **Nostr** channels (geohash), which you can pick on a 3D globe of the relays.

It has a native Qt interface that follows your Plasma theme, a tray icon, and a terminal mode for SSH sessions or machines without a desktop. The interface is available in **English** and **Brazilian Portuguese** and follows the system language.

## Screenshots

<p align="center">
  <img src="docs/screenshots/chat.png" width="49%" alt="The #mesh channel with people nearby, a photo and a voice message" />
  <img src="docs/screenshots/channel.png" width="49%" alt="A regional internet channel (geohash) with its active people" />
  <img src="docs/screenshots/globe.png" width="49%" alt="The 3D relay globe, used to pick a regional channel" />
  <img src="docs/screenshots/settings-dark.png" width="49%" alt="Internet settings with your own relays, in Breeze Dark" />
</p>

## Features

* **Bluetooth mesh (`#mesh`).** Public chat with everyone in Bluetooth range, and with people further away through other BitChat devices that relay messages. It works without internet. People nearby appear in a side panel; double-click someone to open a private chat.
* **Private chats.** Over Bluetooth they use a Noise XX session (`Noise_XX_25519_ChaChaPoly_SHA256`); over the internet they use Nostr gift-wrapped messages (NIP-17/NIP-44/NIP-59), the same formats as the BitChat apps.
* **Regional internet channels.** Geohash channels over Nostr: 2 letters is a large region, 4 a state, 5 a city, 6 a neighborhood. You can join a channel as a visitor ("teleport"), and the other people see that you are not physically there.
* **Relay globe** (`Ctrl+G` or `/globe`). A 3D globe with the regions where the built-in Nostr relays are. Rotate, zoom, search for a city, country, relay address or geohash (the search works offline), and join the channel of any region. Map data from [Natural Earth](https://www.naturalearthdata.com).
* **Photos, voice messages and files over Bluetooth.** Attach a file, drag it onto the window or paste an image with `Ctrl+V` (up to 2 MB). Photos are shrunk to 512 px, like the BitChat app does, so they send much faster. Voice messages are recorded in M4A/AAC (up to 40 s), the BitChat format. Received files are shown in the chat (photo thumbnail, voice with a play button) and saved to `~/Downloads/KChat`; you choose whether to ask first, save automatically or not receive files. Media is only sent over Bluetooth, never over the internet.
* **Your own relays.** Add up to 20 Nostr relays in *Settings → Internet*. They are used in every region, on top of the ones KChat picks near the channel, and the list shows whether each one is connected.
* **Tor.** *Automatic* uses Tor when it is running on `127.0.0.1:9050/9150`; *Always through Tor* never connects to the internet without it.
* **Plasma integration.** Follows the Breeze theme (light and dark), Bluetooth status with a one-click *Turn On Bluetooth* button, notifications for private messages and mentions, an optional tray icon (symbolic or colored) and *Start with the system*.
* **Terminal mode.** `kchat --no-ui` opens the same chat in the terminal, including the globe drawn in Braille characters. Without a graphical display (for example over SSH), `kchat` opens it by itself.
* **Resilient.** The interface runs the Rust core as a child process: if the core stops, it is restarted and the messages on screen are kept; if the interface closes, the core notices and turns Bluetooth off.

### Compatibility with the BitChat apps

The BitChat phone apps show **photos and audio**; other files only appear between KChats. The BitChat apps accept up to about 112 KB in private chats and 1 MB in `#mesh`; between two KChats, up to 2 MB of any type works. Bluetooth transfers reach about 20 KB/s in the best case (a shrunk photo takes about a second; 2 MB takes about a minute and a half). The BitChat protocol does not resend lost parts: if part of a file is lost, KChat says the file is incomplete so you can ask for it again.

## Install

One line, without `sudo`, into `~/.local`:

```bash
curl -fsSL https://raw.githubusercontent.com/MarleyS439/kchat/main/install.sh | bash
```

The installer shows what it will do and asks before continuing. It downloads the source code to a temporary folder (or uses the checkout you run it from), builds the Rust core, and installs the app, the `kchat` launcher, the menu entry, the icons, the AppStream metadata and the translations. It never runs `sudo`: if a system package is missing, it prints the exact command for your distribution and stops.

Options (through a pipe, put them after `bash -s --`):

| Option | What it does |
| --- | --- |
| `--dry-run` | Show what would be done, change nothing |
| `--yes`, `-y` | Do not ask for confirmation |
| `--uninstall` | Remove KChat (keeps your identity, settings and received files) |
| `--prefix DIR` | Install under `DIR` instead of `~/.local` |

```bash
curl -fsSL https://raw.githubusercontent.com/MarleyS439/kchat/main/install.sh | bash -s -- --dry-run
```

From a clone of the repository:

```bash
git clone https://github.com/MarleyS439/kchat.git && cd kchat
./install.sh
```

### Requirements

KDE Plasma 6 is recommended (KChat is a Qt 6 app and also runs on other desktops). Building needs **Rust 1.89 or newer**, a C compiler, `pkg-config` and the D-Bus development files; running needs **Python 3 with PySide6**, **BlueZ** with the `bluetooth` service enabled, and optionally Qt Multimedia (voice messages) and `notify-send`.

| Distribution | Command |
| --- | --- |
| Arch Linux, CachyOS, EndeavourOS, Manjaro | `sudo pacman -S --needed rust base-devel dbus pyside6 qt6-multimedia bluez bluez-utils libnotify git` |
| Debian, Ubuntu | `sudo apt install cargo rustc build-essential pkg-config libdbus-1-dev python3-pyside6.qtwidgets python3-pyside6.qtnetwork python3-pyside6.qtdbus python3-pyside6.qtmultimedia bluez libnotify-bin git` |
| Fedora | `sudo dnf install cargo rust gcc pkgconf-pkg-config dbus-devel python3-pyside6 qt6-qtmultimedia bluez libnotify git` |
| openSUSE | `sudo zypper install cargo rust gcc pkgconf-pkg-config dbus-1-devel python3-pyside6 qt6-multimedia bluez libnotify-tools git` |

If your distribution ships an older Rust (common on Debian and Ubuntu LTS), install a current one with [rustup](https://rustup.rs). Turn Bluetooth on with `sudo systemctl enable --now bluetooth`.

### Update and uninstall

Run the same command again to update; an open KChat keeps working until it is restarted. To uninstall:

```bash
curl -fsSL https://raw.githubusercontent.com/MarleyS439/kchat/main/install.sh | bash -s -- --uninstall
```

Uninstalling keeps your data. To remove it as well, delete `~/.local/share/kchat` (identity and settings), `~/.config/KChat` (window settings), `~/.local/state/kchat` (logs) and, if you want, `~/Downloads/KChat`.

## Usage

```bash
kchat                 # graphical interface (or open KChat from the Plasma menu)
kchat --no-ui         # terminal mode
kchat --no-ui 6g      # terminal mode, straight into the #6g channel
kchat --probe         # diagnostics: internet relays and Bluetooth devices
kchat --help
```

* **Channel** (`Ctrl+J`) joins a geohash channel or goes back to `#mesh`; **Chat** (`Ctrl+N`) opens a private chat by nickname, Bluetooth id or Nostr `npub`; **Globe** (`Ctrl+G`) opens the relay globe.
* `Ctrl+PgUp`/`Ctrl+PgDown` switch rooms, `Ctrl+P` shows the people panel, `Ctrl+L` clears the room, `F1` lists the commands.
* Messages starting with `/` are commands, in both the window and the terminal: `/mesh`, `/net [geohash]`, `/j <geohash>`, `/tp <geohash>` (teleport), `/nick <name>`, `/dm <target> <message>`, `/chat <target>`, `/close`, `/npub`, `/who`, `/relays`, `/relay add|remove <address>`, `/globe [search]`, `/blescan`, `/tor [auto|on|off]`, `/pow <bits>`, `/fav <npub>`, `/block <id>`, `/unblock <id>`, `/files [auto|ask|off]`, `/accept`, `/reject`, `/clear` and, in the terminal, `/send <file>` and `/quit`.
* In the terminal globe: `/` searches, `Tab` moves between regions, `Enter` joins, the arrows rotate, `+`/`-` zoom, `2` to `7` change the channel size, `T` teleports, `Q` closes.

Only one KChat runs at a time (window **or** terminal), because both would use the same Bluetooth adapter.

## Privacy and security

* **No account and no server of our own.** Your identity is a random key created on first run and kept in `~/.local/share/kchat` (`seed.hex`, readable only by you). There is no telemetry.
* **Messages are ephemeral**, as in BitChat: they are kept in memory only while the app is open and are not written to disk. Received files are saved only according to your *Received files* setting.
* **Public channels are public.** `#mesh` messages can be read by anyone in Bluetooth range, and geohash channel messages by anyone using the same Nostr relays. Joining a channel reveals that you are interested in that region; for each geohash channel, KChat derives a separate Nostr key from your identity, so your channels are not linked by a single public key.
* **Private chats are end-to-end encrypted** (Noise over Bluetooth, NIP-44/NIP-59 over Nostr). Relays still see that encrypted messages are exchanged and when.
* **Network privacy.** Without Tor, Nostr relays see your IP address. Use *Always through Tor* to hide it.
* **Diagnostics stay local.** The Bluetooth log (`~/.local/state/kchat/ble-debug.log`, *Help → Open Bluetooth Log*) records packet sizes and types, never their content. The core's error output goes to `~/.local/state/kchat/core-stderr.log`.
* You can block people (they are hidden from the chat), and proof of work (NIP-13) reduces spam in internet channels.
* Do not rely on KChat for emergencies: radio links and relays can lose or delay messages.

## Build from source

```bash
cd core && cargo build --release        # the core (kchat-core)
cd ../app && python3 -m kchat.main      # the interface finds the core in core/target/
python3 -m unittest discover tests      # interface tests (in app/)
cd ../core && cargo test                # core tests: cryptography, protocol, globe, translations
```

The license allows building and installing the official, unmodified source code for your own use.

How it is organized:

```
core/    Rust core: Bluetooth LE mesh, Noise, Nostr, cryptography, terminal mode.
         `kchat-core --ipc` speaks JSON Lines on stdin/stdout to the interface.
app/     PySide6 interface (follows the Plasma theme); starts and supervises the core.
po/      Translations of the interface (gettext); the core has a built-in catalog.
data/    Menu entry and AppStream metadata.
tools/   Translation helpers (update_po.py, msgfmt.py) and the screenshot script.
```

**Translations.** English is the source language. The interface uses gettext: `tools/update_po.py` extracts the texts into `po/kchat.pot` and updates `po/pt_BR.po`, and the installer compiles them with `tools/msgfmt.py` (pure Python, no extra tools needed). The core's texts are in `core/src/i18n.rs`. The language follows `LANGUAGE`, `LC_ALL`, `LC_MESSAGES` and `LANG`; set `KCHAT_LANG=en` or `KCHAT_LANG=pt_BR` to override it. The tests fail if a text is not translated.

**Screenshots.** The images in `docs/screenshots/` are generated with sample data and a throwaway home folder, in Breeze Light and Breeze Dark, by `tools/screenshots.sh` (nothing connects to Bluetooth or the internet while capturing).

## License

Copyright © 2026 MarleyS439. All rights reserved.

KChat is **proprietary software**. Anyone, including companies, may download, install and use it for free, on any number of computers. Redistributing it (including on the AUR, Flathub or app stores), selling it, modifying it, creating derivative versions or reusing the code in other projects is **not** allowed without written permission. The source code is public for reference and security review only. See [LICENSE](LICENSE) for the full terms; to ask for other permissions, open an issue.

KChat implements the BitChat, Noise and Nostr protocols for interoperability and is not affiliated with or endorsed by the BitChat project. Third-party components (Qt, PySide6, BlueZ, Rust crates, Natural Earth data) remain under their own licenses; see [THIRD-PARTY-NOTICES.md](THIRD-PARTY-NOTICES.md).
