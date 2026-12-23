<div align="center">

<img src="docs/logo.svg" alt="Veyra logo" width="150" />

# Veyra

**Share your screen straight from your computer to your friends'. No account, no server, no router setup.**

[![CI](https://github.com/vitorferreira9/Veyra/actions/workflows/ci.yml/badge.svg)](https://github.com/vitorferreira9/Veyra/actions/workflows/ci.yml)
[![Latest release](https://img.shields.io/github/v/release/vitorferreira9/Veyra?include_prereleases&sort=semver)](https://github.com/vitorferreira9/Veyra/releases/latest)
[![License: GPL v3](https://img.shields.io/badge/license-GPLv3-blue.svg)](LICENSE)
![Windows 10 and 11](https://img.shields.io/badge/Windows-10%20%7C%2011-0078D4)
![Rust](https://img.shields.io/badge/Rust-Tauri%202-CE412B?logo=rust&logoColor=white)

[Download](#download) · [Features](#features) · [How it works](#how-it-works) · [Build](#building-from-source) · [Contributing](CONTRIBUTING.md) · [Português](README.pt-BR.md)

</div>

<p align="center">
  <img src="docs/screenshots/watching.png" alt="Watching a shared window at 62 FPS with 11 ms of delay" width="100%" />
</p>
<p align="center">
  <img src="docs/screenshots/home.png" alt="Home: create a room, or join with an invite" width="32%" />
  <img src="docs/screenshots/picker.png" alt="Picking a window to share while someone asks to come in" width="32%" />
  <img src="docs/screenshots/host.png" alt="Sharing a window with three people" width="32%" />
</p>

## About

Veyra is a screen sharing app for Windows, written in Rust. Create a room, send the invite,
click the screen or window you want to show. The video goes directly from your computer to
each person watching, encrypted, with nobody in the middle.

There is no sign-up, no media server and no relay, and Veyra never touches your router.

> [!IMPORTANT]
> Veyra is young. Everything below was tested with several copies on **one computer**, with
> simulated networks and with the real public DHT. It has not been tested between two
> computers or across two real home networks yet.
> [Reports](https://github.com/vitorferreira9/Veyra/issues/new/choose) are very welcome.

> [!NOTE]
> The interface is in Brazilian Portuguese.

## Features

**Simple to start**
- One click creates the room and copies the invite.
- Pick a monitor or a window from live thumbnails. Change it or stop at any time without
  closing the room.
- Rooms on the same network show up on their own, with no invite.

**Smooth video**
- Up to 4K and 60 FPS, encoded by the graphics card when it can.
- Late frames are dropped, never queued, so the delay does not grow.
- Quality follows each person's connection. Slow ones get a lighter version and do not
  hold back the others.
- Drops reconnect on their own.

**Sound**
- Share a window and people hear only that program. Share a monitor and they hear
  everything the computer plays, except Veyra itself.
- With a monitor, you can also choose which programs are heard: Veyra lists the ones in the
  Windows volume mixer, such as your browser, Discord or WhatsApp.
- Turn it off before or during the broadcast. Everyone sets their own volume.

**Rooms your way**
- No limit of people, unless you set one.
- Optional password. It is never sent: whoever joins proves they know it.
- You approve each new person, and can trust or block a device for next time.
- Hide the room from your network, remove people, replace the invite, and change the rules
  while the room is open.

<p align="center">
  <img src="docs/screenshots/rules.png" alt="Room rules: password, limit of people and visibility" width="49%" />
  <img src="docs/screenshots/password.png" alt="Room asking for its password" width="49%" />
</p>

## Download

Get the installer from the
[**Releases**](https://github.com/vitorferreira9/Veyra/releases/latest) page:

`Veyra-<version>-x64-setup.exe` installs the app for the current user, without administrator
rights. Everyone in the room needs Veyra, preferably in the same version.

The installer has no code-signing certificate, so Windows SmartScreen may warn about an
unknown publisher. Each release lists a SHA-256 checksum next to the installer; compare it
before you choose **More info** and **Run anyway**:

```powershell
Get-FileHash .\Veyra-<version>-x64-setup.exe
```

From then on Veyra updates itself: it downloads new releases from this page, checks their
SHA-256 and installs them when you close the app, or right away if you ask. It never does so
while you are in a room, and you can turn it off in the settings. Version 0.1.0 does not have
this yet and needs one last manual download.

Sound needs Windows 10 version 2004 or newer. Your identity and preferences live in
`%LOCALAPPDATA%\Veyra`; deleting that folder creates a new identity.

## How it works

1. **Invite.** It carries the host's public key, a random secret and the host's addresses. It
   lasts 24 hours and can be replaced.
2. **Find.** On the same network, computers find each other with mDNS. Across the internet,
   both leave their addresses, encrypted with a key made from the invite, on BitTorrent's
   public DHT.
3. **Connect.** Both sides send packets at the same time, and each router takes the other's
   as a reply. That opens a direct path without opening ports.
4. **Ask.** Over an authenticated QUIC connection, the host checks the invite and the password
   and decides who gets in.
5. **Watch.** Windows captures the screen, the graphics card encodes H.264, and WebRTC carries
   it to each person.

The full story, in Portuguese:
[architecture](docs/ARCHITECTURE.md) · [network](docs/NETWORKING.md) ·
[media](docs/MEDIA-PIPELINE.md) · [performance](docs/PERFORMANCE.md) ·
[security](docs/SECURITY.md) · [decisions](docs/DECISIONS.md) · [roadmap](docs/ROADMAP.md)

## Performance

Measured on one computer (Ryzen 5 4600G, RX 7600, 1080p60), so the internet's own delay is
not included:

| | |
| --- | --- |
| Capture to screen, 3 people watching | 8 ms median, up to 10 ms at the 95th percentile |
| Host CPU, 3 people watching | up to 2.5% |
| Sound delay | about 85 ms |
| Sending to 20 people (received, not displayed) | 61 to 62 FPS for everyone |

Each person watching in 1080p60 takes about 10.5 Mbps of the **host's upload**. That, not
Veyra, is what limits how many people fit.

## Known limitations

- **Some networks cannot connect directly.** Two strict routers, or some mobile and CGNAT
  connections, need a relay, and Veyra has none. It tells you when that happens.
- **Peer-to-peer shows IP addresses.** People in the room can see each other's, and so can the
  DHT computers that are asked. An invite contains the host's: send it only to who will watch.
- No microphone or chat yet.
- Programs opened by another one count as part of it. Choosing a game launcher, for example,
  also lets people hear the games it opened.
- Not tested on Windows 10, on NVIDIA or Intel graphics, above 1080p, or in long sessions.
- No external security audit. See the [security notes](docs/SECURITY.md).

## Building from source

Requirements: Windows 10 or 11 x64, [Rust](https://rustup.rs) 1.91 or newer with the MSVC
toolchain, and [Node.js](https://nodejs.org) 22 or newer. No FFmpeg, CMake or Docker.

```powershell
git clone https://github.com/vitorferreira9/Veyra.git
cd Veyra
.\scripts\build-app.ps1 -Installer
```

The app is written to `target\release\Veyra.exe` and the installer to
`target\release\bundle\nsis`. [CONTRIBUTING.md](CONTRIBUTING.md) shows how to test a whole
room on one computer.

### Tech stack

| Area | Library |
| --- | --- |
| App | Tauri 2, React, TypeScript, Tailwind CSS |
| Capture and codecs | Windows Graphics Capture, Media Foundation, Direct3D 11 |
| Sound | WASAPI process loopback, Opus |
| Media transport | str0m (WebRTC) |
| Rooms and discovery | iroh (QUIC), mDNS, mainline (BitTorrent DHT) |
| Storage | SQLite (rusqlite) |

## Releases

Releases are automated with [Release Please](https://github.com/googleapis/release-please).
Commits on `main` follow [Conventional Commits](https://www.conventionalcommits.org), and
merging the release pull request tags the version and publishes the installer. See
[CONTRIBUTING.md](CONTRIBUTING.md#releases).

## Contributing

Bug reports, ideas and pull requests are welcome. Reports from two real networks are the most
useful thing right now. Read [CONTRIBUTING.md](CONTRIBUTING.md) before you start.

## License

Veyra is free software, released under the [GNU General Public License v3.0](LICENSE).

The bundled Archivo typeface is licensed under the
[SIL Open Font License 1.1](docs/licenses/Archivo-OFL.txt). Icons come from
[Lucide](https://lucide.dev), under the ISC License.
