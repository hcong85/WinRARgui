# Project Note

## Project
WinRARgui is a macOS desktop archive manager built with Tauri, React, and TypeScript.

## Current Goal
Provide a WinRAR/7-Zip-style file explorer UX on macOS for browsing, creating, extracting, and testing archives.

## Current UX
- File-explorer-style archive browser
- Folder tree on the left
- File list on the right
- Classic-style toolbar with archive actions
- Breadcrumb/path navigation
- Status bar
- Context menu on archive rows
- Delete confirmation dialog with item preview
- Password prompt for protected archives
- Progress banner with percentage updates for add operations
- Only the folder tree and file list scroll; the overall window chrome stays fixed

## Supported Formats
- RAR
- 7Z
- ZIP
- TAR
- TGZ
- GZ

## Backend Routing
- `rar` / `unrar` for RAR archives
- `7zz` for 7Z archives
- `zipinfo` for ZIP detail listing
- `bsdtar` for ZIP, TAR, TGZ, and GZ extraction/rebuild flows

## Mutation Strategy
- `RAR`: mutate a temporary copy of the archive, then replace the original file
- `RAR` delete/rename use a shell-script execution path with retry logic because direct packaged-app invocation of `rar` was unreliable on this machine
- `7Z`: native `7zz` mutation commands
- `ZIP`, `TAR`, `TGZ`, `GZ`: rebuild-in-temp mutation flow

## Verified Mutation Behavior
- `RAR`: verified with the current temp-copy + shell-script + explicit `cd` workaround
- `7Z`: verified without needing a special working-directory workaround
- `ZIP`: verified with rebuild-in-temp mutation flow
- `TAR`: verified with rebuild-in-temp mutation flow
- `TGZ`: verified with rebuild-in-temp mutation flow
- `GZ`: verified with rebuild-in-temp mutation flow
- Based on current testing, only `RAR` needed the explicit working-directory/script workaround

## Current Capabilities
- Open supported archives
- Navigate archive folders like a file explorer
- Open nested archives from inside archives
- Create new archives in supported formats
- Create empty archives in supported formats, including marker-based empty RAR archives
- Extract whole archive or selected entries
- Test archive integrity
- Drag files/folders into an open archive to add them
- Rename and delete entries across all supported formats
- Show original size, packed size, and ratio where backend data is available or derivable
- Lightweight persistent debug logging is available for backend failures

## Current Limitations
- `TGZ` and `GZ` per-entry packed size and ratio are estimated from container-level gzip stats
- Progress percentage is most accurate during staging/copying; final compression/update phase is still phase-based rather than true backend stream parsing
- Empty RAR archives use a hidden internal marker that is filtered from the UI and removed after real files are added
- RAR mutation reliability depends on the current shell-script workaround on this machine; if that environment changes, logs should be checked first

## Debug Logging
- Failure-oriented backend logs are written to the macOS temp directory as `winrargui-debug.log`
- Logs include app version and a build marker for troubleshooting packaged-app behavior
- Logging is intentionally reduced now and focuses on mutation failures rather than routine successes
- Current troubleshooting marker for the RAR mutation fix: `rar-shell-workaround-v2`

## Tool Discovery
- `rar`, `unrar`, `7zz`/`7z`, `bsdtar`/`tar` are discovered from `PATH` at runtime
- optional explicit backend overrides can still be passed from the app when needed

## Build Commands
- `npm run build`
- `npm run tauri build`
- `cargo test` in `src-tauri`

## Packaging Workflow
- Packaged app and DMG are rebuilt after user-visible changes so testing can always happen on the latest binary
- Current packaged artifacts are expected to reflect the latest implemented fixes unless a rebuild explicitly failed

## Packaged Output
- App bundle: `src-tauri/target/release/bundle/macos/WinRARgui.app`
- DMG: `src-tauri/target/release/bundle/dmg/WinRARgui_0.1.0_aarch64.dmg`

## Good Next Steps
- Add overwrite/conflict handling dialogs
- Add keyboard shortcuts and menu bar actions
- Add drag-out extraction from archive to Finder
- Improve true compression-phase progress parsing for `rar` and `7zz`
