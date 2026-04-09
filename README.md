# WinRARgui

WinRARgui is a macOS desktop archive manager built with Tauri, React, and TypeScript.

The goal is not to clone WinRAR exactly, but to provide a WinRAR/7-Zip-style file explorer experience on macOS for browsing, creating, extracting, and editing archives.

## Features

- File-explorer-style archive browser
- Folder tree and breadcrumb navigation
- Open nested archives from inside archives
- Create new archives in multiple formats
- Create empty archives
- Drag files and folders into an open archive to add them
- Extract full archives or selected entries
- Rename and delete entries
- Inline rename editing
- Right-click context menu
- Password prompt for protected archives
- Progress banner for add operations
- Original size, packed size, and ratio columns

## Supported Formats

- RAR
- 7Z
- ZIP
- TAR
- TGZ
- GZ

## Format Support Matrix

| Format | Open | Create | Empty Create | Add Files | Rename | Delete | Test |
| --- | --- | --- | --- | --- | --- | --- | --- |
| RAR | Yes | Yes | Yes | Yes | Yes | Yes | Yes |
| 7Z | Yes | Yes | Yes | Yes | Yes | Yes | Yes |
| ZIP | Yes | Yes | Yes | Yes | Yes | Yes | Yes |
| TAR | Yes | Yes | Yes | Yes | Yes | Yes | Yes |
| TGZ | Yes | Yes | Yes | Yes | Yes | Yes | Yes |
| GZ | Yes | Yes | Yes | Yes | Yes | Yes | Yes |

## Notes On Metadata

- `RAR`, `7Z`, and `ZIP` can show meaningful original size, packed size, and ratio per entry.
- `TAR` shows `Packed = Size` and `Ratio = 0%`, because tar itself is not compressed.
- `TGZ` and `GZ` packed size and ratio are estimated from gzip container-level data, so they are useful but not exact per-file compression metrics.

## Backend Strategy

WinRARgui routes operations by archive type:

- `rar` / `unrar` for RAR
- `7zz` for 7Z
- `zipinfo` for ZIP detail listing
- `bsdtar` / `tar` for ZIP, TAR, TGZ, and GZ extraction and rebuild flows

## Important Implementation Notes

- `RAR` mutation is the most platform-sensitive path in the app.
- On this machine, direct packaged-app invocation of `rar` for delete and rename was unreliable.
- The current workaround is:
  - mutate a temporary copy of the archive
  - execute the RAR mutation through a shell script
  - explicitly `cd` into the temp archive directory
  - retry certain silent failures

Other formats currently do not require this workaround.

## Requirements

- macOS
- Node.js
- Rust toolchain
- Xcode command line tools / working macOS build environment
- Archive tools available in `PATH`

Expected commands:

- `rar`
- `unrar`
- `7zz` or `7z`
- `bsdtar` or `tar`
- `zipinfo`

The app discovers these tools from `PATH` at runtime.

## Development

Install dependencies:

```bash
npm install
```

Run in development mode:

```bash
npm run tauri dev
```

Build frontend only:

```bash
npm run build
```

Run backend tests:

```bash
cd src-tauri
cargo test
```

Build the packaged app:

```bash
npm run tauri build
```

## Packaged Output

- App bundle: `src-tauri/target/release/bundle/macos/WinRARgui.app`
- DMG: `src-tauri/target/release/bundle/dmg/WinRARgui_0.1.0_aarch64.dmg`

## Debug Logging

For backend troubleshooting, the app writes failure-oriented logs to the macOS temp directory as:

```text
winrargui-debug.log
```

The log includes:

- app version
- build marker
- failure-focused mutation diagnostics

Current troubleshooting marker:

```text
rar-shell-workaround-v2
```

## Current Limitations

- `TGZ` and `GZ` per-entry packed size and ratio are estimated, not exact.
- Add-operation progress is most accurate during file staging/copying; final compression/update progress is still phase-based.
- Empty `RAR` archives use a hidden internal marker that is filtered from the UI and removed after real files are added.
- The RAR mutation workaround is currently pragmatic and environment-specific rather than elegant.

## Project Status

This project is actively evolving. The codebase already supports real archive workflows across all listed formats, but there is still room to improve polish, conflict handling, and backend progress accuracy.

## Good Next Steps

- Overwrite/conflict dialogs
- Keyboard shortcuts
- Menu bar actions
- Drag files out of an archive to extract
- More accurate compression-phase progress parsing for `rar` and `7zz`

## Contributing

Contributions are welcome.

If you open an issue or PR, include:

- archive format involved
- exact action attempted
- expected vs actual behavior
- relevant log lines from `winrargui-debug.log` when backend behavior is involved

## License

License not added yet.
