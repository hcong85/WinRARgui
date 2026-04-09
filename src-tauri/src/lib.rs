use serde::Serialize;
use std::fs;
use std::fs::OpenOptions;
use std::path::Path;
use std::process::{Command, Output};
use std::thread;
use std::time::{SystemTime, UNIX_EPOCH};
use std::time::Duration;
use tauri::Emitter;

const DEFAULT_RAR_COMMANDS: &[&str] = &["rar"];

const DEFAULT_UNRAR_COMMANDS: &[&str] = &["unrar"];

const DEFAULT_BSDTAR_COMMANDS: &[&str] = &["bsdtar", "tar"];

const DEFAULT_7Z_COMMANDS: &[&str] = &["7zz", "7z"];
const DEFAULT_ZIPINFO_COMMANDS: &[&str] = &["zipinfo"];
const EMPTY_RAR_MARKER: &str = ".winrargui-empty";
const BUILD_LOG_MARKER: &str = "rar-shell-workaround-v2";

enum ArchiveKind {
    Rar,
    SevenZip,
    Zip,
    Tar,
    TarGz,
    Gz,
}

impl ArchiveKind {
    fn label(&self) -> &'static str {
        match self {
            ArchiveKind::Rar => "RAR",
            ArchiveKind::SevenZip => "7Z",
            ArchiveKind::Zip => "ZIP",
            ArchiveKind::Tar => "TAR",
            ArchiveKind::TarGz => "TAR.GZ",
            ArchiveKind::Gz => "GZ",
        }
    }

}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct BackendOverrides {
    rar_path: Option<String>,
    unrar_path: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct BackendInfo {
    rar_path: Option<String>,
    unrar_path: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ArchiveListing {
    archive_path: String,
    archive_name: String,
    format: Option<String>,
    backend_path: String,
    entries: Vec<ArchiveEntry>,
}

#[derive(Default, Serialize)]
#[serde(rename_all = "camelCase")]
struct ArchiveEntry {
    name: String,
    entry_type: String,
    size: Option<u64>,
    packed_size: Option<u64>,
    ratio: Option<String>,
    modified_at: Option<String>,
    attributes: Option<String>,
    crc32: Option<String>,
    host_os: Option<String>,
    compression: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ExtractionResult {
    destination: String,
    extracted_entries: usize,
    backend_path: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct CreateArchiveResult {
    archive_path: String,
    source_count: usize,
    backend_path: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ArchiveTestResult {
    archive_path: String,
    backend_path: String,
    status: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ArchiveEditResult {
    archive_path: String,
    affected_entries: usize,
    backend_path: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct NestedArchiveResult {
    extracted_path: String,
    temp_directory: String,
    backend_path: String,
}

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
struct ArchiveProgressPayload {
    phase: String,
    percent: f64,
    detail: Option<String>,
}

#[tauri::command]
fn get_debug_log_path() -> String {
    debug_log_path().to_string_lossy().to_string()
}

#[tauri::command]
fn get_backend_info(overrides: Option<BackendOverrides>) -> BackendInfo {
    BackendInfo {
        rar_path: resolve_tool(
            overrides.as_ref().and_then(|value| value.rar_path.as_deref()),
            DEFAULT_RAR_COMMANDS,
        ),
        unrar_path: resolve_tool(
            overrides.as_ref().and_then(|value| value.unrar_path.as_deref()),
            DEFAULT_UNRAR_COMMANDS,
        ),
    }
}

#[tauri::command]
fn list_archive(
    archive_path: String,
    password: Option<String>,
    overrides: Option<BackendOverrides>,
) -> Result<ArchiveListing, String> {
    match detect_archive_kind(&archive_path)? {
        ArchiveKind::Rar => {
            let unrar_path = require_binary(
                overrides
                    .as_ref()
                    .and_then(|value| value.unrar_path.as_deref()),
                DEFAULT_UNRAR_COMMANDS,
                "unrar",
            )?;
            let output = run_unrar(
                &unrar_path,
                "vt",
                &archive_path,
                password.as_deref(),
                &[],
                None,
            )?;

            Ok(parse_rar_listing(&archive_path, &unrar_path, &output.stdout))
        }
        ArchiveKind::SevenZip => {
            let seven_zip_path = require_command(DEFAULT_7Z_COMMANDS, "7zz")?;
            let output = run_7z_list(&seven_zip_path, &archive_path, password.as_deref())?;

            Ok(parse_7z_listing(
                &archive_path,
                &seven_zip_path,
                &output.stdout,
            ))
        }
        ArchiveKind::Zip => {
            let zipinfo_path = require_command(DEFAULT_ZIPINFO_COMMANDS, "zipinfo")?;
            let output = run_zipinfo_list(&zipinfo_path, &archive_path)?;

            Ok(parse_zipinfo_listing(
                &archive_path,
                &zipinfo_path,
                &output.stdout,
            ))
        }
        ArchiveKind::Tar => {
            let bsdtar_path = require_binary(None, DEFAULT_BSDTAR_COMMANDS, "bsdtar")?;
            let output = run_bsdtar_list(&bsdtar_path, &archive_path)?;

            Ok(parse_bsdtar_listing(
                &archive_path,
                &bsdtar_path,
                &output.stdout,
                ArchiveKind::Tar.label(),
                ArchiveKind::Tar,
                None,
            ))
        }
        ArchiveKind::TarGz | ArchiveKind::Gz => {
            let bsdtar_path = require_binary(None, DEFAULT_BSDTAR_COMMANDS, "bsdtar")?;
            let output = run_bsdtar_list(&bsdtar_path, &archive_path)?;
            let seven_zip_path = require_command(DEFAULT_7Z_COMMANDS, "7zz")?;
            let metrics_output = run_7z_list(&seven_zip_path, &archive_path, None)?;
            let metrics = parse_gzip_container_metrics(&metrics_output.stdout);
            let archive_kind = detect_archive_kind(&archive_path)?;

            Ok(parse_bsdtar_listing(
                &archive_path,
                &bsdtar_path,
                &output.stdout,
                archive_kind.label(),
                archive_kind,
                metrics,
            ))
        }
    }
}

#[tauri::command]
fn extract_archive(
    archive_path: String,
    destination: String,
    password: Option<String>,
    entries: Option<Vec<String>>,
    overrides: Option<BackendOverrides>,
) -> Result<ExtractionResult, String> {
    let selected_entries = entries.unwrap_or_default();

    match detect_archive_kind(&archive_path)? {
        ArchiveKind::Rar => {
            let unrar_path = require_binary(
                overrides
                    .as_ref()
                    .and_then(|value| value.unrar_path.as_deref()),
                DEFAULT_UNRAR_COMMANDS,
                "unrar",
            )?;

            run_unrar(
                &unrar_path,
                "x",
                &archive_path,
                password.as_deref(),
                &selected_entries,
                Some(&destination),
            )?;

            Ok(ExtractionResult {
                destination,
                extracted_entries: selected_entries.len(),
                backend_path: unrar_path,
            })
        }
        ArchiveKind::SevenZip => {
            let seven_zip_path = require_command(DEFAULT_7Z_COMMANDS, "7zz")?;
            run_7z_extract(
                &seven_zip_path,
                &archive_path,
                &destination,
                password.as_deref(),
                &selected_entries,
            )?;

            Ok(ExtractionResult {
                destination,
                extracted_entries: selected_entries.len(),
                backend_path: seven_zip_path,
            })
        }
        _ => {
            let bsdtar_path = require_binary(None, DEFAULT_BSDTAR_COMMANDS, "bsdtar")?;
            run_bsdtar_extract(&bsdtar_path, &archive_path, &destination, &selected_entries)?;

            Ok(ExtractionResult {
                destination,
                extracted_entries: selected_entries.len(),
                backend_path: bsdtar_path,
            })
        }
    }
}

#[tauri::command]
fn create_archive(
    source_paths: Vec<String>,
    archive_path: String,
    overrides: Option<BackendOverrides>,
) -> Result<CreateArchiveResult, String> {
    if source_paths.is_empty() {
        return Err("Select at least one file or folder to archive".to_string());
    }

    let working_directory = common_parent_directory(&source_paths)?;
    let relative_paths = source_paths
        .iter()
        .map(|source_path| relative_path_from(&working_directory, source_path))
        .collect::<Result<Vec<_>, _>>()?;

    match detect_archive_kind(&archive_path)? {
        ArchiveKind::Rar => {
            let rar_path = require_binary(
                overrides
                    .as_ref()
                    .and_then(|value| value.rar_path.as_deref()),
                DEFAULT_RAR_COMMANDS,
                "rar",
            )?;

            run_rar_create(
                &rar_path,
                &working_directory,
                &archive_path,
                &relative_paths,
            )?;

            Ok(CreateArchiveResult {
                archive_path,
                source_count: source_paths.len(),
                backend_path: rar_path,
            })
        }
        ArchiveKind::SevenZip => {
            let seven_zip_path = require_command(DEFAULT_7Z_COMMANDS, "7zz")?;
            run_7z_create(
                &seven_zip_path,
                &working_directory,
                &archive_path,
                &relative_paths,
            )?;

            Ok(CreateArchiveResult {
                archive_path,
                source_count: source_paths.len(),
                backend_path: seven_zip_path,
            })
        }
        _ => {
            let bsdtar_path = require_binary(None, DEFAULT_BSDTAR_COMMANDS, "bsdtar")?;
            run_bsdtar_create(
                &bsdtar_path,
                &working_directory,
                &archive_path,
                &relative_paths,
            )?;

            Ok(CreateArchiveResult {
                archive_path,
                source_count: source_paths.len(),
                backend_path: bsdtar_path,
            })
        }
    }
}

#[tauri::command]
fn create_empty_archive(
    archive_path: String,
    overrides: Option<BackendOverrides>,
) -> Result<CreateArchiveResult, String> {
    match detect_archive_kind(&archive_path)? {
        ArchiveKind::Rar => {
            let rar_path = require_binary(
                overrides
                    .as_ref()
                    .and_then(|value| value.rar_path.as_deref()),
                DEFAULT_RAR_COMMANDS,
                "rar",
            )?;
            run_rar_create_empty(&rar_path, &archive_path)?;

            Ok(CreateArchiveResult {
                archive_path,
                source_count: 0,
                backend_path: rar_path,
            })
        }
        ArchiveKind::SevenZip => {
            let seven_zip_path = require_command(DEFAULT_7Z_COMMANDS, "7zz")?;
            run_7z_create_empty(&seven_zip_path, &archive_path)?;

            Ok(CreateArchiveResult {
                archive_path,
                source_count: 0,
                backend_path: seven_zip_path,
            })
        }
        _ => {
            let bsdtar_path = require_binary(None, DEFAULT_BSDTAR_COMMANDS, "bsdtar")?;
            run_bsdtar_create_empty(&bsdtar_path, &archive_path)?;

            Ok(CreateArchiveResult {
                archive_path,
                source_count: 0,
                backend_path: bsdtar_path,
            })
        }
    }
}

#[tauri::command]
fn add_archive_entries(
    window: tauri::Window,
    archive_path: String,
    source_paths: Vec<String>,
    archive_prefix: Option<String>,
    password: Option<String>,
    overrides: Option<BackendOverrides>,
) -> Result<ArchiveEditResult, String> {
    if source_paths.is_empty() {
        return Err("Select at least one file or folder to add".to_string());
    }

    let archive_kind = detect_archive_kind(&archive_path)?;
    let working_directory = common_parent_directory(&source_paths)?;
    let relative_paths = source_paths
        .iter()
        .map(|source_path| relative_path_from(&working_directory, source_path))
        .collect::<Result<Vec<_>, _>>()?;
    let total_bytes = total_size_for_paths(&source_paths)?;

    emit_archive_progress(&window, "prepare", 2.0, Some("Preparing files"));

    match archive_kind {
        ArchiveKind::Rar => {
            let rar_path = require_binary(
                overrides
                    .as_ref()
                    .and_then(|value| value.rar_path.as_deref()),
                DEFAULT_RAR_COMMANDS,
                "rar",
            )?;
            let unrar_path = require_binary(
                overrides
                    .as_ref()
                    .and_then(|value| value.unrar_path.as_deref()),
                DEFAULT_UNRAR_COMMANDS,
                "unrar",
            )?;

            run_rar_add(
                &window,
                &rar_path,
                &working_directory,
                &archive_path,
                password.as_deref(),
                &relative_paths,
                archive_prefix.as_deref(),
                total_bytes,
            )?;

            if rar_archive_contains_marker(&unrar_path, &archive_path)? {
                let _ = run_rar_archive_command(
                    &rar_path,
                    "d",
                    &archive_path,
                    password.as_deref(),
                    &[EMPTY_RAR_MARKER.to_string()],
                );
            }

            Ok(ArchiveEditResult {
                archive_path,
                affected_entries: source_paths.len(),
                backend_path: rar_path,
            })
        }
        ArchiveKind::SevenZip => {
            let seven_zip_path = require_command(DEFAULT_7Z_COMMANDS, "7zz")?;
            run_7z_add(
                &window,
                &seven_zip_path,
                &working_directory,
                &archive_path,
                password.as_deref(),
                &relative_paths,
                archive_prefix.as_deref(),
                total_bytes,
            )?;

            Ok(ArchiveEditResult {
                archive_path,
                affected_entries: source_paths.len(),
                backend_path: seven_zip_path,
            })
        }
        ArchiveKind::Zip | ArchiveKind::Tar | ArchiveKind::TarGz | ArchiveKind::Gz => {
            let bsdtar_path = require_binary(None, DEFAULT_BSDTAR_COMMANDS, "bsdtar")?;
            run_bsdtar_add(
                &window,
                &bsdtar_path,
                &archive_path,
                &working_directory,
                &relative_paths,
                archive_prefix.as_deref(),
                total_bytes,
            )?;

            Ok(ArchiveEditResult {
                archive_path,
                affected_entries: source_paths.len(),
                backend_path: bsdtar_path,
            })
        }
    }
}

#[tauri::command]
fn test_archive(
    archive_path: String,
    password: Option<String>,
    overrides: Option<BackendOverrides>,
) -> Result<ArchiveTestResult, String> {
    match detect_archive_kind(&archive_path)? {
        ArchiveKind::Rar => {
            let unrar_path = require_binary(
                overrides
                    .as_ref()
                    .and_then(|value| value.unrar_path.as_deref()),
                DEFAULT_UNRAR_COMMANDS,
                "unrar",
            )?;

            run_unrar(
                &unrar_path,
                "t",
                &archive_path,
                password.as_deref(),
                &[],
                None,
            )?;

            Ok(ArchiveTestResult {
                archive_path,
                backend_path: unrar_path,
                status: "ok".to_string(),
            })
        }
        ArchiveKind::SevenZip => {
            let seven_zip_path = require_command(DEFAULT_7Z_COMMANDS, "7zz")?;
            run_7z_test(&seven_zip_path, &archive_path, password.as_deref())?;

            Ok(ArchiveTestResult {
                archive_path,
                backend_path: seven_zip_path,
                status: "ok".to_string(),
            })
        }
        _ => {
            let bsdtar_path = require_binary(None, DEFAULT_BSDTAR_COMMANDS, "bsdtar")?;
            run_bsdtar_list(&bsdtar_path, &archive_path)?;

            Ok(ArchiveTestResult {
                archive_path,
                backend_path: bsdtar_path,
                status: "ok".to_string(),
            })
        }
    }
}

#[tauri::command]
fn delete_archive_entries(
    archive_path: String,
    entries: Vec<String>,
    password: Option<String>,
    overrides: Option<BackendOverrides>,
) -> Result<ArchiveEditResult, String> {
    if entries.is_empty() {
        return Err("Select at least one entry to delete".to_string());
    }

    match detect_archive_kind(&archive_path)? {
        ArchiveKind::Rar => {
            let rar_path = require_binary(
                overrides
                    .as_ref()
                    .and_then(|value| value.rar_path.as_deref()),
                DEFAULT_RAR_COMMANDS,
                "rar",
            )?;
            let unrar_path = require_binary(
                overrides
                    .as_ref()
                    .and_then(|value| value.unrar_path.as_deref()),
                DEFAULT_UNRAR_COMMANDS,
                "unrar",
            )?;

            let result = run_rar_archive_command_on_copy(
                &rar_path,
                "d",
                &archive_path,
                password.as_deref(),
                &entries,
            );

            if let Err(error) = result {
                append_debug_log(&format!("rar delete command returned error: {}", error));
                if !rar_archive_contains_any(&unrar_path, &archive_path, &entries)? {
                    return Ok(ArchiveEditResult {
                        archive_path,
                        affected_entries: entries.len(),
                        backend_path: rar_path,
                    });
                }

                return Err(error);
            }

            Ok(ArchiveEditResult {
                archive_path,
                affected_entries: entries.len(),
                backend_path: rar_path,
            })
        }
        ArchiveKind::SevenZip => {
            let seven_zip_path = require_command(DEFAULT_7Z_COMMANDS, "7zz")?;
            run_7z_archive_command(
                &seven_zip_path,
                "d",
                &archive_path,
                password.as_deref(),
                &entries,
            )?;

            Ok(ArchiveEditResult {
                archive_path,
                affected_entries: entries.len(),
                backend_path: seven_zip_path,
            })
        }
        ArchiveKind::Zip | ArchiveKind::Tar | ArchiveKind::TarGz | ArchiveKind::Gz => {
            let bsdtar_path = require_binary(None, DEFAULT_BSDTAR_COMMANDS, "bsdtar")?;
            run_bsdtar_delete(&bsdtar_path, &archive_path, &entries)?;

            Ok(ArchiveEditResult {
                archive_path,
                affected_entries: entries.len(),
                backend_path: bsdtar_path,
            })
        }
    }
}

#[tauri::command]
fn rename_archive_entry(
    archive_path: String,
    from_path: String,
    to_path: String,
    is_directory: Option<bool>,
    password: Option<String>,
    overrides: Option<BackendOverrides>,
) -> Result<ArchiveEditResult, String> {
    if from_path.trim().is_empty() || to_path.trim().is_empty() {
        return Err("Both source and destination names are required".to_string());
    }

    if is_directory.unwrap_or(false) {
        let backend_path = run_archive_rebuild_rename(
            &archive_path,
            &from_path,
            &to_path,
            password.as_deref(),
            overrides.as_ref(),
        )?;

        return Ok(ArchiveEditResult {
            archive_path,
            affected_entries: 1,
            backend_path,
        });
    }

    match detect_archive_kind(&archive_path)? {
        ArchiveKind::Rar => {
            let rar_path = require_binary(
                overrides
                    .as_ref()
                    .and_then(|value| value.rar_path.as_deref()),
                DEFAULT_RAR_COMMANDS,
                "rar",
            )?;

            run_rar_archive_command_on_copy(
                &rar_path,
                "rn",
                &archive_path,
                password.as_deref(),
                &[from_path, to_path],
            )?;

            Ok(ArchiveEditResult {
                archive_path,
                affected_entries: 1,
                backend_path: rar_path,
            })
        }
        ArchiveKind::SevenZip => {
            let seven_zip_path = require_command(DEFAULT_7Z_COMMANDS, "7zz")?;
            run_7z_archive_command(
                &seven_zip_path,
                "rn",
                &archive_path,
                password.as_deref(),
                &[from_path, to_path],
            )?;

            Ok(ArchiveEditResult {
                archive_path,
                affected_entries: 1,
                backend_path: seven_zip_path,
            })
        }
        ArchiveKind::Zip | ArchiveKind::Tar | ArchiveKind::TarGz | ArchiveKind::Gz => {
            let bsdtar_path = require_binary(None, DEFAULT_BSDTAR_COMMANDS, "bsdtar")?;
            run_bsdtar_rename(&bsdtar_path, &archive_path, &from_path, &to_path)?;

            Ok(ArchiveEditResult {
                archive_path,
                affected_entries: 1,
                backend_path: bsdtar_path,
            })
        }
    }
}

#[tauri::command]
fn extract_archive_entry_to_temp(
    archive_path: String,
    entry_path: String,
    password: Option<String>,
    overrides: Option<BackendOverrides>,
) -> Result<NestedArchiveResult, String> {
    let temp_directory = build_temp_directory()?;
    fs::create_dir_all(&temp_directory)
        .map_err(|error| format!("Failed to create temp directory: {}", error))?;

    let temp_directory_string = temp_directory
        .to_str()
        .ok_or_else(|| "Temp directory path is not valid UTF-8".to_string())?
        .to_string();

    let backend_path = match detect_archive_kind(&archive_path)? {
        ArchiveKind::Rar => {
            let unrar_path = require_binary(
                overrides
                    .as_ref()
                    .and_then(|value| value.unrar_path.as_deref()),
                DEFAULT_UNRAR_COMMANDS,
                "unrar",
            )?;

            run_unrar(
                &unrar_path,
                "x",
                &archive_path,
                password.as_deref(),
                std::slice::from_ref(&entry_path),
                Some(&temp_directory_string),
            )?;

            unrar_path
        }
        ArchiveKind::SevenZip => {
            let seven_zip_path = require_command(DEFAULT_7Z_COMMANDS, "7zz")?;
            run_7z_extract(
                &seven_zip_path,
                &archive_path,
                &temp_directory_string,
                password.as_deref(),
                std::slice::from_ref(&entry_path),
            )?;

            seven_zip_path
        }
        _ => {
            let bsdtar_path = require_binary(None, DEFAULT_BSDTAR_COMMANDS, "bsdtar")?;
            run_bsdtar_extract(
                &bsdtar_path,
                &archive_path,
                &temp_directory_string,
                std::slice::from_ref(&entry_path),
            )?;

            bsdtar_path
        }
    };

    let extracted_path = temp_directory.join(&entry_path);
    if !extracted_path.exists() {
        return Err(format!("Extracted nested archive was not found at {}", extracted_path.display()));
    }

    Ok(NestedArchiveResult {
        extracted_path: extracted_path.to_string_lossy().to_string(),
        temp_directory: temp_directory.to_string_lossy().to_string(),
        backend_path,
    })
}

fn resolve_tool(preferred: Option<&str>, commands: &[&str]) -> Option<String> {
    if let Some(path) = preferred.filter(|value| !value.trim().is_empty()) {
        if Path::new(path).exists() {
            return Some(path.to_string());
        }
    }

    commands.iter().find_map(|command| resolve_command(command))
}

fn require_binary(
    preferred: Option<&str>,
    commands: &[&str],
    label: &str,
) -> Result<String, String> {
    resolve_tool(preferred, commands).ok_or_else(|| {
        format!("Could not find {}. Tried commands: {}", label, commands.join(", "))
    })
}

fn require_command(commands: &[&str], label: &str) -> Result<String, String> {
    commands
        .iter()
        .find_map(|command| resolve_command(command))
        .ok_or_else(|| format!("Could not find {} in PATH. Tried: {}", label, commands.join(", ")))
}

fn resolve_command(command: &str) -> Option<String> {
    resolve_command_with_login_shell(command).or_else(|| resolve_command_with_which(command))
}

fn resolve_command_with_login_shell(command: &str) -> Option<String> {
    Command::new("zsh")
        .args(["-lic", &format!("command -v {}", shell_escape(command))])
        .output()
        .ok()
        .filter(|output| output.status.success())
        .and_then(|output| {
            let resolved = String::from_utf8_lossy(&output.stdout).trim().to_string();
            if resolved.is_empty() {
                None
            } else {
                Some(resolved)
            }
        })
}

fn resolve_command_with_which(command: &str) -> Option<String> {
    Command::new("which")
        .arg(command)
        .output()
        .ok()
        .filter(|output| output.status.success())
        .and_then(|output| {
            let resolved = String::from_utf8_lossy(&output.stdout).trim().to_string();
            if resolved.is_empty() {
                None
            } else {
                Some(resolved)
            }
        })
}

fn shell_escape(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}

fn run_unrar(
    unrar_path: &str,
    command: &str,
    archive_path: &str,
    password: Option<&str>,
    entries: &[String],
    destination: Option<&str>,
) -> Result<Output, String> {
    let mut args = vec![command.to_string(), "-cfg-".to_string(), "-y".to_string()];

    if command == "x" {
        args.push("-idq".to_string());
        args.push("-o+".to_string());
    } else {
        args.push("-c-".to_string());
    }

    args.push(match password {
        Some(value) if !value.is_empty() => format!("-p{}", value),
        _ => "-p-".to_string(),
    });
    args.push(archive_path.to_string());
    args.extend(entries.iter().cloned());

    if let Some(path) = destination {
        args.push(path.to_string());
    }

    let output = Command::new(unrar_path)
        .args(&args)
        .output()
        .map_err(|error| format!("Failed to run {}: {}", unrar_path, error))?;

    if output.status.success() {
        return Ok(output);
    }

    let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
    let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
    let details = [stdout, stderr]
        .into_iter()
        .filter(|value| !value.is_empty())
        .collect::<Vec<_>>()
        .join("\n");

    Err(if details.is_empty() {
        format!("{} exited with status {}", unrar_path, output.status)
    } else {
        details
    })
}

fn run_bsdtar_list(bsdtar_path: &str, archive_path: &str) -> Result<Output, String> {
    let output = Command::new(bsdtar_path)
        .env("LC_ALL", "C")
        .args(["-tvf", archive_path])
        .output()
        .map_err(|error| format!("Failed to run {}: {}", bsdtar_path, error))?;

    if output.status.success() {
        return Ok(output);
    }

    let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
    let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
    let details = [stdout, stderr]
        .into_iter()
        .filter(|value| !value.is_empty())
        .collect::<Vec<_>>()
        .join("\n");

    Err(if details.is_empty() {
        format!("{} exited with status {}", bsdtar_path, output.status)
    } else {
        details
    })
}

fn run_zipinfo_list(zipinfo_path: &str, archive_path: &str) -> Result<Output, String> {
    let output = Command::new(zipinfo_path)
        .args(["-l", archive_path])
        .output()
        .map_err(|error| format!("Failed to run {}: {}", zipinfo_path, error))?;

    if output.status.success() {
        return Ok(output);
    }

    let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
    let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
    let details = [stdout, stderr]
        .into_iter()
        .filter(|value| !value.is_empty())
        .collect::<Vec<_>>()
        .join("\n");

    Err(if details.is_empty() {
        format!("{} exited with status {}", zipinfo_path, output.status)
    } else {
        details
    })
}

fn run_7z_list(
    seven_zip_path: &str,
    archive_path: &str,
    password: Option<&str>,
) -> Result<Output, String> {
    let mut args = vec![
        "l".to_string(),
        "-slt".to_string(),
        archive_path.to_string(),
    ];

    if let Some(value) = password.filter(|value| !value.is_empty()) {
        args.push(format!("-p{}", value));
    }

    let output = Command::new(seven_zip_path)
        .args(&args)
        .output()
        .map_err(|error| format!("Failed to run {}: {}", seven_zip_path, error))?;

    if output.status.success() {
        return Ok(output);
    }

    let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
    let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
    let details = [stdout, stderr]
        .into_iter()
        .filter(|value| !value.is_empty())
        .collect::<Vec<_>>()
        .join("\n");

    Err(if details.is_empty() {
        format!("{} exited with status {}", seven_zip_path, output.status)
    } else {
        details
    })
}

fn run_bsdtar_extract(
    bsdtar_path: &str,
    archive_path: &str,
    destination: &str,
    entries: &[String],
) -> Result<(), String> {
    let mut args = vec![
        "-xf".to_string(),
        archive_path.to_string(),
        "-C".to_string(),
        destination.to_string(),
    ];
    args.extend(entries.iter().cloned());

    let output = Command::new(bsdtar_path)
        .args(&args)
        .output()
        .map_err(|error| format!("Failed to run {}: {}", bsdtar_path, error))?;

    if output.status.success() {
        return Ok(());
    }

    let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
    let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
    let details = [stdout, stderr]
        .into_iter()
        .filter(|value| !value.is_empty())
        .collect::<Vec<_>>()
        .join("\n");

    Err(if details.is_empty() {
        format!("{} exited with status {}", bsdtar_path, output.status)
    } else {
        details
    })
}

fn run_7z_extract(
    seven_zip_path: &str,
    archive_path: &str,
    destination: &str,
    password: Option<&str>,
    entries: &[String],
) -> Result<(), String> {
    let mut args = vec![
        "x".to_string(),
        archive_path.to_string(),
        "-y".to_string(),
        format!("-o{}", destination),
    ];

    if let Some(value) = password.filter(|value| !value.is_empty()) {
        args.push(format!("-p{}", value));
    }
    args.extend(entries.iter().cloned());

    let output = Command::new(seven_zip_path)
        .args(&args)
        .output()
        .map_err(|error| format!("Failed to run {}: {}", seven_zip_path, error))?;

    if output.status.success() {
        return Ok(());
    }

    let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
    let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
    let details = [stdout, stderr]
        .into_iter()
        .filter(|value| !value.is_empty())
        .collect::<Vec<_>>()
        .join("\n");

    Err(if details.is_empty() {
        format!("{} exited with status {}", seven_zip_path, output.status)
    } else {
        details
    })
}

fn run_bsdtar_create(
    bsdtar_path: &str,
    working_directory: &Path,
    archive_path: &str,
    relative_paths: &[String],
) -> Result<(), String> {
    let output = Command::new(bsdtar_path)
        .current_dir(working_directory)
        .args(["-acf", archive_path])
        .args(relative_paths)
        .output()
        .map_err(|error| format!("Failed to run {}: {}", bsdtar_path, error))?;

    if output.status.success() {
        return Ok(());
    }

    let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
    let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
    let details = [stdout, stderr]
        .into_iter()
        .filter(|value| !value.is_empty())
        .collect::<Vec<_>>()
        .join("\n");

    Err(if details.is_empty() {
        format!("{} exited with status {}", bsdtar_path, output.status)
    } else {
        details
    })
}

fn run_bsdtar_create_empty(bsdtar_path: &str, archive_path: &str) -> Result<(), String> {
    let output = Command::new(bsdtar_path)
        .env("LC_ALL", "C")
        .args(["-acf", archive_path, "-T", "/dev/null"])
        .output()
        .map_err(|error| format!("Failed to run {}: {}", bsdtar_path, error))?;

    if output.status.success() {
        return Ok(());
    }

    let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
    let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
    let details = [stdout, stderr]
        .into_iter()
        .filter(|value| !value.is_empty())
        .collect::<Vec<_>>()
        .join("\n");

    Err(if details.is_empty() {
        format!("{} exited with status {}", bsdtar_path, output.status)
    } else {
        details
    })
}

fn run_bsdtar_add(
    window: &tauri::Window,
    bsdtar_path: &str,
    archive_path: &str,
    working_directory: &Path,
    relative_paths: &[String],
    archive_prefix: Option<&str>,
    total_bytes: u64,
) -> Result<(), String> {
    let staging_root = build_temp_directory()?;
    fs::create_dir_all(&staging_root)
        .map_err(|error| format!("Failed to create temp directory: {}", error))?;

    let staging_root_string = staging_root
        .to_str()
        .ok_or_else(|| "Temp directory path is not valid UTF-8".to_string())?
        .to_string();

    if Path::new(archive_path).exists() {
        emit_archive_progress(window, "extract", 10.0, Some("Preparing existing archive"));
        run_bsdtar_extract(bsdtar_path, archive_path, &staging_root_string, &[])?;
    }

    let target_root = archive_prefix
        .filter(|value| !value.trim().is_empty())
        .map(|prefix| staging_root.join(prefix))
        .unwrap_or_else(|| staging_root.clone());
    fs::create_dir_all(&target_root)
        .map_err(|error| format!("Failed to create target directory: {}", error))?;

    let mut copied_bytes = 0;
    for relative_path in relative_paths {
        let source_path = working_directory.join(relative_path);
        let destination_path = target_root.join(relative_path);
        copy_path_recursive_with_progress(
            window,
            &source_path,
            &destination_path,
            &mut copied_bytes,
            total_bytes,
            15.0,
            80.0,
        )?;
    }

    let archive_parent = Path::new(archive_path)
        .parent()
        .ok_or_else(|| format!("Could not determine parent directory for {}", archive_path))?;
    fs::create_dir_all(archive_parent)
        .map_err(|error| format!("Failed to create {}: {}", archive_parent.display(), error))?;

    let top_level_entries = collect_top_level_entries(&staging_root)?;
    emit_archive_progress(window, "archive", 90.0, Some("Rebuilding archive"));
    run_bsdtar_create(bsdtar_path, &staging_root, archive_path, &top_level_entries)
}

fn run_7z_create(
    seven_zip_path: &str,
    working_directory: &Path,
    archive_path: &str,
    relative_paths: &[String],
) -> Result<(), String> {
    let output = Command::new(seven_zip_path)
        .current_dir(working_directory)
        .args(["a", archive_path])
        .args(relative_paths)
        .output()
        .map_err(|error| format!("Failed to run {}: {}", seven_zip_path, error))?;

    if output.status.success() {
        return Ok(());
    }

    let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
    let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
    let details = [stdout, stderr]
        .into_iter()
        .filter(|value| !value.is_empty())
        .collect::<Vec<_>>()
        .join("\n");

    Err(if details.is_empty() {
        format!("{} exited with status {}", seven_zip_path, output.status)
    } else {
        details
    })
}

fn run_7z_create_empty(seven_zip_path: &str, archive_path: &str) -> Result<(), String> {
    let temp_directory = build_temp_directory()?;
    let placeholder_directory = temp_directory.join("emptydir");
    fs::create_dir_all(&placeholder_directory)
        .map_err(|error| format!("Failed to create temp directory: {}", error))?;

    let create_output = Command::new(seven_zip_path)
        .current_dir(&temp_directory)
        .args(["a", archive_path, "emptydir"])
        .output()
        .map_err(|error| format!("Failed to run {}: {}", seven_zip_path, error))?;

    if !create_output.status.success() {
        let stdout = String::from_utf8_lossy(&create_output.stdout).trim().to_string();
        let stderr = String::from_utf8_lossy(&create_output.stderr).trim().to_string();
        let details = [stdout, stderr]
            .into_iter()
            .filter(|value| !value.is_empty())
            .collect::<Vec<_>>()
            .join("\n");
        return Err(if details.is_empty() {
            format!("{} exited with status {}", seven_zip_path, create_output.status)
        } else {
            details
        });
    }

    let delete_output = Command::new(seven_zip_path)
        .args(["d", archive_path, "emptydir"])
        .output()
        .map_err(|error| format!("Failed to run {}: {}", seven_zip_path, error))?;

    if delete_output.status.success() {
        return Ok(());
    }

    let stdout = String::from_utf8_lossy(&delete_output.stdout).trim().to_string();
    let stderr = String::from_utf8_lossy(&delete_output.stderr).trim().to_string();
    let details = [stdout, stderr]
        .into_iter()
        .filter(|value| !value.is_empty())
        .collect::<Vec<_>>()
        .join("\n");

    Err(if details.is_empty() {
        format!("{} exited with status {}", seven_zip_path, delete_output.status)
    } else {
        details
    })
}

fn run_rar_create_empty(rar_path: &str, archive_path: &str) -> Result<(), String> {
    let temp_directory = build_temp_directory()?;
    fs::create_dir_all(&temp_directory)
        .map_err(|error| format!("Failed to create temp directory: {}", error))?;
    let marker_path = temp_directory.join(EMPTY_RAR_MARKER);
    fs::write(&marker_path, []).map_err(|error| format!("Failed to create temp marker file: {}", error))?;

    let output = Command::new(rar_path)
        .current_dir(&temp_directory)
        .args(["a", "-cfg-", "-y", archive_path, EMPTY_RAR_MARKER])
        .output()
        .map_err(|error| format!("Failed to run {}: {}", rar_path, error))?;

    if output.status.success() {
        return Ok(());
    }

    let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
    let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
    let details = [stdout, stderr]
        .into_iter()
        .filter(|value| !value.is_empty())
        .collect::<Vec<_>>()
        .join("\n");

    Err(if details.is_empty() {
        format!("{} exited with status {}", rar_path, output.status)
    } else {
        details
    })
}

fn run_7z_add(
    window: &tauri::Window,
    seven_zip_path: &str,
    working_directory: &Path,
    archive_path: &str,
    password: Option<&str>,
    relative_paths: &[String],
    archive_prefix: Option<&str>,
    total_bytes: u64,
) -> Result<(), String> {
    let staging_root = build_temp_directory()?;
    fs::create_dir_all(&staging_root)
        .map_err(|error| format!("Failed to create temp directory: {}", error))?;

    let target_root = archive_prefix
        .filter(|value| !value.trim().is_empty())
        .map(|prefix| staging_root.join(prefix))
        .unwrap_or_else(|| staging_root.clone());
    fs::create_dir_all(&target_root)
        .map_err(|error| format!("Failed to create target directory: {}", error))?;

    let mut copied_bytes = 0;
    for relative_path in relative_paths {
        let source_path = working_directory.join(relative_path);
        let destination_path = target_root.join(relative_path);
        copy_path_recursive_with_progress(
            window,
            &source_path,
            &destination_path,
            &mut copied_bytes,
            total_bytes,
            10.0,
            75.0,
        )?;
    }

    let mut args = vec!["a".to_string(), archive_path.to_string()];
    if let Some(value) = password.filter(|value| !value.is_empty()) {
        args.push(format!("-p{}", value));
    }
    if let Some(prefix) = archive_prefix.filter(|value| !value.trim().is_empty()) {
        args.push(prefix.trim_matches('/').to_string());
    } else {
        args.extend(relative_paths.iter().cloned());
    }

    emit_archive_progress(window, "archive", 88.0, Some("Updating 7Z archive"));

    let output = Command::new(seven_zip_path)
        .current_dir(&staging_root)
        .args(&args)
        .output()
        .map_err(|error| format!("Failed to run {}: {}", seven_zip_path, error))?;

    if output.status.success() {
        return Ok(());
    }

    let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
    let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
    let details = [stdout, stderr]
        .into_iter()
        .filter(|value| !value.is_empty())
        .collect::<Vec<_>>()
        .join("\n");

    Err(if details.is_empty() {
        format!("{} exited with status {}", seven_zip_path, output.status)
    } else {
        details
    })
}

fn copy_path_recursive_with_progress(
    window: &tauri::Window,
    source: &Path,
    destination: &Path,
    copied_bytes: &mut u64,
    total_bytes: u64,
    start_percent: f64,
    end_percent: f64,
) -> Result<(), String> {
    let metadata = fs::metadata(source)
        .map_err(|error| format!("Failed to read {}: {}", source.display(), error))?;

    if metadata.is_dir() {
        fs::create_dir_all(destination)
            .map_err(|error| format!("Failed to create {}: {}", destination.display(), error))?;

        for entry in fs::read_dir(source)
            .map_err(|error| format!("Failed to read {}: {}", source.display(), error))?
        {
            let entry = entry.map_err(|error| format!("Failed to read directory entry: {}", error))?;
            let child_source = entry.path();
            let child_destination = destination.join(entry.file_name());
            copy_path_recursive_with_progress(
                window,
                &child_source,
                &child_destination,
                copied_bytes,
                total_bytes,
                start_percent,
                end_percent,
            )?;
        }

        return Ok(());
    }

    if let Some(parent) = destination.parent() {
        fs::create_dir_all(parent)
            .map_err(|error| format!("Failed to create {}: {}", parent.display(), error))?;
    }

    fs::copy(source, destination).map_err(|error| {
        format!(
            "Failed to copy {} to {}: {}",
            source.display(),
            destination.display(),
            error
        )
    })?;

    *copied_bytes += metadata.len();
    let percent = if total_bytes == 0 {
        end_percent
    } else {
        start_percent + (*copied_bytes as f64 / total_bytes as f64) * (end_percent - start_percent)
    };
    emit_archive_progress(window, "copy", percent, Some("Copying files"));

    Ok(())
}

fn collect_top_level_entries(directory: &Path) -> Result<Vec<String>, String> {
    let mut entries = fs::read_dir(directory)
        .map_err(|error| format!("Failed to read {}: {}", directory.display(), error))?
        .map(|entry| {
            entry
                .map_err(|error| format!("Failed to read directory entry: {}", error))
                .map(|value| value.file_name().to_string_lossy().to_string())
        })
        .collect::<Result<Vec<_>, _>>()?;

    entries.sort();
    Ok(entries)
}

fn remove_path_if_exists(path: &Path) -> Result<(), String> {
    if !path.exists() {
        return Ok(());
    }

    if path.is_dir() {
        fs::remove_dir_all(path)
            .map_err(|error| format!("Failed to remove {}: {}", path.display(), error))?;
    } else {
        fs::remove_file(path)
            .map_err(|error| format!("Failed to remove {}: {}", path.display(), error))?;
    }

    Ok(())
}

fn total_size_for_paths(paths: &[String]) -> Result<u64, String> {
    let mut total = 0;
    for path in paths {
        total += total_size_for_path(Path::new(path))?;
    }
    Ok(total)
}

fn total_size_for_path(path: &Path) -> Result<u64, String> {
    let metadata = fs::metadata(path)
        .map_err(|error| format!("Failed to read {}: {}", path.display(), error))?;

    if metadata.is_file() {
        return Ok(metadata.len());
    }

    let mut total = 0;
    for entry in fs::read_dir(path)
        .map_err(|error| format!("Failed to read {}: {}", path.display(), error))?
    {
        let entry = entry.map_err(|error| format!("Failed to read directory entry: {}", error))?;
        total += total_size_for_path(&entry.path())?;
    }

    Ok(total)
}

fn emit_archive_progress(
    window: &tauri::Window,
    phase: &str,
    percent: f64,
    detail: Option<&str>,
) {
    let _ = window.emit(
        "archive-progress",
        ArchiveProgressPayload {
            phase: phase.to_string(),
            percent: percent.clamp(0.0, 100.0),
            detail: detail.map(|value| value.to_string()),
        },
    );
}

fn debug_log_path() -> std::path::PathBuf {
    std::env::temp_dir().join("winrargui-debug.log")
}

fn append_debug_log(message: &str) {
    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or_default();

    if let Ok(mut file) = OpenOptions::new()
        .create(true)
        .append(true)
        .open(debug_log_path())
    {
        use std::io::Write;
        let _ = writeln!(
            file,
            "[{}] version={} marker={} {}",
            timestamp,
            env!("CARGO_PKG_VERSION"),
            BUILD_LOG_MARKER,
            message
        );
    }
}

fn run_bsdtar_delete(bsdtar_path: &str, archive_path: &str, entries: &[String]) -> Result<(), String> {
    let staging_root = build_temp_directory()?;
    fs::create_dir_all(&staging_root)
        .map_err(|error| format!("Failed to create temp directory: {}", error))?;

    let staging_root_string = staging_root
        .to_str()
        .ok_or_else(|| "Temp directory path is not valid UTF-8".to_string())?
        .to_string();

    if Path::new(archive_path).exists() {
        run_bsdtar_extract(bsdtar_path, archive_path, &staging_root_string, &[])?;
    }

    for entry in entries {
        remove_path_if_exists(&staging_root.join(entry))?;
    }

    let top_level_entries = collect_top_level_entries(&staging_root)?;
    if top_level_entries.is_empty() {
        return run_bsdtar_create_empty(bsdtar_path, archive_path);
    }

    run_bsdtar_create(bsdtar_path, &staging_root, archive_path, &top_level_entries)
}

fn run_bsdtar_rename(
    bsdtar_path: &str,
    archive_path: &str,
    from_path: &str,
    to_path: &str,
) -> Result<(), String> {
    let staging_root = build_temp_directory()?;
    fs::create_dir_all(&staging_root)
        .map_err(|error| format!("Failed to create temp directory: {}", error))?;

    let staging_root_string = staging_root
        .to_str()
        .ok_or_else(|| "Temp directory path is not valid UTF-8".to_string())?
        .to_string();

    if Path::new(archive_path).exists() {
        run_bsdtar_extract(bsdtar_path, archive_path, &staging_root_string, &[])?;
    }

    let source_path = staging_root.join(from_path);
    let destination_path = staging_root.join(to_path);
    if !source_path.exists() {
        return Err(format!("Archive entry {} was not found", from_path));
    }

    if let Some(parent) = destination_path.parent() {
        fs::create_dir_all(parent)
            .map_err(|error| format!("Failed to create {}: {}", parent.display(), error))?;
    }

    fs::rename(&source_path, &destination_path).map_err(|error| {
        format!(
            "Failed to rename {} to {}: {}",
            source_path.display(),
            destination_path.display(),
            error
        )
    })?;

    let top_level_entries = collect_top_level_entries(&staging_root)?;
    run_bsdtar_create(bsdtar_path, &staging_root, archive_path, &top_level_entries)
}

fn run_archive_rebuild_rename(
    archive_path: &str,
    from_path: &str,
    to_path: &str,
    password: Option<&str>,
    overrides: Option<&BackendOverrides>,
) -> Result<String, String> {
    let archive_kind = detect_archive_kind(archive_path)?;
    let staging_root = build_temp_directory()?;
    fs::create_dir_all(&staging_root)
        .map_err(|error| format!("Failed to create temp directory: {}", error))?;

    let staging_root_string = staging_root
        .to_str()
        .ok_or_else(|| "Temp directory path is not valid UTF-8".to_string())?
        .to_string();

    match archive_kind {
        ArchiveKind::Rar => {
            let unrar_path = require_binary(
                overrides.and_then(|value| value.unrar_path.as_deref()),
                DEFAULT_UNRAR_COMMANDS,
                "unrar",
            )?;
            run_unrar(&unrar_path, "x", archive_path, password, &[], Some(&staging_root_string))?;
        }
        ArchiveKind::SevenZip => {
            let seven_zip_path = require_command(DEFAULT_7Z_COMMANDS, "7zz")?;
            run_7z_extract(&seven_zip_path, archive_path, &staging_root_string, password, &[])?;
        }
        _ => {
            let bsdtar_path = require_binary(None, DEFAULT_BSDTAR_COMMANDS, "bsdtar")?;
            run_bsdtar_extract(&bsdtar_path, archive_path, &staging_root_string, &[])?;
        }
    };

    let source_path = staging_root.join(from_path);
    let destination_path = staging_root.join(to_path);
    if !source_path.exists() {
        return Err(format!("Archive entry {} was not found", from_path));
    }

    if let Some(parent) = destination_path.parent() {
        fs::create_dir_all(parent)
            .map_err(|error| format!("Failed to create {}: {}", parent.display(), error))?;
    }

    fs::rename(&source_path, &destination_path).map_err(|error| {
        format!(
            "Failed to rename {} to {}: {}",
            source_path.display(),
            destination_path.display(),
            error
        )
    })?;

    let top_level_entries = collect_top_level_entries(&staging_root)?;
    let rebuilt_archive_path = staging_root.join(
        Path::new(archive_path)
            .file_name()
            .ok_or_else(|| format!("Could not determine archive filename for {}", archive_path))?,
    );
    let rebuilt_archive_string = rebuilt_archive_path.to_string_lossy().to_string();

    if top_level_entries.is_empty() {
        return match archive_kind {
            ArchiveKind::Rar => {
                let rar_path = require_binary(
                    overrides.and_then(|value| value.rar_path.as_deref()),
                    DEFAULT_RAR_COMMANDS,
                    "rar",
                )?;
                run_rar_create_empty(&rar_path, &rebuilt_archive_string)?;
                fs::copy(&rebuilt_archive_path, archive_path).map_err(|error| {
                    format!(
                        "Failed to replace archive {} from {}: {}",
                        archive_path,
                        rebuilt_archive_path.display(),
                        error
                    )
                })?;
                Ok(rar_path)
            }
            ArchiveKind::SevenZip => {
                let seven_zip_path = require_command(DEFAULT_7Z_COMMANDS, "7zz")?;
                run_7z_create_empty(&seven_zip_path, &rebuilt_archive_string)?;
                fs::copy(&rebuilt_archive_path, archive_path).map_err(|error| {
                    format!(
                        "Failed to replace archive {} from {}: {}",
                        archive_path,
                        rebuilt_archive_path.display(),
                        error
                    )
                })?;
                Ok(seven_zip_path)
            }
            _ => {
                let bsdtar_path = require_binary(None, DEFAULT_BSDTAR_COMMANDS, "bsdtar")?;
                run_bsdtar_create_empty(&bsdtar_path, &rebuilt_archive_string)?;
                fs::copy(&rebuilt_archive_path, archive_path).map_err(|error| {
                    format!(
                        "Failed to replace archive {} from {}: {}",
                        archive_path,
                        rebuilt_archive_path.display(),
                        error
                    )
                })?;
                Ok(bsdtar_path)
            }
        };
    }

    match archive_kind {
        ArchiveKind::Rar => {
            let rar_path = require_binary(
                overrides.and_then(|value| value.rar_path.as_deref()),
                DEFAULT_RAR_COMMANDS,
                "rar",
            )?;
            run_rar_create(&rar_path, &staging_root, &rebuilt_archive_string, &top_level_entries)?;
            fs::copy(&rebuilt_archive_path, archive_path).map_err(|error| {
                format!(
                    "Failed to replace archive {} from {}: {}",
                    archive_path,
                    rebuilt_archive_path.display(),
                    error
                )
            })?;
            Ok(rar_path)
        }
        ArchiveKind::SevenZip => {
            let seven_zip_path = require_command(DEFAULT_7Z_COMMANDS, "7zz")?;
            run_7z_create(&seven_zip_path, &staging_root, &rebuilt_archive_string, &top_level_entries)?;
            fs::copy(&rebuilt_archive_path, archive_path).map_err(|error| {
                format!(
                    "Failed to replace archive {} from {}: {}",
                    archive_path,
                    rebuilt_archive_path.display(),
                    error
                )
            })?;
            Ok(seven_zip_path)
        }
        _ => {
            let bsdtar_path = require_binary(None, DEFAULT_BSDTAR_COMMANDS, "bsdtar")?;
            run_bsdtar_create(&bsdtar_path, &staging_root, &rebuilt_archive_string, &top_level_entries)?;
            fs::copy(&rebuilt_archive_path, archive_path).map_err(|error| {
                format!(
                    "Failed to replace archive {} from {}: {}",
                    archive_path,
                    rebuilt_archive_path.display(),
                    error
                )
            })?;
            Ok(bsdtar_path)
        }
    }
}

fn run_7z_test(
    seven_zip_path: &str,
    archive_path: &str,
    password: Option<&str>,
) -> Result<(), String> {
    let mut args = vec!["t".to_string(), archive_path.to_string()];
    if let Some(value) = password.filter(|value| !value.is_empty()) {
        args.push(format!("-p{}", value));
    }

    let output = Command::new(seven_zip_path)
        .args(&args)
        .output()
        .map_err(|error| format!("Failed to run {}: {}", seven_zip_path, error))?;

    if output.status.success() {
        return Ok(());
    }

    let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
    let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
    let details = [stdout, stderr]
        .into_iter()
        .filter(|value| !value.is_empty())
        .collect::<Vec<_>>()
        .join("\n");

    Err(if details.is_empty() {
        format!("{} exited with status {}", seven_zip_path, output.status)
    } else {
        details
    })
}

fn run_7z_archive_command(
    seven_zip_path: &str,
    command: &str,
    archive_path: &str,
    password: Option<&str>,
    args: &[String],
) -> Result<(), String> {
    let mut command_args = vec![command.to_string(), archive_path.to_string()];
    if let Some(value) = password.filter(|value| !value.is_empty()) {
        command_args.push(format!("-p{}", value));
    }
    command_args.extend(args.iter().cloned());

    let output = Command::new(seven_zip_path)
        .args(&command_args)
        .output()
        .map_err(|error| format!("Failed to run {}: {}", seven_zip_path, error))?;

    if output.status.success() {
        return Ok(());
    }

    let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
    let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
    let details = [stdout, stderr]
        .into_iter()
        .filter(|value| !value.is_empty())
        .collect::<Vec<_>>()
        .join("\n");

    Err(if details.is_empty() {
        format!("{} exited with status {}", seven_zip_path, output.status)
    } else {
        details
    })
}

fn run_rar_create(
    rar_path: &str,
    working_directory: &Path,
    archive_path: &str,
    relative_paths: &[String],
) -> Result<(), String> {
    let output = Command::new(rar_path)
        .current_dir(working_directory)
        .args(["a", "-cfg-", "-y", "-r", archive_path])
        .args(relative_paths)
        .output()
        .map_err(|error| format!("Failed to run {}: {}", rar_path, error))?;

    if output.status.success() {
        return Ok(());
    }

    let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
    let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
    let details = [stdout, stderr]
        .into_iter()
        .filter(|value| !value.is_empty())
        .collect::<Vec<_>>()
        .join("\n");

    Err(if details.is_empty() {
        format!("{} exited with status {}", rar_path, output.status)
    } else {
        details
    })
}

fn run_rar_add(
    window: &tauri::Window,
    rar_path: &str,
    working_directory: &Path,
    archive_path: &str,
    password: Option<&str>,
    relative_paths: &[String],
    archive_prefix: Option<&str>,
    total_bytes: u64,
) -> Result<(), String> {
    let staging_root = build_temp_directory()?;
    fs::create_dir_all(&staging_root)
        .map_err(|error| format!("Failed to create temp directory: {}", error))?;

    let target_root = archive_prefix
        .filter(|value| !value.trim().is_empty())
        .map(|prefix| staging_root.join(prefix))
        .unwrap_or_else(|| staging_root.clone());
    fs::create_dir_all(&target_root)
        .map_err(|error| format!("Failed to create target directory: {}", error))?;

    let mut copied_bytes = 0;
    for relative_path in relative_paths {
        let source_path = working_directory.join(relative_path);
        let destination_path = target_root.join(relative_path);
        copy_path_recursive_with_progress(
            window,
            &source_path,
            &destination_path,
            &mut copied_bytes,
            total_bytes,
            10.0,
            75.0,
        )?;
    }

    let top_level_entries = collect_top_level_entries(&staging_root)?;
    let mut args = vec![
        "a".to_string(),
        "-cfg-".to_string(),
        "-y".to_string(),
        "-r".to_string(),
        match password {
            Some(value) if !value.is_empty() => format!("-p{}", value),
            _ => "-p-".to_string(),
        },
        archive_path.to_string(),
    ];
    args.extend(top_level_entries);

    emit_archive_progress(window, "archive", 88.0, Some("Updating RAR archive"));

    let output = Command::new(rar_path)
        .current_dir(&staging_root)
        .args(&args)
        .output()
        .map_err(|error| format!("Failed to run {}: {}", rar_path, error))?;

    if output.status.success() {
        return Ok(());
    }

    let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
    let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
    let details = [stdout, stderr]
        .into_iter()
        .filter(|value| !value.is_empty())
        .collect::<Vec<_>>()
        .join("\n");

    Err(if details.is_empty() {
        format!("{} exited with status {}", rar_path, output.status)
    } else {
        details
    })
}

fn run_rar_archive_command(
    rar_path: &str,
    command: &str,
    archive_path: &str,
    password: Option<&str>,
    args: &[String],
) -> Result<(), String> {
    let mut command_args = vec![
        command.to_string(),
        "-cfg-".to_string(),
        "-y".to_string(),
        "-inul".to_string(),
    ];
    if let Some(value) = password.filter(|value| !value.is_empty()) {
        command_args.push(format!("-p{}", value));
    }
    command_args.push(archive_path.to_string());
    command_args.extend(args.iter().cloned());

    let archive_parent = Path::new(archive_path)
        .parent()
        .and_then(|path| path.to_str())
        .unwrap_or("/");

    let shell_command = std::iter::once(shell_escape(rar_path))
        .chain(command_args.iter().map(|arg| shell_escape(arg)))
        .collect::<Vec<_>>()
        .join(" ");

    let script_directory = build_temp_directory()?;
    fs::create_dir_all(&script_directory)
        .map_err(|error| format!("Failed to create temp script directory: {}", error))?;
    let script_path = script_directory.join("run-rar-mutation.zsh");
    let script_contents = format!(
        "#!/bin/zsh\ncd {}\npwd\n{}\n",
        shell_escape(archive_parent),
        shell_command
    );
    fs::write(&script_path, script_contents.as_bytes())
        .map_err(|error| format!("Failed to write temp script: {}", error))?;

    for attempt in 1..=3 {
        let output = Command::new("zsh")
            .arg(&script_path)
            .output()
            .map_err(|error| format!("Failed to run {} via shell: {}", rar_path, error))?;

        if output.status.success() {
            return Ok(());
        }

        let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        let silent_retryable = !output.status.success()
            && stdout.is_empty()
            && stderr.is_empty()
            && output.status.code() == Some(9)
            && attempt < 3;

        append_debug_log(&format!(
            "rar mutation failure attempt={} archive={} command={} args={:?} status={} stdout={} stderr={}",
            attempt,
            archive_path,
            command,
            args,
            output.status,
            stdout,
            stderr
        ));

        if silent_retryable {
            thread::sleep(Duration::from_millis(150));
            continue;
        }

        let details = [stdout, stderr]
            .into_iter()
            .filter(|value| !value.is_empty())
            .collect::<Vec<_>>()
            .join("\n");

        return Err(if details.is_empty() {
            format!("{} exited with status {}", rar_path, output.status)
        } else {
            details
        });
    }

    Err("RAR mutation failed after retries".to_string())
}

fn run_rar_archive_command_on_copy(
    rar_path: &str,
    command: &str,
    archive_path: &str,
    password: Option<&str>,
    args: &[String],
) -> Result<(), String> {
    let temp_directory = build_temp_directory()?;
    fs::create_dir_all(&temp_directory)
        .map_err(|error| format!("Failed to create temp directory: {}", error))?;

    let archive_name = Path::new(archive_path)
        .file_name()
        .and_then(|value| value.to_str())
        .ok_or_else(|| format!("Could not determine archive filename for {}", archive_path))?;
    let archive_copy_path = temp_directory.join(archive_name);

    fs::copy(archive_path, &archive_copy_path).map_err(|error| {
        format!(
            "Failed to copy archive {} to {}: {}",
            archive_path,
            archive_copy_path.display(),
            error
        )
    })?;

    let archive_copy_string = archive_copy_path.to_string_lossy().to_string();
    let result = run_rar_archive_command(rar_path, command, &archive_copy_string, password, args);

    if result.is_ok() {
        fs::copy(&archive_copy_path, archive_path).map_err(|error| {
            format!(
                "Failed to replace archive {} from {}: {}",
                archive_path,
                archive_copy_path.display(),
                error
            )
        })?;
    }

    result
}

fn build_temp_directory() -> Result<std::path::PathBuf, String> {
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|error| format!("Failed to build temp directory name: {}", error))?
        .as_nanos();

    Ok(std::env::temp_dir().join(format!("winrargui-nested-{}", nonce)))
}

fn parse_rar_listing(archive_path: &str, backend_path: &str, stdout: &[u8]) -> ArchiveListing {
    let mut format = None;
    let mut entries = Vec::new();
    let mut current = ArchiveEntry::default();

    for raw_line in String::from_utf8_lossy(stdout).lines() {
        let line = raw_line.trim();

        if line.is_empty() {
            if !current.name.is_empty() && current.name != EMPTY_RAR_MARKER {
                entries.push(std::mem::take(&mut current));
            } else {
                current = ArchiveEntry::default();
            }
            continue;
        }

        if let Some((key, value)) = line.split_once(':') {
            let key = key.trim();
            let value = value.trim();

            match key {
                "Details" => format = Some(value.to_string()),
                "Name" => current.name = value.to_string(),
                "Type" => current.entry_type = value.to_string(),
                "Size" => current.size = parse_u64(value),
                "Packed size" => current.packed_size = parse_u64(value),
                "Ratio" => current.ratio = Some(value.to_string()),
                "mtime" => current.modified_at = Some(value.to_string()),
                "Attributes" => current.attributes = Some(value.to_string()),
                "CRC32" => current.crc32 = Some(value.to_string()),
                "Host OS" => current.host_os = Some(value.to_string()),
                "Compression" => current.compression = Some(value.to_string()),
                _ => {}
            }
        }
    }

    if !current.name.is_empty() && current.name != EMPTY_RAR_MARKER {
        entries.push(current);
    }

    ArchiveListing {
        archive_path: archive_path.to_string(),
        archive_name: Path::new(archive_path)
            .file_name()
            .and_then(|value| value.to_str())
            .unwrap_or(archive_path)
            .to_string(),
        format,
        backend_path: backend_path.to_string(),
        entries,
    }
}

fn rar_archive_contains_marker(unrar_path: &str, archive_path: &str) -> Result<bool, String> {
    let output = run_unrar(unrar_path, "vt", archive_path, None, &[], None)?;
    Ok(String::from_utf8_lossy(&output.stdout)
        .lines()
        .any(|line| line.trim() == format!("Name: {}", EMPTY_RAR_MARKER)))
}

fn rar_archive_contains_any(
    unrar_path: &str,
    archive_path: &str,
    entries: &[String],
) -> Result<bool, String> {
    let output = run_unrar(unrar_path, "vt", archive_path, None, &[], None)?;
    let names = String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter_map(|line| line.trim().strip_prefix("Name: ").map(str::to_string))
        .collect::<Vec<_>>();

    let found = entries.iter().any(|entry| names.iter().any(|name| name == entry));
    Ok(found)
}

fn parse_bsdtar_listing(
    archive_path: &str,
    backend_path: &str,
    stdout: &[u8],
    format_label: &str,
    archive_kind: ArchiveKind,
    gzip_metrics: Option<(u64, u64)>,
) -> ArchiveListing {
    let mut entries = String::from_utf8_lossy(stdout)
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .filter_map(|line| {
            let parts = line.split_whitespace().collect::<Vec<_>>();
            if parts.len() < 9 {
                return None;
            }

            let normalized_name = parts[8..].join(" ").trim_start_matches("./").to_string();
            let is_directory = parts[0].starts_with('d') || normalized_name.ends_with('/');

            Some(ArchiveEntry {
                name: normalized_name.trim_end_matches('/').to_string(),
                entry_type: if is_directory {
                    "Directory".to_string()
                } else {
                    "File".to_string()
                },
                size: parts[4].parse().ok(),
                modified_at: Some(format!("{} {} {}", parts[5], parts[6], parts[7])),
                compression: Some(format_label.to_string()),
                ..ArchiveEntry::default()
            })
        })
        .collect::<Vec<_>>();

    match archive_kind {
        ArchiveKind::Tar => {
            for entry in &mut entries {
                if entry.entry_type == "File" {
                    entry.packed_size = entry.size;
                    entry.ratio = Some("0%".to_string());
                } else {
                    entry.packed_size = Some(0);
                    entry.ratio = Some("0%".to_string());
                }
            }
        }
        ArchiveKind::TarGz | ArchiveKind::Gz => {
            if let Some((total_unpacked, total_packed)) = gzip_metrics {
                for entry in &mut entries {
                    let size = entry.size.unwrap_or(0);
                    let packed = if total_unpacked > 0 {
                        ((size as f64 / total_unpacked as f64) * total_packed as f64).round() as u64
                    } else {
                        0
                    };
                    entry.packed_size = Some(packed);
                    entry.ratio = derive_ratio(entry.size, entry.packed_size);
                }
            }
        }
        _ => {}
    }

    ArchiveListing {
        archive_path: archive_path.to_string(),
        archive_name: Path::new(archive_path)
            .file_name()
            .and_then(|value| value.to_str())
            .unwrap_or(archive_path)
            .to_string(),
        format: Some(format_label.to_string()),
        backend_path: backend_path.to_string(),
        entries,
    }
}

fn parse_gzip_container_metrics(stdout: &[u8]) -> Option<(u64, u64)> {
    let mut in_entries = false;
    let mut unpacked = None;
    let mut packed = None;

    for raw_line in String::from_utf8_lossy(stdout).lines() {
        let line = raw_line.trim();

        if line == "----------" {
            in_entries = true;
            continue;
        }

        if !in_entries {
            continue;
        }

        if line.is_empty() {
            break;
        }

        if let Some((key, value)) = line.split_once(" = ") {
            match key.trim() {
                "Size" => unpacked = parse_u64(value.trim()),
                "Packed Size" => packed = parse_u64(value.trim()),
                _ => {}
            }
        }
    }

    match (unpacked, packed) {
        (Some(unpacked), Some(packed)) => Some((unpacked, packed)),
        _ => None,
    }
}

fn parse_zipinfo_listing(archive_path: &str, backend_path: &str, stdout: &[u8]) -> ArchiveListing {
    let entries = String::from_utf8_lossy(stdout)
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .filter(|line| {
            line.starts_with('-') || line.starts_with('d') || line.starts_with('l')
        })
        .filter_map(|line| {
            let parts = line.split_whitespace().collect::<Vec<_>>();
            if parts.len() < 10 {
                return None;
            }

            let normalized_name = parts[9..].join(" ").trim_start_matches("./").to_string();
            let is_directory = parts[0].starts_with('d') || normalized_name.ends_with('/');

            Some(ArchiveEntry {
                name: normalized_name.trim_end_matches('/').to_string(),
                entry_type: if is_directory {
                    "Directory".to_string()
                } else {
                    "File".to_string()
                },
                size: parts[3].parse().ok(),
                packed_size: parts[5].parse().ok(),
                ratio: derive_ratio(parts[3].parse().ok(), parts[5].parse().ok()),
                modified_at: Some(format!("{} {}", parts[7], parts[8])),
                compression: Some("ZIP".to_string()),
                ..ArchiveEntry::default()
            })
        })
        .collect::<Vec<_>>();

    ArchiveListing {
        archive_path: archive_path.to_string(),
        archive_name: Path::new(archive_path)
            .file_name()
            .and_then(|value| value.to_str())
            .unwrap_or(archive_path)
            .to_string(),
        format: Some("ZIP".to_string()),
        backend_path: backend_path.to_string(),
        entries,
    }
}

fn parse_7z_listing(archive_path: &str, backend_path: &str, stdout: &[u8]) -> ArchiveListing {
    let mut parsed_entries: Vec<(ArchiveEntry, Option<String>)> = Vec::new();
    let mut current = ArchiveEntry::default();
    let mut current_block: Option<String> = None;
    let mut in_entries = false;

    for raw_line in String::from_utf8_lossy(stdout).lines() {
        let line = raw_line.trim();

        if line == "----------" {
            in_entries = true;
            continue;
        }

        if !in_entries {
            continue;
        }

        if line.is_empty() {
            if !current.name.is_empty() {
                parsed_entries.push((std::mem::take(&mut current), current_block.take()));
            }
            continue;
        }

        if let Some((key, value)) = line.split_once(" = ") {
            match key.trim() {
                "Path" => current.name = value.trim().trim_end_matches('/').to_string(),
                "Folder" => {
                    current.entry_type = if value.trim() == "+" {
                        "Directory".to_string()
                    } else {
                        "File".to_string()
                    }
                }
                "Size" => current.size = parse_u64(value.trim()),
                "Packed Size" => current.packed_size = parse_u64(value.trim()),
                "Modified" => current.modified_at = Some(value.trim().to_string()),
                "Method" => current.compression = Some(value.trim().to_string()),
                "Block" => current_block = Some(value.trim().to_string()),
                _ => {}
            }
        }
    }

    if !current.name.is_empty() {
        parsed_entries.push((current, current_block));
    }

    let mut entries = Vec::with_capacity(parsed_entries.len());
    let mut blocks = Vec::with_capacity(parsed_entries.len());
    for (entry, block) in parsed_entries {
        entries.push(entry);
        blocks.push(block);
    }

    let mut block_map: std::collections::BTreeMap<String, Vec<usize>> = std::collections::BTreeMap::new();
    for (index, block) in blocks.iter().enumerate() {
        if let Some(block_id) = block.as_ref().filter(|value| !value.is_empty()) {
            if entries[index].entry_type == "File" {
                block_map.entry(block_id.clone()).or_default().push(index);
            }
        }
    }

    for indices in block_map.values() {
        let block_total_packed = indices.iter().find_map(|index| entries[*index].packed_size);
        let block_total_size = indices.iter().map(|index| entries[*index].size.unwrap_or(0)).sum::<u64>();

        if let Some(total_packed) = block_total_packed {
            if block_total_size > 0 {
                let mut assigned = 0u64;
                for (position, index) in indices.iter().enumerate() {
                    let size = entries[*index].size.unwrap_or(0);
                    let packed = if position == indices.len() - 1 {
                        total_packed.saturating_sub(assigned)
                    } else {
                        let estimated = ((size as f64 / block_total_size as f64) * total_packed as f64).round() as u64;
                        assigned = assigned.saturating_add(estimated);
                        estimated
                    };
                    entries[*index].packed_size = Some(packed);
                }
            }
        }
    }

    for entry in &mut entries {
        if entry.entry_type == "Directory" {
            entry.packed_size = Some(0);
        }
        entry.ratio = derive_ratio(entry.size, entry.packed_size);
    }

    ArchiveListing {
        archive_path: archive_path.to_string(),
        archive_name: Path::new(archive_path)
            .file_name()
            .and_then(|value| value.to_str())
            .unwrap_or(archive_path)
            .to_string(),
        format: Some("7Z".to_string()),
        backend_path: backend_path.to_string(),
        entries,
    }
}

fn detect_archive_kind(archive_path: &str) -> Result<ArchiveKind, String> {
    let normalized = archive_path.to_lowercase();

    if normalized.ends_with(".rar") {
        return Ok(ArchiveKind::Rar);
    }
    if normalized.ends_with(".7z") {
        return Ok(ArchiveKind::SevenZip);
    }
    if normalized.ends_with(".zip") {
        return Ok(ArchiveKind::Zip);
    }
    if normalized.ends_with(".tar.gz") || normalized.ends_with(".tgz") {
        return Ok(ArchiveKind::TarGz);
    }
    if normalized.ends_with(".tar") {
        return Ok(ArchiveKind::Tar);
    }
    if normalized.ends_with(".gz") {
        return Ok(ArchiveKind::Gz);
    }

    Err(format!(
        "Unsupported archive format for {}. Supported: .rar, .7z, .zip, .tar, .tar.gz, .tgz, .gz",
        archive_path
    ))
}

fn common_parent_directory(source_paths: &[String]) -> Result<std::path::PathBuf, String> {
    let mut parent_components = Vec::new();

    for (index, source_path) in source_paths.iter().enumerate() {
        let path = Path::new(source_path);
        let parent = path
            .parent()
            .ok_or_else(|| format!("Could not determine parent directory for {}", source_path))?;
        let components = parent.components().collect::<Vec<_>>();

        if index == 0 {
            parent_components = components;
            continue;
        }

        let shared_length = parent_components
            .iter()
            .zip(components.iter())
            .take_while(|(left, right)| left == right)
            .count();

        parent_components.truncate(shared_length);
    }

    if parent_components.is_empty() {
        return Err("Selected items do not share a usable parent directory".to_string());
    }

    let mut directory = std::path::PathBuf::new();
    for component in parent_components {
        directory.push(component.as_os_str());
    }

    Ok(directory)
}

fn relative_path_from(base_directory: &Path, source_path: &str) -> Result<String, String> {
    Path::new(source_path)
        .strip_prefix(base_directory)
        .map(|path| path.to_string_lossy().to_string())
        .map_err(|_| {
            format!(
                "Could not make {} relative to {}",
                source_path,
                base_directory.display()
            )
        })
}

fn parse_u64(value: &str) -> Option<u64> {
    let digits = value
        .chars()
        .filter(|character| character.is_ascii_digit())
        .collect::<String>();

    digits.parse().ok()
}

fn derive_ratio(size: Option<u64>, packed_size: Option<u64>) -> Option<String> {
    match (size, packed_size) {
        (Some(unpacked), Some(packed)) if unpacked > 0 => {
            let ratio = 100.0 - (packed as f64 / unpacked as f64 * 100.0);
            Some(format!("{:.0}%", ratio))
        }
        (Some(0), Some(0)) => Some("0%".to_string()),
        _ => None,
    }
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .invoke_handler(tauri::generate_handler![
            get_debug_log_path,
            get_backend_info,
            list_archive,
            extract_archive,
            create_archive,
            create_empty_archive,
            add_archive_entries,
            test_archive,
            delete_archive_entries,
            rename_archive_entry,
            extract_archive_entry_to_temp
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}

#[cfg(test)]
mod tests {
    use super::{
        common_parent_directory, parse_rar_listing, parse_u64, relative_path_from,
        resolve_command, resolve_tool,
    };
    use std::path::Path;

    #[test]
    fn parses_technical_unrar_listing() {
        let sample = r#"
Archive: sample.rar
Details: RAR 5

        Name: tmp-sample/hello.txt
        Type: File
        Size: 12
 Packed size: 12
       Ratio: 100%
       mtime: 2026-04-08 22:20:41,385759517
  Attributes: -rw-r--r--
       CRC32: AF083B2D
     Host OS: Unix
 Compression: RAR 5.0(v50) -m0 -md=128k

        Name: tmp-sample
        Type: Directory
       mtime: 2026-04-08 22:20:41,388901519
  Attributes: drwxr-xr-x
     Host OS: Unix
 Compression: RAR 5.0(v50) -m0
"#;

        let listing = parse_rar_listing(
            "/tmp/sample.rar",
            "unrar",
            sample.as_bytes(),
        );

        assert_eq!(listing.archive_name, "sample.rar");
        assert_eq!(listing.format.as_deref(), Some("RAR 5"));
        assert_eq!(listing.entries.len(), 2);
        assert_eq!(listing.entries[0].name, "tmp-sample/hello.txt");
        assert_eq!(listing.entries[0].size, Some(12));
        assert_eq!(listing.entries[1].entry_type, "Directory");
    }

    #[test]
    fn parses_numeric_fields() {
        assert_eq!(parse_u64("12,345 bytes"), Some(12345));
        assert_eq!(parse_u64("n/a"), None);
    }

    #[test]
    fn resolves_common_parent_and_relative_paths() {
        let sources = vec![
            "/tmp/demo/alpha/file.txt".to_string(),
            "/tmp/demo/beta/image.png".to_string(),
        ];

        let base = common_parent_directory(&sources).expect("shared parent");

        assert_eq!(base, Path::new("/tmp/demo"));
        assert_eq!(
            relative_path_from(&base, &sources[0]).as_deref(),
            Ok("alpha/file.txt")
        );
        assert_eq!(
            relative_path_from(&base, &sources[1]).as_deref(),
            Ok("beta/image.png")
        );
    }

    #[test]
    fn prefers_override_tool_when_present() {
        assert_eq!(
            resolve_tool(Some("/bin/sh"), &["definitely-missing-command"]),
            Some("/bin/sh".to_string())
        );
        assert_eq!(
            resolve_tool(Some("/definitely/missing"), &["sh"]),
            resolve_command("sh")
        );
    }

    #[test]
    fn resolves_command_from_path() {
        assert!(resolve_command("sh").is_some());
    }
}
