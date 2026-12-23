# Contributing to Veyra

Thanks for helping. This guide covers how to set up the project, how to test a room on one
computer, and how releases are made.

## Reporting bugs and asking for features

Use the [issue templates](https://github.com/vitorferreira9/Veyra/issues/new/choose). For a
connection problem, say whether the computers are on the same network and what appears under
the room's name. **Never post an invite:** it contains the host's IP addresses.

## Development setup

1. Install [Rust](https://rustup.rs) 1.91 or newer (rustup offers the Visual Studio C++ build
   tools it needs) and [Node.js](https://nodejs.org) 22 or newer.
2. Build the interface, which the Rust side embeds, then run the tests:

   ```powershell
   cd apps\desktop; npm ci; npm run build; cd ..\..
   cargo test --workspace
   ```

   The tests of the video encoders and of sound capture need a real graphics card and sound
   device. CI skips them.
3. Build the app:

   ```powershell
   .\scripts\build-app.ps1
   ```

If the build complains about `RC.EXE`, the newest Windows SDK is incomplete. Point
`RC_x86_64_pc_windows_msvc` to the `rc.exe` of another SDK, as that script does.

## Testing on one computer

Run a second copy with its own identity:

```powershell
$env:VEYRA_DATA = "$env:TEMP\veyra-b"; .\target\release\Veyra.exe
```

`veyra-poc` hosts and watches from the command line. These scripts use it to measure a whole
room with a synthetic source, and write to `reports\tmp`:

```powershell
cargo build --release -p veyra-poc
.\scripts\test-room.ps1 -Viewers 3 -Seconds 20
.\scripts\test-room.ps1 -Viewers 1 -HostExtra "--simulate-loss 3"
.\scripts\test-sound.ps1
```

`-Internet` meets through the public DHT and uses only the internet path.
`--simulate-bandwidth 3` and `--simulate-outage 6:4` imitate slow and broken networks.

## Making a change

- Read [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) first (in Portuguese). Rules live in
  `crates/core`, and Tauri commands only pass calls along.
- Keep pull requests small and focused on one thing.
- Follow the existing style, and add no new dependency without a good reason.
- No central server, no relay, and nothing that changes the user's router.
- Queues are bounded: drop late frames, never let the delay grow.
- Treat everything from the network as hostile: limit sizes and validate.
- Update the document in `docs` that your change affects. Do not claim what was not tested.
- For UI changes, check the smallest window (820 × 560) too, and add screenshots.

## Releases

Write commit messages (or squash-merge titles) as
[Conventional Commits](https://www.conventionalcommits.org): `feat:` for a new feature, `fix:`
for a bug fix. `chore:`, `docs:`, `refactor:` and `test:` make no release.

On every push to `main`,
[`release-please.yml`](.github/workflows/release-please.yml) updates a pull request titled
`chore(main): release x.y.z` with the next version and `CHANGELOG.md`. Merging it creates the
tag and the release, then calls [`release.yml`](.github/workflows/release.yml), which builds
the installer and attaches it with its SHA-256 checksum.

Installed copies update themselves from the latest release, so publishing one reaches everybody.
They look for `Veyra-<version>-x64-setup.exe`: keep that name. Drafts and pre-releases are
ignored.

The version is kept in `Cargo.toml` (`workspace.package.version`). A tag can still be pushed by
hand if it matches that version and `CHANGELOG.md` has its section.

## License

By contributing, you agree that your contributions are licensed under the
[GPL-3.0](LICENSE).
