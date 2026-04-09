import { useEffect, useState, type MouseEvent } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { ask, open, save } from "@tauri-apps/plugin-dialog";
import "./App.css";

const RECENT_ARCHIVES_KEY = "winrargui.recentArchives";
const SETTINGS_KEY = "winrargui.settings";

type ArchiveEntry = {
  name: string;
  entryType: string;
  size: number | null;
  packedSize: number | null;
  ratio: string | null;
  modifiedAt: string | null;
  attributes: string | null;
  crc32: string | null;
  hostOs: string | null;
  compression: string | null;
};

type ExplorerRow = {
  key: string;
  name: string;
  path: string;
  rowType: "File" | "Directory";
  size: number | null;
  packedSize: number | null;
  ratio: string | null;
  modifiedAt: string | null;
  compression: string | null;
  entryNames: string[];
};

type FolderTreeNode = {
  path: string;
  name: string;
  depth: number;
};

type SortKey = "name" | "rowType" | "size" | "packedSize" | "ratio" | "modifiedAt" | "compression";

type SortState = {
  key: SortKey;
  direction: "asc" | "desc";
};

type ArchiveListing = {
  archivePath: string;
  archiveName: string;
  format: string | null;
  backendPath: string;
  entries: ArchiveEntry[];
};

type CreateArchiveResult = {
  archivePath: string;
  sourceCount: number;
  backendPath: string;
};

type ArchiveEditResult = {
  archivePath: string;
  affectedEntries: number;
  backendPath: string;
};

type ArchiveTestResult = {
  archivePath: string;
  backendPath: string;
  status: string;
};

type NestedArchiveResult = {
  extractedPath: string;
  tempDirectory: string;
  backendPath: string;
};

type ArchiveHistoryEntry = {
  archivePath: string;
  currentPath: string;
};

type PasswordDialogState = {
  title: string;
  message: string;
  onSubmit: (password: string | null) => void;
};

type ContextMenuState = {
  x: number;
  y: number;
  row: ExplorerRow;
};

type ArchiveProgressPayload = {
  phase: string;
  percent: number;
  detail: string | null;
};

type AppSettings = {
  rarPath: string;
  unrarPath: string;
  defaultExtractPath: string;
};

const DEFAULT_SETTINGS: AppSettings = {
  rarPath: "",
  unrarPath: "",
  defaultExtractPath: "",
};

const DEFAULT_SORT: SortState = {
  key: "name",
  direction: "asc",
};

function App() {
  const [archive, setArchive] = useState<ArchiveListing | null>(null);
  const [settings] = useState<AppSettings>(() => readSettings());
  const [debugLogPath, setDebugLogPath] = useState<string | null>(null);
  const [password, setPassword] = useState("");
  const [currentPath, setCurrentPath] = useState("");
  const [archiveHistory, setArchiveHistory] = useState<ArchiveHistoryEntry[]>([]);
  const [selectedEntries, setSelectedEntries] = useState<string[]>([]);
  const [sortState, setSortState] = useState<SortState>(DEFAULT_SORT);
  const [busy, setBusy] = useState(false);
  const [status, setStatus] = useState("Ready");
  const [activityLabel, setActivityLabel] = useState<string | null>(null);
  const [activityProgress, setActivityProgress] = useState<number | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [dropState, setDropState] = useState<"idle" | "hover">("idle");
  const [passwordDialog, setPasswordDialog] = useState<PasswordDialogState | null>(null);
  const [passwordInput, setPasswordInput] = useState("");
  const [renamingPath, setRenamingPath] = useState<string | null>(null);
  const [renameInput, setRenameInput] = useState("");
  const [contextMenu, setContextMenu] = useState<ContextMenuState | null>(null);

  useEffect(() => {
    readRecentArchives();
    void invoke<string>("get_debug_log_path").then(setDebugLogPath).catch(() => null);
  }, []);

  useEffect(() => {
    let unlisten: (() => void) | undefined;

    void getCurrentWindow()
      .onDragDropEvent((event) => {
        if (event.payload.type === "over") {
          setDropState("hover");
          return;
        }

        if (event.payload.type === "drop") {
          setDropState("idle");
          void handleDroppedPaths(event.payload.paths);
          return;
        }

        setDropState("idle");
      })
      .then((cleanup) => {
        unlisten = cleanup;
      })
      .catch(() => {
        setStatus("Drag and drop is unavailable in this session");
      });

    return () => {
      unlisten?.();
    };
  }, [archive, busy, password, currentPath]);

  useEffect(() => {
    if (!contextMenu) {
      return;
    }

    const handlePointer = () => setContextMenu(null);
    window.addEventListener("click", handlePointer);

    return () => {
      window.removeEventListener("click", handlePointer);
    };
  }, [contextMenu]);

  useEffect(() => {
    let unlisten: (() => void) | undefined;

    void listen<ArchiveProgressPayload>("archive-progress", (event) => {
      setActivityLabel(event.payload.detail ?? event.payload.phase);
      setActivityProgress(event.payload.percent);
    }).then((cleanup) => {
      unlisten = cleanup;
    });

    return () => {
      unlisten?.();
    };
  }, []);

  async function withPasswordRetry<T>(
    action: (nextPassword: string | null) => Promise<T>,
    title: string,
    message: string,
  ): Promise<T> {
    try {
      return await action(password.trim() || null);
    } catch (err) {
      const detail = String(err).toLowerCase();
      if (!needsPassword(detail)) {
        throw err;
      }

      const nextPassword = await requestPassword(title, message);
      if (!nextPassword) {
        throw err;
      }

      setPassword(nextPassword);
      return action(nextPassword);
    }
  }

  function requestPassword(title: string, message: string) {
    setPasswordInput(password);

    return new Promise<string | null>((resolve) => {
      setPasswordDialog({
        title,
        message,
        onSubmit: resolve,
      });
    });
  }

  function closePasswordDialog(nextPassword: string | null) {
    if (!passwordDialog) {
      return;
    }

    passwordDialog.onSubmit(nextPassword);
    setPasswordDialog(null);
  }

  function startInlineRename(fromPath: string) {
    const fromName = basename(fromPath);
    setRenameInput(fromName);
    setRenamingPath(fromPath);
  }

  function stopInlineRename() {
    setRenamingPath(null);
    setRenameInput("");
  }

  async function pickArchive() {
    setError(null);

    const filePath = await open({
      multiple: false,
      filters: [{ name: "Supported Archives", extensions: ["rar", "7z", "zip", "tar", "tgz", "gz"] }],
    });

    if (typeof filePath !== "string") {
      return;
    }

    await loadArchive(filePath);
  }

  async function loadArchive(archivePath: string, nextPath = "", preserveHistory = false) {
    setBusy(true);
    setActivityLabel("Opening archive...");
    setActivityProgress(null);
    setError(null);
    setStatus("Loading archive...");

    try {
      const listing = await withPasswordRetry(
        (nextPassword) => invoke<ArchiveListing>("list_archive", {
          archivePath,
          password: nextPassword,
          overrides: backendOverrides(settings),
        }),
        "Archive Password",
        "Enter the password to open this archive.",
      );

      setArchive(listing);
      const availablePaths = new Set(buildFolderTree(listing.entries).map((node) => node.path));
      setCurrentPath(nextPath && availablePaths.has(nextPath) ? nextPath : "");
      setSelectedEntries([]);
      setSortState(DEFAULT_SORT);
      if (!preserveHistory) {
        setArchiveHistory([]);
      }
      rememberRecentArchive(listing.archivePath);
      setStatus(`Loaded ${listing.entries.length} entries from ${listing.archiveName}`);
    } catch (err) {
      const message = String(err);
      setError(message);
      setStatus("Archive load failed");
    } finally {
      setActivityLabel(null);
      setActivityProgress(null);
      setBusy(false);
    }
  }

  async function reloadArchive() {
    if (!archive) {
      return;
    }

    await loadArchive(archive.archivePath, currentPath, true);
  }

  async function goBackArchive() {
    const previous = archiveHistory[archiveHistory.length - 1];
    if (!previous) {
      return;
    }

    setArchiveHistory((current) => current.slice(0, -1));
    await loadArchive(previous.archivePath, previous.currentPath, true);
  }

  async function createArchiveFromFiles() {
    setError(null);

    const sourcePaths = await open({
      multiple: true,
      directory: false,
    });

    if (!Array.isArray(sourcePaths) || sourcePaths.length === 0) {
      return;
    }

    await createArchive(sourcePaths, "NewArchive");
  }

  async function createArchiveFromFolder() {
    setError(null);

    const folderPath = await open({
      multiple: false,
      directory: true,
    });

    if (typeof folderPath !== "string") {
      return;
    }

    const folderParts = folderPath.split("/").filter(Boolean);
    const folderName = folderParts[folderParts.length - 1] ?? "Archive";
    await createArchive([folderPath], folderName);
  }

  async function createArchive(sourcePaths: string[], defaultArchiveName: string) {
    const archivePath = await save({
      defaultPath: defaultArchiveName,
      filters: [
        { name: "RAR Archive", extensions: ["rar"] },
        { name: "7Z Archive", extensions: ["7z"] },
        { name: "ZIP Archive", extensions: ["zip"] },
        { name: "TAR Archive", extensions: ["tar"] },
        { name: "Compressed TAR Archive", extensions: ["tgz", "gz"] },
      ],
    });

    if (typeof archivePath !== "string") {
      return;
    }

    setBusy(true);
    setActivityLabel("Creating archive...");
    setActivityProgress(null);
    setError(null);
    setStatus("Creating archive...");

    try {
      const result = await invoke<CreateArchiveResult>("create_archive", {
        sourcePaths,
        archivePath,
        overrides: backendOverrides(settings),
      });

      rememberRecentArchive(result.archivePath);
      setStatus(`Created archive from ${result.sourceCount} source item${result.sourceCount === 1 ? "" : "s"}`);
      await loadArchive(result.archivePath);
    } catch (err) {
      const message = String(err);
      setError(message);
      setStatus("Archive creation failed");
    } finally {
      setActivityLabel(null);
      setActivityProgress(null);
      setBusy(false);
    }
  }

  async function createEmptyArchive() {
    const archivePath = await save({
      defaultPath: "NewArchive.rar",
      filters: [
        { name: "RAR Archive", extensions: ["rar"] },
        { name: "7Z Archive", extensions: ["7z"] },
        { name: "ZIP Archive", extensions: ["zip"] },
        { name: "TAR Archive", extensions: ["tar"] },
        { name: "Compressed TAR Archive", extensions: ["tgz", "gz"] },
      ],
    });

    if (typeof archivePath !== "string") {
      return;
    }

    setBusy(true);
    setActivityLabel("Creating empty archive...");
    setActivityProgress(null);
    setError(null);
    setStatus("Creating empty archive...");

    try {
      const result = await invoke<CreateArchiveResult>("create_empty_archive", {
        archivePath,
        overrides: backendOverrides(settings),
      });

      setStatus("Created empty archive");
      await loadArchive(result.archivePath);
    } catch (err) {
      const message = String(err);
      setError(message);
      setStatus("Empty archive creation failed");
    } finally {
      setActivityLabel(null);
      setActivityProgress(null);
      setBusy(false);
    }
  }

  async function testCurrentArchive() {
    if (!archive) {
      return;
    }

    setBusy(true);
    setActivityLabel("Testing archive...");
    setActivityProgress(null);
    setError(null);
    setStatus("Testing archive integrity...");

    try {
      await withPasswordRetry(
        (nextPassword) => invoke<ArchiveTestResult>("test_archive", {
          archivePath: archive.archivePath,
          password: nextPassword,
          overrides: backendOverrides(settings),
        }),
        "Archive Password",
        "Enter the password to test this archive.",
      );

      setStatus("Archive integrity check passed");
    } catch (err) {
      const message = String(err);
      setError(message);
      setStatus("Archive integrity test failed");
    } finally {
      setActivityLabel(null);
      setActivityProgress(null);
      setBusy(false);
    }
  }

  async function handleDroppedPaths(paths: string[]) {
    if (busy || paths.length === 0) {
      return;
    }

    setError(null);

    if (archive) {
      await addEntriesToOpenArchive(paths);
      return;
    }

    const rarPaths = paths.filter((path) => path.toLowerCase().endsWith(".rar"));
    if (rarPaths.length === 1 && paths.length === 1) {
      await loadArchive(rarPaths[0]);
      return;
    }

    const fallbackName = inferArchiveName(paths);
    await createArchive(paths, fallbackName);
  }

  async function addEntriesToOpenArchive(sourcePaths: string[]) {
    if (!archive || sourcePaths.length === 0) {
      return;
    }

    setBusy(true);
    setActivityLabel("Adding files to archive...");
    setActivityProgress(0);
    setError(null);
    setStatus("Adding dropped items to archive...");

    try {
      const result = await withPasswordRetry(
        (nextPassword) => invoke<ArchiveEditResult>("add_archive_entries", {
          archivePath: archive.archivePath,
          sourcePaths,
          archivePrefix: currentPath || null,
          password: nextPassword,
          overrides: backendOverrides(settings),
        }),
        "Archive Password",
        "Enter the password to add files to this archive.",
      );

      setStatus(`Added ${result.affectedEntries} item${result.affectedEntries === 1 ? "" : "s"} to archive`);
      await loadArchive(archive.archivePath, currentPath, true);
    } catch (err) {
      const message = String(err);
      setError(message);
      setStatus("Add to archive failed");
    } finally {
      setActivityLabel(null);
      setActivityProgress(null);
      setBusy(false);
    }
  }

  async function openExplorerRow(row: ExplorerRow) {
    if (row.rowType === "Directory") {
      openFolder(row.path);
      return;
    }

    const nestedArchivePath = row.entryNames[0];
    if (!archive || !isNestedArchiveFile(nestedArchivePath)) {
      return;
    }

    setBusy(true);
    setActivityLabel("Opening nested archive...");
    setActivityProgress(null);
    setError(null);
    setStatus("Opening nested archive...");

    try {
      const result = await withPasswordRetry(
        (nextPassword) => invoke<NestedArchiveResult>("extract_archive_entry_to_temp", {
          archivePath: archive.archivePath,
          entryPath: nestedArchivePath,
          password: nextPassword,
          overrides: backendOverrides(settings),
        }),
        "Nested Archive Password",
        "Enter the password to open this nested archive.",
      );

      setArchiveHistory((current) => [
        ...current,
        {
          archivePath: archive.archivePath,
          currentPath,
        },
      ]);
      await loadArchive(result.extractedPath, "", true);
    } catch (err) {
      const message = String(err);
      setError(message);
      setStatus("Could not open nested archive");
    } finally {
      setActivityLabel(null);
      setActivityProgress(null);
      setBusy(false);
    }
  }

  async function deleteEntries(entriesToDelete: string[]) {
    if (!archive || entriesToDelete.length === 0) {
      return;
    }

    const preview = entriesToDelete.slice(0, 5).join("\n");
    const suffix = entriesToDelete.length > 5
      ? `\n...and ${entriesToDelete.length - 5} more`
      : "";
    const confirmed = await ask(
      `Delete ${entriesToDelete.length} selected entr${entriesToDelete.length === 1 ? "y" : "ies"} from the archive?\n\n${preview}${suffix}`,
      {
        title: "Confirm Delete",
        kind: "warning",
        okLabel: "Delete",
        cancelLabel: "Cancel",
      },
    );

    if (!confirmed) {
      return;
    }

    setBusy(true);
    setActivityLabel("Deleting from archive...");
    setActivityProgress(null);
    setError(null);
    setStatus("Deleting from archive...");

    try {
      const result = await withPasswordRetry(
        (nextPassword) => invoke<ArchiveEditResult>("delete_archive_entries", {
          archivePath: archive.archivePath,
          entries: entriesToDelete,
          password: nextPassword,
          overrides: backendOverrides(settings),
        }),
        "Archive Password",
        "Enter the password to modify this archive.",
      );

      setStatus(`Deleted ${result.affectedEntries} entr${result.affectedEntries === 1 ? "y" : "ies"} from archive`);
      await loadArchive(result.archivePath, currentPath);
    } catch (err) {
      const message = String(err);
      try {
        const listing = await invoke<ArchiveListing>("list_archive", {
          archivePath: archive.archivePath,
          password: password.trim() || null,
          overrides: backendOverrides(settings),
        });

        const stillExists = entriesToDelete.some((entry) => listing.entries.some((item) => item.name === entry));
        if (!stillExists) {
          setArchive(listing);
          const availablePaths = new Set(buildFolderTree(listing.entries).map((node) => node.path));
          setCurrentPath(currentPath && availablePaths.has(currentPath) ? currentPath : "");
          setSelectedEntries([]);
          setSortState(DEFAULT_SORT);
          setStatus(`Deleted ${entriesToDelete.length} entr${entriesToDelete.length === 1 ? "y" : "ies"} from archive`);
          setError(null);
          return;
        }
      } catch {
      }

      setError(message);
      if (debugLogPath) {
        setError(`${message}\n\nDebug log: ${debugLogPath}`);
      }
      setStatus("Delete failed");
    } finally {
      setActivityLabel(null);
      setActivityProgress(null);
      setBusy(false);
    }
  }

  async function deleteSelectedEntries() {
    await deleteEntries(selectedEntries);
  }

  async function renameEntry(fromPath: string) {
    if (!archive) {
      return false;
    }

    const fromName = basename(fromPath);
    const nextName = renameInput.trim();

    if (!nextName || nextName === fromName || nextName.includes("/")) {
      return false;
    }

    const fromParts = splitArchivePath(fromPath);
    const toPath = [...fromParts.slice(0, -1), nextName].join("/");

    setBusy(true);
    setActivityLabel("Renaming entry...");
    setActivityProgress(null);
    setError(null);
    setStatus("Renaming archive entry...");

    try {
      await withPasswordRetry(
        (nextPassword) => invoke<ArchiveEditResult>("rename_archive_entry", {
          archivePath: archive.archivePath,
          fromPath,
          toPath,
          isDirectory: selectedRow?.path === fromPath ? selectedRow.rowType === "Directory" : false,
          password: nextPassword,
          overrides: backendOverrides(settings),
        }),
        "Archive Password",
        "Enter the password to rename entries in this archive.",
      );

      setStatus(`Renamed ${fromName} to ${nextName}`);
      stopInlineRename();
      await loadArchive(archive.archivePath, currentPath);
      return true;
    } catch (err) {
      const message = String(err);
      setError(message);
      setStatus("Rename failed");
      return false;
    } finally {
      setActivityLabel(null);
      setActivityProgress(null);
      setBusy(false);
    }
  }

  async function renameSelectedEntry() {
    if (!selectedRow) {
      return;
    }

    startInlineRename(selectedRow.path);
  }

  function rememberRecentArchive(archivePath: string) {
    const current = readRecentArchives();
    const next = [archivePath, ...current.filter((path) => path !== archivePath)].slice(0, 8);
    window.localStorage.setItem(RECENT_ARCHIVES_KEY, JSON.stringify(next));
  }

  function toggleRow(row: ExplorerRow) {
    const rowEntries = Array.from(new Set(row.entryNames));

    setSelectedEntries((current) => {
      const everySelected = rowEntries.every((entry) => current.includes(entry));
      if (everySelected) {
        return current.filter((entry) => !rowEntries.includes(entry));
      }

      return Array.from(new Set([...current, ...rowEntries]));
    });
  }

  function toggleAllEntries() {
    if (!archive) {
      return;
    }

    const entryNames = Array.from(new Set(buildExplorerRows(archive.entries, currentPath).flatMap((row) => row.entryNames)));
    setSelectedEntries((current) =>
      current.length === entryNames.length ? [] : entryNames,
    );
  }

  function openFolder(path: string) {
    setCurrentPath(path);
  }

  const explorerRows = archive ? sortExplorerRows(buildExplorerRows(archive.entries, currentPath), sortState) : [];
  const breadcrumbSegments = currentPath ? splitArchivePath(currentPath) : [];
  const folderTree = archive ? buildFolderTree(archive.entries) : [];
  const selectedRow = explorerRows.find((row) => {
    const rowEntries = Array.from(new Set(row.entryNames));
    return rowEntries.length === selectedEntries.length
      && rowEntries.every((entry) => selectedEntries.includes(entry));
  }) ?? null;
  const selectedVisibleEntries = explorerRows.flatMap((row) => row.entryNames).filter((entry, index, all) => all.indexOf(entry) === index && selectedEntries.includes(entry));
  const selectedVisibleSize = explorerRows
    .filter((row) => row.entryNames.some((entry) => selectedEntries.includes(entry)))
    .reduce((total, row) => total + (row.size ?? 0), 0);

  async function extractSelection() {
    await extractEntries(selectedEntries.length > 0 ? selectedEntries : null);
  }

  async function extractEntries(entries: string[] | null) {
    if (!archive) {
      return;
    }

    const destination = await open({
      directory: true,
      multiple: false,
      defaultPath: settings.defaultExtractPath || archive.archivePath,
    });

    if (typeof destination !== "string") {
      return;
    }

    setBusy(true);
    setActivityLabel(entries ? "Extracting selected items..." : "Extracting archive...");
    setActivityProgress(null);
    setError(null);
    setStatus("Extracting archive...");

    try {
      await withPasswordRetry(
        (nextPassword) => invoke("extract_archive", {
          archivePath: archive.archivePath,
          destination,
          password: nextPassword,
          entries,
          overrides: backendOverrides(settings),
        }),
        "Archive Password",
        "Enter the password to extract from this archive.",
      );

      setStatus(
        entries
          ? `Extracted ${entries.length} selected item${entries.length === 1 ? "" : "s"}`
          : `Extracted all ${archive.entries.length} items`,
      );
    } catch (err) {
      const message = String(err);
      setError(message);
      setStatus("Extraction failed");
    } finally {
      setActivityLabel(null);
      setActivityProgress(null);
      setBusy(false);
    }
  }

  function toggleSort(key: SortKey) {
    setSortState((current) =>
      current.key === key
        ? { key, direction: current.direction === "asc" ? "desc" : "asc" }
        : { key, direction: key === "name" || key === "rowType" ? "asc" : "desc" },
    );
  }

  function showContextMenu(event: MouseEvent, row: ExplorerRow) {
    event.preventDefault();
    setSelectedEntries(Array.from(new Set(row.entryNames)));
    setContextMenu({
      x: event.clientX,
      y: event.clientY,
      row,
    });
  }

  async function extractRow(row: ExplorerRow) {
    setContextMenu(null);
    await extractEntries(row.entryNames);
  }

  async function renameRow(row: ExplorerRow) {
    setContextMenu(null);
    startInlineRename(row.path);
  }

  async function deleteRow(row: ExplorerRow) {
    setContextMenu(null);
    await deleteEntries(Array.from(new Set(row.entryNames)));
  }

  return (
    <main className="app-shell">
      {dropState === "hover" ? (
        <div className="drop-overlay">
          <div className="drop-card">
            <p className="eyebrow">Drop action</p>
            <h2>{archive ? "Drop files to add into the archive" : "Drop a `.rar` to open it"}</h2>
            <p>{archive ? "Dropped files and folders are added to the current archive folder." : "Drop files or folders to create a new archive."}</p>
          </div>
        </div>
      ) : null}

      {busy && activityLabel ? (
        <div className="activity-banner" role="status" aria-live="polite">
          <div className="activity-copy">
            <span className="activity-title">Working</span>
            <span className="activity-text">
              {activityLabel}
              {activityProgress !== null ? ` ${Math.round(activityProgress)}%` : ""}
            </span>
          </div>
          <div className="activity-bar" aria-hidden="true">
            <span
              className={`activity-bar-fill ${activityProgress === null ? "activity-bar-indeterminate" : ""}`}
              style={activityProgress !== null ? { width: `${Math.max(4, Math.min(100, activityProgress))}%` } : undefined}
            />
          </div>
        </div>
      ) : null}

      {passwordDialog ? (
        <div className="modal-overlay">
          <div className="modal-card">
            <h2>{passwordDialog.title}</h2>
            <p>{passwordDialog.message}</p>
            <input
              autoFocus
              type="password"
              value={passwordInput}
              onChange={(event) => setPasswordInput(event.currentTarget.value)}
              placeholder="Password"
              onKeyDown={(event) => {
                if (event.key === "Enter") {
                  closePasswordDialog(passwordInput.trim() || null);
                }
                if (event.key === "Escape") {
                  closePasswordDialog(null);
                }
              }}
            />
            <div className="modal-actions">
              <button className="ghost-button" onClick={() => closePasswordDialog(null)}>
                Cancel
              </button>
              <button onClick={() => closePasswordDialog(passwordInput.trim() || null)}>
                Continue
              </button>
            </div>
          </div>
        </div>
      ) : null}

      {contextMenu ? (
        <div className="context-menu" style={{ left: contextMenu.x, top: contextMenu.y }}>
          <button onClick={() => void openExplorerRow(contextMenu.row)}>
            {contextMenu.row.rowType === "Directory" || isNestedArchiveFile(contextMenu.row.path) ? "Open" : "Open"}
          </button>
          <button onClick={() => void extractRow(contextMenu.row)}>Extract</button>
          <button onClick={() => void renameRow(contextMenu.row)}>
            Rename
          </button>
          <button onClick={() => void deleteRow(contextMenu.row)}>Delete</button>
        </div>
      ) : null}

      <header className="topbar">
        <div className="window-title">
          <span className="window-appname">WinRARgui</span>
          <span className="window-subtitle">Archive Explorer</span>
        </div>
        <div className="toolbar">
          <div className="toolbar-group">
            <button className="tool-button" onClick={() => void pickArchive()} disabled={busy}>
              <span className="tool-icon">[O]</span>
              <span className="tool-label">Open</span>
            </button>
            <button className="tool-button" onClick={() => void goBackArchive()} disabled={busy || archiveHistory.length === 0}>
              <span className="tool-icon">[BK]</span>
              <span className="tool-label">Back</span>
            </button>
            <button className="tool-button" onClick={() => void reloadArchive()} disabled={busy || !archive}>
              <span className="tool-icon">[R]</span>
              <span className="tool-label">Refresh</span>
            </button>
          </div>
          <div className="toolbar-group">
            <button className="tool-button" onClick={() => void createArchiveFromFiles()} disabled={busy}>
              <span className="tool-icon">[+F]</span>
              <span className="tool-label">Add Files</span>
            </button>
            <button className="tool-button" onClick={() => void createArchiveFromFolder()} disabled={busy}>
              <span className="tool-icon">[+D]</span>
              <span className="tool-label">Add Folder</span>
            </button>
            <button className="tool-button" onClick={() => void createEmptyArchive()} disabled={busy}>
              <span className="tool-icon">[NEW]</span>
              <span className="tool-label">New Empty</span>
            </button>
          </div>
          <div className="toolbar-group">
            <button className="tool-button" onClick={() => void testCurrentArchive()} disabled={busy || !archive}>
              <span className="tool-icon">[T]</span>
              <span className="tool-label">Test</span>
            </button>
            <button className="tool-button" onClick={() => void extractSelection()} disabled={busy || !archive}>
              <span className="tool-icon">[X]</span>
              <span className="tool-label">Extract</span>
            </button>
          </div>
          <div className="toolbar-group">
            <button className="tool-button" onClick={() => void renameSelectedEntry()} disabled={busy || !selectedRow}>
              <span className="tool-icon">[RN]</span>
              <span className="tool-label">Rename</span>
            </button>
            <button className="tool-button" onClick={() => void deleteSelectedEntries()} disabled={busy || selectedEntries.length === 0}>
              <span className="tool-icon">[D]</span>
              <span className="tool-label">Delete</span>
            </button>
          </div>
        </div>
      </header>

      <section className="workspace">
        <section className="content">
          {error ? <pre className="error-box inline-error">{error}</pre> : null}

          <div className="panel table-panel">
            <div className="table-toolbar">
              <div>
                <h2>Archive contents</h2>
                <p>{archive?.archiveName ?? "Choose a RAR archive to begin."}</p>
              </div>
              <button onClick={toggleAllEntries} disabled={!archive || busy || explorerRows.length === 0}>
                {explorerRows.length > 0 && explorerRows.every((row) => row.entryNames.every((entry) => selectedEntries.includes(entry)))
                  ? "Clear selection"
                  : "Select all"}
              </button>
            </div>

            <div className="pathbar-shell">
              <div className="pathbar" role="navigation" aria-label="Archive path">
                <button className={`crumb-link ${currentPath ? "" : "crumb-link-active"}`} onClick={() => openFolder("")} disabled={!archive || busy}>
                  {archive?.archiveName ?? "Archive"}
                </button>
                {breadcrumbSegments.map((segment, index) => {
                  const path = breadcrumbSegments.slice(0, index + 1).join("/");
                  const isActive = path === currentPath;

                  return (
                    <span key={path} className="crumb-inline">
                      <span className="crumb-separator">/</span>
                      <button
                        className={`crumb-link ${isActive ? "crumb-link-active" : ""}`}
                        onClick={() => openFolder(path)}
                        disabled={!archive || busy}
                      >
                        {segment}
                      </button>
                    </span>
                  );
                })}
              </div>
            </div>

            <div className="explorer-layout">
              <aside className="tree-pane">
                <div className="tree-list">
                  <button
                    className={`tree-item ${currentPath ? "" : "tree-item-active"}`}
                    onClick={() => openFolder("")}
                    disabled={!archive || busy}
                  >
                    <span>{archive?.archiveName ?? "Root"}</span>
                  </button>
                  {folderTree.map((node) => (
                    <button
                      key={node.path}
                      className={`tree-item ${node.path === currentPath ? "tree-item-active" : ""}`}
                      style={{ paddingLeft: `${16 + node.depth * 18}px` }}
                      onClick={() => openFolder(node.path)}
                      disabled={!archive || busy}
                    >
                      <span>{node.name}</span>
                    </button>
                  ))}
                </div>
              </aside>

              <div className="table-wrap explorer-table-wrap">
                <table>
                  <thead>
                    <tr>
                      <th className="select-col">Pick</th>
                      <th><button className="header-sort" onClick={() => toggleSort("name")}>Name {sortMarker(sortState, "name")}</button></th>
                      <th><button className="header-sort" onClick={() => toggleSort("size")}>Size {sortMarker(sortState, "size")}</button></th>
                      <th><button className="header-sort" onClick={() => toggleSort("packedSize")}>Packed {sortMarker(sortState, "packedSize")}</button></th>
                      <th><button className="header-sort" onClick={() => toggleSort("ratio")}>Ratio {sortMarker(sortState, "ratio")}</button></th>
                      <th><button className="header-sort" onClick={() => toggleSort("modifiedAt")}>Modified {sortMarker(sortState, "modifiedAt")}</button></th>
                      <th><button className="header-sort" onClick={() => toggleSort("compression")}>Compression {sortMarker(sortState, "compression")}</button></th>
                    </tr>
                  </thead>
                  <tbody>
                    {explorerRows.length ? (
                      explorerRows.map((row) => {
                        const selected = row.entryNames.every((entry) => selectedEntries.includes(entry));
                        const isRenaming = renamingPath === row.path;

                        return (
                          <tr
                            key={row.key}
                            className={`${row.rowType === "Directory" ? "folder-row" : "file-row"} ${selected ? "row-selected" : ""}`}
                            onClick={() => toggleRow(row)}
                            onDoubleClick={() => {
                              void openExplorerRow(row);
                            }}
                            onContextMenu={(event) => showContextMenu(event, row)}
                          >
                            <td className="select-col">
                              <input
                                type="checkbox"
                                checked={selected}
                                onChange={() => toggleRow(row)}
                                onClick={(event) => event.stopPropagation()}
                              />
                            </td>
                            <td>
                              {isRenaming ? (
                                <div className="inline-rename" onClick={(event) => event.stopPropagation()}>
                                  <span className={`entry-icon ${row.rowType === "Directory" ? "entry-icon-folder" : "entry-icon-file"}`} aria-hidden="true" />
                                  <input
                                    autoFocus
                                    className="inline-rename-input"
                                    type="text"
                                    value={renameInput}
                                    onChange={(event) => setRenameInput(event.currentTarget.value)}
                                    onKeyDown={(event) => {
                                      if (event.key === "Enter") {
                                        void renameEntry(row.path);
                                      }
                                      if (event.key === "Escape") {
                                        stopInlineRename();
                                      }
                                    }}
                                    onBlur={() => {
                                      void renameEntry(row.path);
                                    }}
                                  />
                                </div>
                              ) : (
                                <button
                                  className={`entry-button ${row.rowType === "Directory" ? "entry-folder" : ""}`}
                                  onClick={(event) => event.stopPropagation()}
                                >
                                  <span className={`entry-icon ${row.rowType === "Directory" ? "entry-icon-folder" : "entry-icon-file"}`} aria-hidden="true" />
                                  <span>{row.name}</span>
                                </button>
                              )}
                            </td>
                            <td>{formatBytes(row.size)}</td>
                            <td>{formatBytes(row.packedSize)}</td>
                            <td>{row.ratio ?? "-"}</td>
                            <td>{formatModifiedAt(row.modifiedAt)}</td>
                            <td>{row.compression ?? "-"}</td>
                          </tr>
                        );
                      })
                    ) : (
                      <tr>
                        <td colSpan={7} className="empty-state">
                          {archive
                            ? "This folder is empty."
                            : "Open a `.rar` file to inspect and extract its contents."}
                        </td>
                      </tr>
                    )}
                  </tbody>
                </table>
              </div>
            </div>
          </div>
        </section>
      </section>

      <footer className="statusbar">
        <span>{archive ? `${explorerRows.length} item${explorerRows.length === 1 ? "" : "s"} in view` : "No archive open"}</span>
        <span>{selectedVisibleEntries.length} selected</span>
        <span>{selectedVisibleSize > 0 ? formatBytes(selectedVisibleSize) : "0 B"} selected size</span>
        <span>{status}</span>
        <span>{currentPath || "/"}</span>
      </footer>
    </main>
  );
}

function readRecentArchives() {
  const value = window.localStorage.getItem(RECENT_ARCHIVES_KEY);

  if (!value) {
    return [];
  }

  try {
    const parsed = JSON.parse(value);
    return Array.isArray(parsed) ? parsed.filter((entry): entry is string => typeof entry === "string") : [];
  } catch {
    return [];
  }
}

function splitArchivePath(path: string) {
  return path.split("/").filter(Boolean);
}

function buildExplorerRows(entries: ArchiveEntry[], currentPath: string) {
  const rows = new Map<string, ExplorerRow>();
  const prefix = currentPath ? `${currentPath}/` : "";

  for (const entry of entries) {
    const normalizedName = entry.name.replace(/\/+$/g, "").replace(/\\/g, "/");
    if (!normalizedName) {
      continue;
    }

    if (currentPath && normalizedName !== currentPath && !normalizedName.startsWith(prefix)) {
      continue;
    }

    const relativeName = currentPath
      ? normalizedName === currentPath
        ? ""
        : normalizedName.slice(prefix.length)
      : normalizedName;

    if (!relativeName) {
      continue;
    }

    const parts = splitArchivePath(relativeName);
    if (parts.length === 0) {
      continue;
    }

    const childName = parts[0];
    const childPath = currentPath ? `${currentPath}/${childName}` : childName;
    const rowType: ExplorerRow["rowType"] = parts.length > 1 || entry.entryType === "Directory"
      ? "Directory"
      : "File";
    const existing = rows.get(childPath);

    if (!existing) {
      rows.set(childPath, {
        key: childPath,
        name: childName,
        path: childPath,
        rowType,
        size: rowType === "File" ? entry.size : null,
        packedSize: rowType === "File" ? entry.packedSize : null,
        ratio: rowType === "File" ? entry.ratio : null,
        modifiedAt: entry.modifiedAt,
        compression: rowType === "File" ? entry.compression : null,
        entryNames: [entry.name],
      });
      continue;
    }

    existing.entryNames = Array.from(new Set([...existing.entryNames, entry.name]));

    if (rowType === "Directory") {
      existing.rowType = "Directory";
      existing.size = null;
      existing.packedSize = null;
      existing.ratio = null;
      existing.compression = null;
    } else {
      existing.size = entry.size;
      existing.packedSize = entry.packedSize;
      existing.ratio = entry.ratio;
      existing.modifiedAt = entry.modifiedAt;
      existing.compression = entry.compression;
    }
  }

  return Array.from(rows.values()).sort((left, right) => {
    if (left.rowType !== right.rowType) {
      return left.rowType === "Directory" ? -1 : 1;
    }

    return left.name.localeCompare(right.name);
  });
}

function buildFolderTree(entries: ArchiveEntry[]) {
  const folders = new Map<string, FolderTreeNode>();

  for (const entry of entries) {
    const normalizedName = entry.name.replace(/\/+$/g, "").replace(/\\/g, "/");
    const parts = splitArchivePath(normalizedName);

    if (parts.length === 0) {
      continue;
    }

    const folderParts = entry.entryType === "Directory" ? parts : parts.slice(0, -1);

    for (let index = 0; index < folderParts.length; index += 1) {
      const path = folderParts.slice(0, index + 1).join("/");

      if (!folders.has(path)) {
        folders.set(path, {
          path,
          name: folderParts[index],
          depth: index,
        });
      }
    }
  }

  return Array.from(folders.values()).sort((left, right) => left.path.localeCompare(right.path));
}

function sortExplorerRows(rows: ExplorerRow[], sortState: SortState) {
  const direction = sortState.direction === "asc" ? 1 : -1;

  return [...rows].sort((left, right) => {
    if (left.rowType !== right.rowType) {
      return left.rowType === "Directory" ? -1 : 1;
    }

    const leftValue = left[sortState.key];
    const rightValue = right[sortState.key];

    if (leftValue === rightValue) {
      return left.name.localeCompare(right.name);
    }

    if (leftValue === null || leftValue === undefined) {
      return 1;
    }

    if (rightValue === null || rightValue === undefined) {
      return -1;
    }

    if (typeof leftValue === "number" && typeof rightValue === "number") {
      return (leftValue - rightValue) * direction;
    }

    return String(leftValue).localeCompare(String(rightValue)) * direction;
  });
}

function sortMarker(sortState: SortState, key: SortKey) {
  if (sortState.key !== key) {
    return "";
  }

  return sortState.direction === "asc" ? "▲" : "▼";
}

function isNestedArchiveFile(path: string) {
  return /\.(rar|7z|zip|tar|tgz|gz)$/i.test(path);
}

function needsPassword(detail: string) {
  return detail.includes("password") || detail.includes("encrypted") || detail.includes("wrong password");
}

function readSettings(): AppSettings {
  const value = window.localStorage.getItem(SETTINGS_KEY);

  if (!value) {
    return DEFAULT_SETTINGS;
  }

  try {
    const parsed = JSON.parse(value);
    return {
      rarPath: typeof parsed.rarPath === "string" ? parsed.rarPath : "",
      unrarPath: typeof parsed.unrarPath === "string" ? parsed.unrarPath : "",
      defaultExtractPath:
        typeof parsed.defaultExtractPath === "string" ? parsed.defaultExtractPath : "",
    };
  } catch {
    return DEFAULT_SETTINGS;
  }
}

function backendOverrides(settings: AppSettings) {
  const rarPath = settings.rarPath.trim();
  const unrarPath = settings.unrarPath.trim();

  if (!rarPath && !unrarPath) {
    return null;
  }

  return {
    rarPath: rarPath || null,
    unrarPath: unrarPath || null,
  };
}

function basename(path: string) {
  const parts = path.split("/").filter(Boolean);
  return parts[parts.length - 1] ?? path;
}

function inferArchiveName(paths: string[]) {
  if (paths.length === 1) {
    const name = basename(paths[0]).replace(/\.[^/.]+$/, "");
    return name || "Archive";
  }

  return "DroppedItems";
}

function formatBytes(value: number | null) {
  if (value === null) {
    return "-";
  }

  if (value < 1024) {
    return `${value} B`;
  }

  const units = ["KB", "MB", "GB", "TB"];
  let amount = value / 1024;
  let index = 0;

  while (amount >= 1024 && index < units.length - 1) {
    amount /= 1024;
    index += 1;
  }

  return `${amount.toFixed(amount >= 10 ? 0 : 1)} ${units[index]}`;
}

function formatModifiedAt(value: string | null) {
  if (!value) {
    return "-";
  }

  return value.split(",")[0] ?? value;
}

export default App;
