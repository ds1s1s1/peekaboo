use serde::{Deserialize, Serialize};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Instant, SystemTime, UNIX_EPOCH};
use tauri::{AppHandle, Emitter, Manager, State};
use windows::core::{w, Interface, HSTRING, PCWSTR};
use windows::Win32::Foundation::{CloseHandle, HWND, LPARAM, WAIT_OBJECT_0, WPARAM};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, IPersistFile, CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED,
};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::Threading::{
    OpenProcess, QueryFullProcessImageNameW, TerminateProcess, WaitForSingleObject,
    PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE, PROCESS_TERMINATE,
};
use windows::Win32::UI::Shell::{IShellLinkW, ShellLink};
use windows::Win32::UI::WindowsAndMessaging::{
    FindWindowExW, GetWindowThreadProcessId, PostMessageW, WM_CLOSE,
};
use winreg::enums::*;
use winreg::RegKey;
use zip::ZipArchive;

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const SFX_MAGIC: &[u8; 8] = b"PKBOSFX1";
const TARGET_VERSION: &str = env!("PEEKABOO_APP_VERSION");
const UNINSTALL_REG_PATH: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\Peekaboo";
const RUN_REG_PATH: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const DEFAULT_DIR_TEXT: &str = r"%LOCALAPPDATA%\Peekaboo";
/// Everything setup puts into the install folder. Upgrades and uninstalls touch nothing else, since
/// the user may have picked a folder that holds other files.
const INSTALLED_FILES: [&str; 3] = [
    "Peekaboo.exe",
    "installer_prefs.json",
    "Uninstall-Peekaboo.cmd",
];
const STAGING_DIR: &str = ".peekaboo-setup";
/// Same as in tauri.conf.json.
const WINDOW_SIZE: (f64, f64) = (860.0, 560.0);

#[link(name = "kernel32")]
extern "system" {
    fn GetDiskFreeSpaceExW(
        lpDirectoryName: *const u16,
        lpFreeBytesAvailableToCaller: *mut u64,
        lpTotalNumberOfBytes: *mut u64,
        lpTotalNumberOfFreeBytes: *mut u64,
    ) -> i32;
}

#[link(name = "dwmapi")]
extern "system" {
    fn DwmSetWindowAttribute(
        hwnd: isize,
        dw_attribute: u32,
        pv_attribute: *const std::ffi::c_void,
        cb_attribute: u32,
    ) -> i32;
}

fn apply_native_dwm_frame(window: &tauri::WebviewWindow) {
    if let Ok(hwnd) = window.hwnd() {
        let raw = hwnd.0 as isize;
        let dark_mode: u32 = 1;
        let corner_round: u32 = 2; // DWMWCP_ROUND
        let obsidian_colorref: u32 = 0x000C_0807; // COLORREF BGR for #07080C
        unsafe {
            let _ = DwmSetWindowAttribute(raw, 20, (&dark_mode as *const u32).cast(), 4);
            let _ = DwmSetWindowAttribute(raw, 33, (&corner_round as *const u32).cast(), 4);
            let _ = DwmSetWindowAttribute(raw, 34, (&obsidian_colorref as *const u32).cast(), 4);
            let _ = DwmSetWindowAttribute(raw, 35, (&obsidian_colorref as *const u32).cast(), 4);
        }
    }
}

/// Small or highly scaled screens are lower than the window; the page scrolls inside instead.
fn fit_to_screen(window: &tauri::WebviewWindow) {
    let Ok(Some(monitor)) = window.primary_monitor() else {
        return;
    };
    let work = monitor.work_area().size.to_logical::<f64>(monitor.scale_factor());
    if work.width < WINDOW_SIZE.0 || work.height < WINDOW_SIZE.1 {
        let _ = window.set_size(tauri::LogicalSize::new(
            WINDOW_SIZE.0.min(work.width),
            WINDOW_SIZE.1.min(work.height),
        ));
        let _ = window.center();
    }
}

struct InstallerState {
    cancel_flag: Arc<AtomicBool>,
    running: Arc<AtomicBool>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct EnvInfo {
    default_dir: String,
    is_upgrade: bool,
    installed_version: Option<String>,
    target_version: String,
    saved_language: Option<String>,
    saved_desktop_shortcut: Option<bool>,
    saved_start_menu_shortcut: Option<bool>,
    saved_launch_startup: Option<bool>,
    free_mb: u64,
    has_user_data: bool,
}

#[derive(Default)]
struct SavedPrefs {
    installed_version: Option<String>,
    language: Option<String>,
    desktop_shortcut: Option<bool>,
    start_menu_shortcut: Option<bool>,
    launch_startup: Option<bool>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct InstallOptions {
    dest_dir: String,
    language: String,
    clean_install: bool,
    desktop_shortcut: bool,
    start_menu_shortcut: bool,
    launch_startup: bool,
}

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
struct ProgressPayload {
    percent: u8,
    step_key: String,
    phase: String,
    status: String,
    files_done: usize,
    files_total: usize,
    speed_mb: f64,
    eta_sec: u64,
}

struct SliceReader<R: Read + Seek> {
    inner: R,
    start: u64,
    len: u64,
    pos: u64,
}

impl<R: Read + Seek> SliceReader<R> {
    fn new(mut inner: R, start: u64, len: u64) -> io::Result<Self> {
        inner.seek(SeekFrom::Start(start))?;
        Ok(Self {
            inner,
            start,
            len,
            pos: 0,
        })
    }
}

impl<R: Read + Seek> Read for SliceReader<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.pos >= self.len {
            return Ok(0);
        }
        let max = (self.len - self.pos).min(buf.len() as u64) as usize;
        let n = self.inner.read(&mut buf[..max])?;
        self.pos += n as u64;
        Ok(n)
    }
}

impl<R: Read + Seek> Seek for SliceReader<R> {
    fn seek(&mut self, style: SeekFrom) -> io::Result<u64> {
        let next: i64 = match style {
            SeekFrom::Start(p) => p as i64,
            SeekFrom::Current(d) => self.pos as i64 + d,
            SeekFrom::End(d) => self.len as i64 + d,
        };
        if next < 0 || next as u64 > self.len {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "seek out of payload bounds",
            ));
        }
        self.pos = next as u64;
        self.inner.seek(SeekFrom::Start(self.start + self.pos))?;
        Ok(self.pos)
    }
}

fn expand_default_dir() -> PathBuf {
    let base = std::env::var("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from(r"C:\Peekaboo"));
    base.join("Peekaboo")
}

fn resolve_dest(typed: &str) -> PathBuf {
    match typed.trim() {
        "" | DEFAULT_DIR_TEXT => expand_default_dir(),
        path => PathBuf::from(path),
    }
}

fn expand_appdata_dir() -> Option<PathBuf> {
    std::env::var("APPDATA")
        .ok()
        .map(|b| PathBuf::from(b).join("Peekaboo"))
}

fn norm_win_path(p: &Path) -> String {
    let raw = fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    raw.to_string_lossy()
        .trim_start_matches(r"\\?\")
        .trim_end_matches(['\\', '/'])
        .replace('/', "\\")
        .to_lowercase()
}

fn has_unsafe_shell_chars(p: &Path) -> bool {
    let s = p.to_string_lossy();
    s.chars()
        .any(|c| matches!(c, '\r' | '\n' | '"' | '%' | '|' | '<' | '>'))
}

fn check_dest(dest: &Path, appdata: Option<&Path>, arabic: bool) -> Result<(), String> {
    let text = |ar: &str, en: &str| Err(if arabic { ar } else { en }.to_string());
    if has_unsafe_shell_chars(dest) {
        return text(
            "مسار التثبيت فيه رموز غير مدعومة.",
            "Destination path contains unsupported special characters.",
        );
    }
    if !dest.is_absolute() || dest.file_name().is_none() {
        return text(
            r"اكتب مسار المجلد كاملاً، مثل C:\Apps\Peekaboo",
            r"Enter a full folder path, such as C:\Apps\Peekaboo",
        );
    }
    if appdata.is_some_and(|ad| is_overlapping_appdata_dir(dest, ad)) {
        return text(
            "لا يمكن التثبيت داخل مجلد إعدادات المستخدم (%APPDATA%\\Peekaboo) — اختر مجلداً آخر لحماية إعداداتك.",
            "Cannot install inside the user settings folder (%APPDATA%\\Peekaboo) — please choose a different install folder.",
        );
    }
    Ok(())
}

fn read_saved_prefs(install_dir: Option<&Path>) -> SavedPrefs {
    let mut out = SavedPrefs::default();
    let Some(dir) = install_dir else {
        return out;
    };
    if let Ok(raw) = fs::read_to_string(dir.join("installer_prefs.json")) {
        if let Ok(v) = serde_json::from_str::<serde_json::Value>(&raw) {
            out.installed_version = v
                .get("installedVersion")
                .and_then(|x| x.as_str())
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty());
            out.language = v
                .get("language")
                .and_then(|x| x.as_str())
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty());
            out.desktop_shortcut = v.get("desktopShortcut").and_then(|x| x.as_bool());
            out.start_menu_shortcut = v.get("startMenuShortcut").and_then(|x| x.as_bool());
            out.launch_startup = v.get("launchStartup").and_then(|x| x.as_bool());
        }
    }
    out
}

fn read_installed_version(install_dir: Option<&Path>) -> Option<String> {
    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    if let Ok(key) = hkcu.open_subkey(UNINSTALL_REG_PATH) {
        if let Ok(ver) = key.get_value::<String, _>("DisplayVersion") {
            let trimmed = ver.trim().to_string();
            if !trimmed.is_empty() {
                return Some(trimmed);
            }
        }
    }
    read_saved_prefs(install_dir).installed_version
}

fn is_overlapping_appdata_dir(dest: &Path, appdata: &Path) -> bool {
    let d = norm_win_path(dest);
    let ad = norm_win_path(appdata);
    if d.is_empty() || ad.is_empty() {
        return false;
    }
    d == ad || d.starts_with(&(ad.clone() + "\\")) || ad.starts_with(&(d + "\\"))
}

fn is_safe_peekaboo_install_dir(dir: &Path) -> bool {
    if !dir.exists() || !dir.is_dir() {
        return false;
    }
    let norm = norm_win_path(dir);
    if norm.len() <= 3 {
        return false;
    }
    // Never touch user settings (%APPDATA%\Peekaboo) or protected system/profile roots
    if let Some(appdata) = expand_appdata_dir() {
        if is_overlapping_appdata_dir(dir, &appdata) {
            return false;
        }
    }
    for env_k in [
        "USERPROFILE",
        "LOCALAPPDATA",
        "APPDATA",
        "PROGRAMFILES",
        "PROGRAMFILES(X86)",
        "WINDIR",
    ] {
        if let Ok(v) = std::env::var(env_k) {
            if norm == norm_win_path(Path::new(&v)) {
                return false;
            }
        }
    }
    // Must contain a Peekaboo binary/uninstall marker and never settings.json
    let has_marker = dir.join("Peekaboo.exe").is_file()
        || dir.join("peekaboo.exe").is_file()
        || dir.join("Uninstall-Peekaboo.cmd").is_file();
    has_marker && !dir.join("settings.json").is_file()
}

/// Whether an entry in the Windows app list is ours, not another product with a similar name.
fn is_our_uninstall_entry(display_name: &str, publisher: &str) -> bool {
    display_name.to_lowercase().starts_with("peekaboo")
        && publisher.to_lowercase().starts_with("peekaboo")
}

fn detect_existing_install_dir() -> Option<PathBuf> {
    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    if let Ok(key) = hkcu.open_subkey(UNINSTALL_REG_PATH) {
        if let Ok(loc) = key.get_value::<String, _>("InstallLocation") {
            let p = PathBuf::from(loc.trim());
            if !loc.trim().is_empty() && p.exists() && is_safe_peekaboo_install_dir(&p) {
                return Some(p);
            }
        }
    }
    if let Ok(uninst) = hkcu.open_subkey(r"Software\Microsoft\Windows\CurrentVersion\Uninstall") {
        for name in uninst.enum_keys().flatten() {
            if let Ok(sub) = uninst.open_subkey(&name) {
                let dn: String = sub.get_value("DisplayName").unwrap_or_default();
                let publisher: String = sub.get_value("Publisher").unwrap_or_default();
                if is_our_uninstall_entry(&dn, &publisher) {
                    if let Ok(loc) = sub.get_value::<String, _>("InstallLocation") {
                        let p = PathBuf::from(loc.trim());
                        if !loc.trim().is_empty() && p.exists() && is_safe_peekaboo_install_dir(&p)
                        {
                            return Some(p);
                        }
                    }
                }
            }
        }
    }
    let def = expand_default_dir();
    if is_safe_peekaboo_install_dir(&def) {
        return Some(def);
    }
    None
}

fn remove_dir_with_retry(dir: &Path) -> io::Result<()> {
    let mut last_err = None;
    for attempt in 0..4 {
        match fs::remove_dir_all(dir) {
            Ok(()) => return Ok(()),
            Err(e) => {
                last_err = Some(e);
                if attempt < 3 {
                    std::thread::sleep(std::time::Duration::from_millis(250));
                }
            }
        }
    }
    Err(last_err.unwrap_or_else(|| io::Error::other("remove_dir_all failed")))
}

/// Removes only our own files, then the folder if nothing else is in it.
fn remove_installed_files(dir: &Path) {
    for file in INSTALLED_FILES {
        let _ = fs::remove_file(dir.join(file));
    }
    let _ = fs::remove_dir(dir);
}

/// Moves a file into place over an older one. A virus scanner may hold either for a moment.
fn move_with_retry(from: &Path, to: &Path) -> io::Result<()> {
    let mut result = fs::rename(from, to);
    for _ in 0..8 {
        if result.is_ok() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(250));
        result = fs::rename(from, to);
    }
    result
}

/// Unpacks next to the final place and swaps the files at the end, so a cancelled or failed setup
/// leaves the installed version as it was. Returns false when cancelled.
fn install_files<F: FnMut(ProgressPayload)>(
    exe_path: &Path,
    dest: &Path,
    prev_dir: Option<&Path>,
    cancel: &AtomicBool,
    on_progress: F,
) -> Result<bool, String> {
    let is_new_folder = !dest.exists();
    let staging = dest.join(STAGING_DIR);
    let _ = fs::remove_dir_all(&staging);
    fs::create_dir_all(&staging).map_err(|e| format!("Failed creating destination folder: {e}"))?;

    let swap = || -> Result<bool, String> {
        extract_sfx_payload(exe_path, &staging, cancel, on_progress)?;
        if cancel.load(Ordering::SeqCst) {
            return Ok(false);
        }
        if !staging.join("Peekaboo.exe").is_file() {
            return Err("Extracted payload is missing Peekaboo.exe".to_string());
        }
        let prev_dir = prev_dir.filter(|p| norm_win_path(p) != norm_win_path(dest));
        stop_running_peekaboo(&[Some(dest), prev_dir].into_iter().flatten().collect::<Vec<_>>());
        for entry in fs::read_dir(&staging).map_err(|e| e.to_string())?.flatten() {
            let target = dest.join(entry.file_name());
            move_with_retry(&entry.path(), &target)
                .map_err(|e| format!("Failed writing {}: {e}", target.display()))?;
        }
        if let Some(prev) = prev_dir {
            remove_installed_files(prev);
        }
        Ok(true)
    };
    let result = swap();
    let _ = fs::remove_dir_all(&staging);
    if is_new_folder && !matches!(result, Ok(true)) {
        let _ = fs::remove_dir(dest);
    }
    result
}

fn cleanup_user_data_for_clean_install(appdata_peekaboo: &Path) -> Result<(), String> {
    if !appdata_peekaboo.exists() {
        return Ok(());
    }
    if !appdata_peekaboo.is_dir() {
        return Err("Clean install target is not a directory".to_string());
    }
    let norm = norm_win_path(appdata_peekaboo);
    if norm.len() <= 3 {
        return Err("Refusing to remove drive root during clean install".to_string());
    }
    let dir_name = appdata_peekaboo
        .file_name()
        .and_then(|n| n.to_str())
        .map(|s| s.to_lowercase())
        .unwrap_or_default();
    if dir_name != "peekaboo" {
        return Err(format!(
            "Refusing to wipe non-Peekaboo directory during clean install: {}",
            appdata_peekaboo.display()
        ));
    }
    for env_k in [
        "USERPROFILE",
        "LOCALAPPDATA",
        "APPDATA",
        "PROGRAMFILES",
        "PROGRAMFILES(X86)",
        "WINDIR",
    ] {
        if let Ok(v) = std::env::var(env_k) {
            if norm == norm_win_path(Path::new(&v)) {
                return Err(format!(
                    "Refusing to wipe protected system/profile directory: {env_k}"
                ));
            }
        }
    }
    remove_dir_with_retry(appdata_peekaboo).map_err(|e| {
        format!(
            "Failed wiping user settings directory {}: {e}",
            appdata_peekaboo.display()
        )
    })
}

fn cleanup_duplicate_uninstall_entries() {
    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    let Ok(uninst) = hkcu.open_subkey_with_flags(
        r"Software\Microsoft\Windows\CurrentVersion\Uninstall",
        KEY_READ | KEY_WRITE,
    ) else {
        return;
    };
    let mut to_remove = Vec::new();
    for name in uninst.enum_keys().flatten() {
        if name.eq_ignore_ascii_case("Peekaboo") {
            continue;
        }
        if let Ok(sub) = uninst.open_subkey(&name) {
            let dn: String = sub.get_value("DisplayName").unwrap_or_default();
            let pub_str: String = sub.get_value("Publisher").unwrap_or_default();
            if is_our_uninstall_entry(&dn, &pub_str) {
                to_remove.push(name);
            }
        }
    }
    for stale in to_remove {
        let _ = uninst.delete_subkey_all(&stale);
    }
}

fn free_disk_mb(path: &Path) -> u64 {
    let probe = if path.exists() {
        path.to_path_buf()
    } else if let Some(p) = path.parent() {
        if p.exists() {
            p.to_path_buf()
        } else {
            expand_default_dir()
                .parent()
                .unwrap_or(Path::new(r"C:\"))
                .to_path_buf()
        }
    } else {
        PathBuf::from(r"C:\")
    };
    let mut wide: Vec<u16> = probe.to_string_lossy().encode_utf16().collect();
    wide.push(0);
    let mut avail: u64 = 0;
    let mut total: u64 = 0;
    let mut free: u64 = 0;
    let ok = unsafe { GetDiskFreeSpaceExW(wide.as_ptr(), &mut avail, &mut total, &mut free) };
    if ok != 0 {
        avail / (1024 * 1024)
    } else {
        0
    }
}

fn detect_sfx_bounds(exe_path: &Path) -> Option<(u64, u64)> {
    let mut f = File::open(exe_path).ok()?;
    let file_len = f.metadata().ok()?.len();
    if file_len < 24 {
        return None;
    }
    f.seek(SeekFrom::End(-24)).ok()?;
    let mut tail = [0u8; 24];
    f.read_exact(&mut tail).ok()?;
    if &tail[16..24] != SFX_MAGIC {
        return None;
    }
    let offset = u64::from_le_bytes(tail[0..8].try_into().ok()?);
    let len = u64::from_le_bytes(tail[8..16].try_into().ok()?);
    let expected_end = offset.checked_add(len).and_then(|v| v.checked_add(24))?;
    if expected_end != file_len || len < 22 {
        return None;
    }
    Some((offset, len))
}

/// PowerShell by full path: a bare name would first be looked up next to the downloaded setup file.
fn powershell() -> Command {
    let root = std::env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into());
    let mut cmd = Command::new(
        PathBuf::from(root).join(r"System32\WindowsPowerShell\v1.0\powershell.exe"),
    );
    cmd.creation_flags(CREATE_NO_WINDOW);
    cmd
}

/// Closes a running Peekaboo that was started from one of `dirs`. It is asked to quit first, because
/// quitting puts back the monitor brightness, and only ended by force when it does not react.
fn stop_running_peekaboo(dirs: &[&Path]) {
    let targets: Vec<String> = dirs
        .iter()
        .map(|d| norm_win_path(&d.join("Peekaboo.exe")))
        .collect();
    unsafe {
        let Ok(snapshot) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else {
            return;
        };
        let mut entry = PROCESSENTRY32W {
            dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        let mut more = Process32FirstW(snapshot, &mut entry).is_ok();
        while more {
            let len = entry.szExeFile.iter().position(|&c| c == 0).unwrap_or(0);
            let name = String::from_utf16_lossy(&entry.szExeFile[..len]);
            if name.eq_ignore_ascii_case("Peekaboo.exe") {
                stop_process_from(entry.th32ProcessID, &targets);
            }
            more = Process32NextW(snapshot, &mut entry).is_ok();
        }
        let _ = CloseHandle(snapshot);
    }
}

unsafe fn stop_process_from(pid: u32, targets: &[String]) {
    let access = PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE | PROCESS_TERMINATE;
    let Ok(process) = OpenProcess(access, false, pid) else {
        return;
    };
    let mut buf = vec![0u16; 32768];
    let mut len = buf.len() as u32;
    let path = windows::core::PWSTR(buf.as_mut_ptr());
    if QueryFullProcessImageNameW(process, PROCESS_NAME_WIN32, path, &mut len).is_ok() {
        let exe = norm_win_path(Path::new(&String::from_utf16_lossy(&buf[..len as usize])));
        if targets.contains(&exe) {
            let mut asked = false;
            let mut hwnd = HWND::default();
            // The taskbar bar window exists even while the bar is hidden, and closing it quits
            while let Ok(next) =
                FindWindowExW(None, Some(hwnd), w!("PeekabooNativeTaskbarBar"), PCWSTR::null())
            {
                hwnd = next;
                let mut owner = 0u32;
                GetWindowThreadProcessId(hwnd, Some(&mut owner));
                if owner == pid {
                    asked |= PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0)).is_ok();
                }
            }
            if !asked || WaitForSingleObject(process, 10_000) != WAIT_OBJECT_0 {
                let _ = TerminateProcess(process, 1);
                WaitForSingleObject(process, 5_000);
            }
        }
    }
    let _ = CloseHandle(process);
}

fn extract_sfx_payload<F>(
    exe_path: &Path,
    dest: &Path,
    cancel: &AtomicBool,
    mut on_progress: F,
) -> Result<usize, String>
where
    F: FnMut(ProgressPayload),
{
    let (offset, len) = detect_sfx_bounds(exe_path)
        .ok_or_else(|| "Installer payload header missing or corrupt".to_string())?;
    let file = File::open(exe_path)
        .map_err(|e| format!("Failed opening installer executable: {e}"))?;
    let slice = SliceReader::new(file, offset, len)
        .map_err(|e| format!("Failed seeking installer payload: {e}"))?;
    let mut archive = ZipArchive::new(slice)
        .map_err(|e| format!("Failed reading embedded ZIP payload: {e}"))?;

    let start_time = Instant::now();
    let mut bytes_written: u64 = 0;
    let mut files_extracted: usize = 0;
    let total = archive.len();

    for i in 0..total {
        if cancel.load(Ordering::SeqCst) {
            return Ok(0);
        }
        let mut entry = archive
            .by_index(i)
            .map_err(|e| format!("Failed reading archive entry #{i}: {e}"))?;
        // ZIP-slip guard: rejects absolute paths, drive letters, and `..` traversal
        let Some(rel) = entry.enclosed_name().map(|p| p.to_path_buf()) else {
            continue;
        };
        let out_path = dest.join(&rel);
        if !out_path.starts_with(dest) {
            continue;
        }
        if entry.is_dir() {
            fs::create_dir_all(&out_path)
                .map_err(|e| format!("Failed creating directory {}: {e}", out_path.display()))?;
        } else {
            if let Some(parent) = out_path.parent() {
                fs::create_dir_all(parent).map_err(|e| {
                    format!("Failed creating directory {}: {e}", parent.display())
                })?;
            }
            let mut out_f = File::create(&out_path)
                .map_err(|e| format!("Failed writing {}: {e}", out_path.display()))?;
            let copied = io::copy(&mut entry, &mut out_f)
                .map_err(|e| format!("Failed extracting {}: {e}", rel.display()))?;
            out_f
                .flush()
                .map_err(|e| format!("Failed flushing {}: {e}", out_path.display()))?;
            bytes_written += copied;
            files_extracted += 1;
        }
        let pct = (((i + 1) * 90) / total.max(1)).min(90) as u8;
        let elapsed = start_time.elapsed().as_secs_f64().max(0.05);
        let speed = (bytes_written as f64 / (1024.0 * 1024.0)) / elapsed;
        on_progress(ProgressPayload {
            percent: pct,
            step_key: rel.to_string_lossy().to_string(),
            phase: if pct < 45 { "runtime" } else { "bundle" }.into(),
            status: if pct >= 90 { "done" } else { "working" }.into(),
            files_done: i + 1,
            files_total: total,
            speed_mb: speed,
            eta_sec: ((total.saturating_sub(i + 1)) as f64 * (elapsed / (i + 1) as f64)) as u64,
        });
    }

    Ok(files_extracted)
}

/// Through the shell API: the scripting one cannot store names outside the system code page, such as
/// an Arabic user folder on an English Windows.
fn create_shortcut(lnk_path: &Path, target_exe: &Path, working_dir: &Path) -> Result<(), String> {
    if let Some(parent) = lnk_path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let wide = |p: &Path| HSTRING::from(p.as_os_str());
    let save = || -> windows::core::Result<()> {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
            link.SetPath(&wide(target_exe))?;
            link.SetWorkingDirectory(&wide(working_dir))?;
            link.SetIconLocation(&wide(target_exe), 0)?;
            link.SetDescription(w!(
                "Peekaboo — Secondary Monitor Blackout & Hardware Brightness Dimmer"
            ))?;
            link.cast::<IPersistFile>()?.Save(&wide(lnk_path), true)
        }
    };
    save().map_err(|e| format!("Failed creating shortcut {}: {e}", lnk_path.display()))
}

/// The uninstall script. It finds its own folder at run time instead of having it written in: cmd
/// reads the file in the console code page, which would garble an Arabic path. For the same reason
/// it must stay plain ASCII.
fn build_uninstall_cmd() -> String {
    [
        "@echo off",
        "setlocal",
        r#"set "PKB=%~dp0""#,
        r#"set "SYS=%SystemRoot%\System32""#,
        r#"cd /d "%SystemRoot%""#,
        // Quits the normal way, which restores monitor brightness; by force only if that fails
        r#"if exist "%PKB%Peekaboo.exe" start "" /wait "%PKB%Peekaboo.exe" --quit"#,
        r#""%SYS%\WindowsPowerShell\v1.0\powershell.exe" -NoProfile -NonInteractive -WindowStyle Hidden -Command "Get-Process Peekaboo -ErrorAction SilentlyContinue | Where-Object { $_.Path -ieq ($env:PKB + 'Peekaboo.exe') } | Stop-Process -Force; Remove-Item -LiteralPath (Join-Path ([Environment]::GetFolderPath('Desktop')) 'Peekaboo.lnk') -ErrorAction SilentlyContinue" >nul 2>&1"#,
        r#"del /F /Q "%USERPROFILE%\Desktop\Peekaboo.lnk" >nul 2>&1"#,
        r#"del /F /Q "%APPDATA%\Microsoft\Windows\Start Menu\Programs\Peekaboo.lnk" >nul 2>&1"#,
        r#""%SYS%\reg.exe" delete "HKCU\Software\Microsoft\Windows\CurrentVersion\Uninstall\Peekaboo" /f >nul 2>&1"#,
        r#""%SYS%\reg.exe" delete "HKCU\Software\Microsoft\Windows\CurrentVersion\Run" /v "Peekaboo" /f >nul 2>&1"#,
        // Browser cache of the controls window
        r#"if defined LOCALAPPDATA rmdir /S /Q "%LOCALAPPDATA%\app.peekaboo.dimmer" >nul 2>&1"#,
        r#"del /F /Q "%PKB%Peekaboo.exe" "%PKB%installer_prefs.json" >nul 2>&1"#,
        // One line, as cmd reads the script line by line. rmdir without /S keeps any other files.
        r#"(del /F /Q "%PKB%Uninstall-Peekaboo.cmd" & rmdir "%PKB%") >nul 2>&1"#,
        "",
    ]
    .join("\r\n")
}

fn is_startup_registered() -> bool {
    RegKey::predef(HKEY_CURRENT_USER)
        .open_subkey(RUN_REG_PATH)
        .and_then(|key| key.get_value::<String, _>("Peekaboo"))
        .is_ok()
}

#[tauri::command]
fn detect_environment() -> EnvInfo {
    let existing = detect_existing_install_dir();
    let dir = existing.clone().unwrap_or_else(expand_default_dir);
    let is_upgrade = existing.is_some();
    let saved = read_saved_prefs(existing.as_deref());
    let installed_version = if is_upgrade {
        read_installed_version(existing.as_deref()).or(saved.installed_version)
    } else {
        None
    };
    let has_user_data = expand_appdata_dir()
        .map(|ad| ad.join("settings.json").is_file())
        .unwrap_or(false);
    EnvInfo {
        default_dir: dir.to_string_lossy().to_string(),
        is_upgrade,
        installed_version,
        target_version: TARGET_VERSION.to_string(),
        saved_language: saved.language,
        saved_desktop_shortcut: saved.desktop_shortcut,
        saved_start_menu_shortcut: saved.start_menu_shortcut,
        // The app can change this after setup, so the live value counts, not the one from last time
        saved_launch_startup: is_upgrade.then(is_startup_registered),
        free_mb: free_disk_mb(&dir),
        has_user_data,
    }
}

#[tauri::command]
fn check_disk_space(path: String) -> u64 {
    free_disk_mb(Path::new(&path))
}

#[tauri::command]
fn pick_install_dir(initial: String) -> Option<String> {
    // The path comes back over a pipe, which PowerShell would write in the console code page
    let ps = "[Console]::OutputEncoding = New-Object Text.UTF8Encoding $false; Add-Type -AssemblyName System.Windows.Forms; $d = New-Object System.Windows.Forms.FolderBrowserDialog; $d.SelectedPath = $env:PKB_INITIAL; if ($d.ShowDialog() -eq 'OK') { [Console]::Out.Write($d.SelectedPath) }";
    let out = powershell()
        .env("PKB_INITIAL", initial)
        .args(["-NoProfile", "-STA", "-WindowStyle", "Hidden", "-Command", ps])
        .output()
        .ok()?;
    let picked = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if picked.is_empty() {
        None
    } else {
        Some(picked)
    }
}

#[tauri::command]
fn cancel_install(state: State<'_, InstallerState>) {
    state.cancel_flag.store(true, Ordering::SeqCst);
}

#[tauri::command]
fn close_installer(
    app: AppHandle,
    window: tauri::WebviewWindow,
    state: State<'_, InstallerState>,
) {
    state.cancel_flag.store(true, Ordering::SeqCst);
    let _ = window.hide();
    // Let a running attempt stop cleanly instead of cutting it off between two files
    let running = Arc::clone(&state.running);
    std::thread::spawn(move || {
        while running.load(Ordering::SeqCst) {
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        app.exit(0);
    });
}

fn append_error_log(log_path: &Path, message: &str) -> io::Result<()> {
    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let mut f = OpenOptions::new().create(true).append(true).open(log_path)?;
    writeln!(f, "[{ts}] {}", message.trim())?;
    Ok(())
}

#[tauri::command]
fn log_setup_error(message: String) {
    let path = std::env::temp_dir().join("peekaboo-setup-error.log");
    let _ = append_error_log(&path, &message);
}

#[tauri::command]
fn start_install(
    app: AppHandle,
    state: State<'_, InstallerState>,
    options: InstallOptions,
) -> Result<(), String> {
    if state.running.swap(true, Ordering::SeqCst) {
        return Err("Setup is still finishing the previous attempt.".to_string());
    }
    state.cancel_flag.store(false, Ordering::SeqCst);
    let cancel = Arc::clone(&state.cancel_flag);
    let running = Arc::clone(&state.running);

    std::thread::spawn(move || {
        let result = run_install(&app, &cancel, options);
        running.store(false, Ordering::SeqCst);
        let (percent, step_key, phase, status) = match result {
            Ok(false) => (0, String::new(), "runtime", "cancelled"),
            Ok(true) => (100, "Done".to_string(), "shortcuts", "complete"),
            Err(msg) => {
                log_setup_error(msg.clone());
                (0, msg, "runtime", "error")
            }
        };
        let _ = app.emit(
            "install-progress",
            ProgressPayload {
                percent,
                step_key,
                phase: phase.into(),
                status: status.into(),
                files_done: 1,
                files_total: 1,
                speed_mb: 0.0,
                eta_sec: 0,
            },
        );
    });

    Ok(())
}

/// Returns false when the user cancelled.
fn run_install(app: &AppHandle, cancel: &AtomicBool, options: InstallOptions) -> Result<bool, String> {
    let dest = resolve_dest(&options.dest_dir);
    let appdata = expand_appdata_dir();
    check_dest(&dest, appdata.as_deref(), options.language == "ar")?;

    let prev_dir = detect_existing_install_dir();
    let exe_path = std::env::current_exe().map_err(|e| e.to_string())?;
    let installed = install_files(&exe_path, &dest, prev_dir.as_deref(), cancel, |payload| {
        let _ = app.emit("install-progress", payload);
    })?;
    if !installed {
        return Ok(false);
    }

    // Now that the old copy is closed and can no longer save its settings again
    if options.clean_install {
        if let Some(ad) = &appdata {
            cleanup_user_data_for_clean_install(ad)?;
        }
    }

    let prefs = serde_json::json!({
        "installedVersion": TARGET_VERSION,
        "language": options.language,
        "cleanInstall": options.clean_install,
        "desktopShortcut": options.desktop_shortcut,
        "startMenuShortcut": options.start_menu_shortcut,
        "launchStartup": options.launch_startup,
        "destDir": dest.to_string_lossy(),
    });
    let _ = fs::write(
        dest.join("installer_prefs.json"),
        serde_json::to_string_pretty(&prefs).unwrap_or_default(),
    );

    let uninst_cmd = dest.join("Uninstall-Peekaboo.cmd");
    fs::write(&uninst_cmd, build_uninstall_cmd())
        .map_err(|e| format!("Failed writing {}: {e}", uninst_cmd.display()))?;

    let target_exe = dest.join("Peekaboo.exe");
    // A missing shortcut is no reason to call a working install failed, so it only goes to the log
    let shortcut = |lnk: PathBuf, wanted: bool| {
        let _ = fs::remove_file(&lnk);
        if wanted {
            if let Err(e) = create_shortcut(&lnk, &target_exe, &dest) {
                log_setup_error(e);
            }
        }
    };
    if let Ok(up) = std::env::var("USERPROFILE") {
        // Where 1.0.0 put it, which is not the real desktop when OneDrive manages that folder
        let _ = fs::remove_file(PathBuf::from(up).join("Desktop").join("Peekaboo.lnk"));
    }
    if let Ok(desktop) = app.path().desktop_dir() {
        shortcut(desktop.join("Peekaboo.lnk"), options.desktop_shortcut);
    }
    if let Ok(ad) = std::env::var("APPDATA") {
        shortcut(
            PathBuf::from(ad).join(r"Microsoft\Windows\Start Menu\Programs\Peekaboo.lnk"),
            options.start_menu_shortcut,
        );
    }

    cleanup_duplicate_uninstall_entries();
    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    if let Ok((key, _)) = hkcu.create_subkey(UNINSTALL_REG_PATH) {
        let _ = key.set_value("DisplayName", &"Peekaboo (بيكابو)");
        let _ = key.set_value("DisplayVersion", &TARGET_VERSION);
        let _ = key.set_value("Publisher", &"Peekaboo Contributors");
        let _ = key.set_value("InstallLocation", &dest.to_string_lossy().to_string());
        let _ = key.set_value("DisplayIcon", &target_exe.to_string_lossy().to_string());
        let _ = key.set_value(
            "UninstallString",
            &format!("\"{}\"", uninst_cmd.to_string_lossy()),
        );
        let _ = key.set_value("NoModify", &1u32);
        let _ = key.set_value("NoRepair", &1u32);
    }

    if let Ok((run_key, _)) = hkcu.create_subkey(RUN_REG_PATH) {
        if options.launch_startup {
            let _ = run_key.set_value("Peekaboo", &format!("\"{}\"", target_exe.to_string_lossy()));
        } else {
            let _ = run_key.delete_value("Peekaboo");
        }
    }
    Ok(true)
}

#[tauri::command]
fn launch_installed_app(path: String) -> Result<(), String> {
    let dir = resolve_dest(&path);
    let exe = dir.join("Peekaboo.exe");
    if !exe.is_file() {
        return Err("Peekaboo.exe not found in target folder".into());
    }
    Command::new(exe)
        .current_dir(dir)
        .spawn()
        .map_err(|e| e.to_string())?;
    Ok(())
}

fn is_confined_to_temp_dir(path: &Path) -> bool {
    if path.as_os_str().is_empty()
        || path
            .components()
            .any(|c| matches!(c, std::path::Component::ParentDir))
    {
        return false;
    }
    let tmp = std::env::temp_dir();
    let tmp_norm = norm_win_path(&tmp);
    let mut existing = path.to_path_buf();
    let mut tail: Vec<std::ffi::OsString> = Vec::new();
    while !existing.exists() {
        let Some(name) = existing.file_name().map(|n| n.to_os_string()) else {
            break;
        };
        tail.push(name);
        let Some(parent) = existing.parent() else {
            break;
        };
        existing = parent.to_path_buf();
    }
    let mut resolved = if existing.exists() {
        PathBuf::from(norm_win_path(&existing))
    } else {
        path.to_path_buf()
    };
    for part in tail.into_iter().rev() {
        resolved.push(part);
    }
    norm_win_path(&resolved).starts_with(&(tmp_norm + "\\"))
}

fn run_sfx_selftest(dest: &Path, out_json: Option<&Path>) -> Result<serde_json::Value, String> {
    if !is_confined_to_temp_dir(dest) {
        return Err("sfx-selftest destination must be strictly inside %TEMP%".to_string());
    }
    if let Some(p) = out_json {
        if !is_confined_to_temp_dir(p) {
            return Err("sfx-selftest output path must be strictly inside %TEMP%".to_string());
        }
    }
    let is_upgrade = is_safe_peekaboo_install_dir(dest);
    let prev_prefs = read_saved_prefs(Some(dest));
    let exe_path = std::env::current_exe().map_err(|e| format!("current_exe failed: {e}"))?;
    install_files(&exe_path, dest, None, &AtomicBool::new(false), |_| {})?;

    let preserved_language = prev_prefs.language.unwrap_or_else(|| "ar".to_string());
    let prefs = serde_json::json!({
        "installedVersion": TARGET_VERSION,
        "language": preserved_language,
        "desktopShortcut": prev_prefs.desktop_shortcut.unwrap_or(true),
        "startMenuShortcut": prev_prefs.start_menu_shortcut.unwrap_or(true),
        "launchStartup": prev_prefs.launch_startup.unwrap_or(false),
        "destDir": dest.to_string_lossy(),
    });
    fs::write(
        dest.join("installer_prefs.json"),
        serde_json::to_string_pretty(&prefs).unwrap_or_default(),
    )
    .map_err(|e| format!("Failed writing installer_prefs.json: {e}"))?;

    let uninst_cmd = dest.join("Uninstall-Peekaboo.cmd");
    let _ = fs::write(&uninst_cmd, build_uninstall_cmd());

    let report = serde_json::json!({
        "ok": true,
        "isUpgrade": is_upgrade,
        "preservedLanguage": preserved_language,
        "hasPeekabooExe": dest.join("Peekaboo.exe").is_file(),
        "targetVersion": TARGET_VERSION,
    });
    let json_target = out_json
        .map(PathBuf::from)
        .unwrap_or_else(|| dest.join("sfx-selftest-result.json"));
    if let Some(parent) = json_target.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let _ = fs::write(
        &json_target,
        serde_json::to_string_pretty(&report).unwrap_or_default(),
    );
    Ok(report)
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let args: Vec<String> = std::env::args().collect();
    if let Some(pos) = args.iter().position(|a| a == "--sfx-selftest") {
        let dest = match args.get(pos + 1) {
            Some(s) if !s.trim().is_empty() => PathBuf::from(s.trim()),
            _ => std::env::temp_dir().join("peekaboo-install-test"),
        };
        let out_json = args.get(pos + 2).map(|s| PathBuf::from(s.trim()));
        match run_sfx_selftest(&dest, out_json.as_deref()) {
            Ok(report) => {
                println!("{report}");
                std::process::exit(0);
            }
            Err(err) => {
                let fail = serde_json::json!({ "ok": false, "error": err });
                if let Some(ref p) = out_json {
                    if is_confined_to_temp_dir(p) {
                        if let Some(parent) = p.parent() {
                            let _ = fs::create_dir_all(parent);
                        }
                        let _ = fs::write(p, fail.to_string());
                    }
                }
                eprintln!("{fail}");
                std::process::exit(1);
            }
        }
    }

    tauri::Builder::default()
        .manage(InstallerState {
            cancel_flag: Arc::new(AtomicBool::new(false)),
            running: Arc::new(AtomicBool::new(false)),
        })
        .setup(|app| {
            if let Some(win) = app.get_webview_window("main") {
                apply_native_dwm_frame(&win);
                fit_to_screen(&win);
            }
            Ok(())
        })
        .on_page_load(|webview, payload| {
            if matches!(payload.event(), tauri::webview::PageLoadEvent::Finished) {
                let win = webview.window();
                let _ = win.show();
                let _ = win.set_focus();
            }
        })
        .invoke_handler(tauri::generate_handler![
            detect_environment,
            check_disk_space,
            pick_install_dir,
            cancel_install,
            close_installer,
            log_setup_error,
            start_install,
            launch_installed_app,
        ])
        .run(tauri::generate_context!())
        .expect("error running Peekaboo Setup");
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;
    use zip::write::SimpleFileOptions;
    use zip::ZipWriter;

    fn temp_test_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "peekaboo_setup_test_{tag}_{}_{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn sfx_slice_extract_roundtrip() {
        let dir = temp_test_dir("roundtrip");
        let exe = dir.join("fake-setup.exe");
        let dest = dir.join("out");
        fs::create_dir_all(&dest).unwrap();

        let mut zip_bytes = Vec::new();
        {
            let mut zw = ZipWriter::new(Cursor::new(&mut zip_bytes));
            let opts = SimpleFileOptions::default();
            zw.start_file("Peekaboo.exe", opts).unwrap();
            zw.write_all(b"MZ-PEEKABOO-TEST").unwrap();
            // Malicious ZIP-slip entry must be skipped safely
            zw.start_file("../escaped.txt", opts).unwrap();
            zw.write_all(b"SHOULD-NOT-WRITE").unwrap();
            zw.finish().unwrap();
        }

        let stub = b"FAKE-PEEKABOO-STUB";
        let mut blob = Vec::new();
        blob.extend_from_slice(stub);
        blob.extend_from_slice(&zip_bytes);
        blob.extend_from_slice(&(stub.len() as u64).to_le_bytes());
        blob.extend_from_slice(&(zip_bytes.len() as u64).to_le_bytes());
        blob.extend_from_slice(SFX_MAGIC);
        fs::write(&exe, blob).unwrap();

        let (off, len) = detect_sfx_bounds(&exe).expect("valid SFX trailer");
        assert_eq!(off, stub.len() as u64);
        assert_eq!(len, zip_bytes.len() as u64);

        let cancel = AtomicBool::new(false);
        let mut updates = Vec::new();
        let count = extract_sfx_payload(&exe, &dest, &cancel, |p| updates.push(p))
            .expect("roundtrip SFX extraction should succeed");
        assert_eq!(count, 1);
        assert!(!updates.is_empty());
        assert_eq!(
            fs::read(dest.join("Peekaboo.exe")).unwrap(),
            b"MZ-PEEKABOO-TEST"
        );
        assert!(
            !dir.join("escaped.txt").exists(),
            "ZIP-slip entry must never escape dest"
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn sfx_corrupt_zip_returns_error() {
        let dir = temp_test_dir("corrupt");
        let exe = dir.join("bad-setup.exe");
        let dest = dir.join("out");
        fs::create_dir_all(&dest).unwrap();

        let stub = b"STUB";
        let garbage = vec![0xAAu8; 64];
        let mut blob = Vec::new();
        blob.extend_from_slice(stub);
        blob.extend_from_slice(&garbage);
        blob.extend_from_slice(&(stub.len() as u64).to_le_bytes());
        blob.extend_from_slice(&(garbage.len() as u64).to_le_bytes());
        blob.extend_from_slice(SFX_MAGIC);
        fs::write(&exe, blob).unwrap();

        let cancel = AtomicBool::new(false);
        let err = extract_sfx_payload(&exe, &dest, &cancel, |_| {}).unwrap_err();
        assert!(err.contains("ZIP") || err.contains("header"));

        let _ = fs::remove_dir_all(&dir);
    }

    /// A setup file whose payload is `entries`.
    fn fake_setup(path: &Path, entries: &[(&str, &[u8])]) {
        let mut zip_bytes = Vec::new();
        let mut zw = ZipWriter::new(Cursor::new(&mut zip_bytes));
        for (name, data) in entries {
            zw.start_file(*name, SimpleFileOptions::default()).unwrap();
            zw.write_all(data).unwrap();
        }
        zw.finish().unwrap();
        let mut blob = b"STUB".to_vec();
        blob.extend_from_slice(&zip_bytes);
        blob.extend_from_slice(&4u64.to_le_bytes());
        blob.extend_from_slice(&(zip_bytes.len() as u64).to_le_bytes());
        blob.extend_from_slice(SFX_MAGIC);
        fs::write(path, blob).unwrap();
    }

    fn write_old_install(dir: &Path) {
        fs::create_dir_all(dir).unwrap();
        for file in INSTALLED_FILES {
            fs::write(dir.join(file), b"old").unwrap();
        }
    }

    fn names_in(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    #[test]
    fn upgrade_replaces_our_files_and_keeps_everything_else() {
        let root = temp_test_dir("upgrade محمد");
        let setup = root.join("setup.exe");
        fake_setup(&setup, &[("Peekaboo.exe", b"new")]);
        let dest = root.join("Tools");
        write_old_install(&dest);
        fs::write(dest.join("thesis.docx"), b"important").unwrap();
        fs::create_dir(dest.join("photos")).unwrap();

        let cancel = AtomicBool::new(false);
        assert!(install_files(&setup, &dest, Some(&dest), &cancel, |_| {}).unwrap());
        assert_eq!(fs::read(dest.join("Peekaboo.exe")).unwrap(), b"new");
        assert_eq!(fs::read(dest.join("thesis.docx")).unwrap(), b"important");
        assert!(dest.join("photos").is_dir());
        assert!(!dest.join(STAGING_DIR).exists());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn moving_to_another_folder_removes_only_our_files_from_the_old_one() {
        let root = temp_test_dir("move");
        let setup = root.join("setup.exe");
        fake_setup(&setup, &[("Peekaboo.exe", b"new")]);
        let (shared, own, dest) = (root.join("shared"), root.join("own"), root.join("new"));
        write_old_install(&shared);
        fs::write(shared.join("notes.txt"), b"important").unwrap();
        write_old_install(&own);

        let cancel = AtomicBool::new(false);
        assert!(install_files(&setup, &dest, Some(&shared), &cancel, |_| {}).unwrap());
        assert_eq!(names_in(&shared), ["notes.txt"]);
        assert!(install_files(&setup, &dest, Some(&own), &cancel, |_| {}).unwrap());
        assert!(!own.exists());
        assert_eq!(names_in(&dest), ["Peekaboo.exe"]);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn a_failed_or_cancelled_setup_leaves_the_old_version_working() {
        let root = temp_test_dir("failed");
        let dest = root.join("Peekaboo");
        write_old_install(&dest);
        let before = names_in(&dest);
        let run = |setup: &Path, cancel: bool, dest: &Path| {
            install_files(setup, dest, None, &AtomicBool::new(cancel), |_| {})
        };

        let good = root.join("good.exe");
        fake_setup(&good, &[("Peekaboo.exe", b"new")]);
        assert!(!run(&good, true, &dest).unwrap());

        let empty = root.join("empty.exe");
        fake_setup(&empty, &[("readme.txt", b"no program")]);
        assert!(run(&empty, false, &dest).is_err());

        // Download that stopped half way: the end marker is missing
        let cut = root.join("cut.exe");
        let bytes = fs::read(&good).unwrap();
        fs::write(&cut, &bytes[..bytes.len() - 10]).unwrap();
        assert!(run(&cut, false, &dest).is_err());

        // One flipped byte in the program
        let damaged = root.join("damaged.exe");
        let mut bytes = bytes;
        let at = bytes.windows(3).position(|w| w == b"new").unwrap_or(4 + 30 + 12);
        bytes[at] ^= 0xFF;
        fs::write(&damaged, bytes).unwrap();
        assert!(run(&damaged, false, &dest).is_err());

        assert_eq!(names_in(&dest), before);
        assert_eq!(fs::read(dest.join("Peekaboo.exe")).unwrap(), b"old");

        // Nothing is left of a folder that did not exist before
        let fresh = root.join("Fresh");
        assert!(run(&empty, false, &fresh).is_err());
        assert!(!fresh.exists());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn typed_folders_are_checked() {
        let appdata = Path::new(r"C:\Users\Demo\AppData\Roaming\Peekaboo");
        let ok = |p: &str| check_dest(&resolve_dest(p), Some(appdata), false).is_ok();
        assert!(ok(r"C:\Users\Demo\AppData\Local\Peekaboo"));
        assert!(ok(r"D:\برامج\بيكابو"));
        assert!(ok(r"C:\Users\Tom & Jerry\AppData\Local\Peekaboo"));
        for bad in [
            "Peekaboo",
            r"..\Peekaboo",
            r"\Peekaboo",
            r"C:\",
            "C:",
            r"%USERPROFILE%\Apps",
            r"C:\Users\Demo\AppData\Roaming\Peekaboo",
            r"C:\Users\Demo\AppData\Roaming",
        ] {
            assert!(!ok(bad), "accepted {bad}");
        }
        assert_eq!(resolve_dest(" "), expand_default_dir());
        assert_eq!(resolve_dest(DEFAULT_DIR_TEXT), expand_default_dir());
        let arabic = check_dest(Path::new("Peekaboo"), None, true).unwrap_err();
        assert!(arabic.starts_with("اكتب"));
    }

    #[test]
    fn other_products_in_the_app_list_are_left_alone() {
        assert!(is_our_uninstall_entry("Peekaboo (بيكابو)", "Peekaboo Contributors"));
        assert!(is_our_uninstall_entry("Peekaboo", "peekaboo")); // Tauri's own NSIS bundle
        assert!(!is_our_uninstall_entry("Peekaboo Photo Viewer", "Contoso"));
        assert!(!is_our_uninstall_entry("Peekaboo", ""));
        assert!(!is_our_uninstall_entry("Toys for peekaboo", "Peekaboo Toys"));
    }

    #[test]
    fn shortcut_works_in_folders_with_any_letters() {
        let root = temp_test_dir("lnk");
        for name in ["Plain Dir", "محمد", "日本語", "O’Brien & Söhne"] {
            let dir = root.join(name).join("Peekaboo");
            fs::create_dir_all(&dir).unwrap();
            let exe = dir.join("Peekaboo.exe");
            fs::write(&exe, b"MZ").unwrap();
            let lnk = dir.join("Peekaboo.lnk");
            create_shortcut(&lnk, &exe, &dir).unwrap();
            let raw = fs::read(&lnk).unwrap();
            let wide: Vec<u8> = name.encode_utf16().flat_map(u16::to_le_bytes).collect();
            assert!(raw.windows(wide.len()).any(|w| w == wide), "{name} is not in the shortcut");
        }
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn text_from_powershell_keeps_arabic_letters() {
        let out = powershell()
            .env("PKB_INITIAL", r"D:\برامج\日本 ’x’")
            .args(["-NoProfile", "-NonInteractive", "-Command"])
            .arg("[Console]::OutputEncoding = New-Object Text.UTF8Encoding $false; [Console]::Out.Write($env:PKB_INITIAL)")
            .output()
            .unwrap();
        assert_eq!(String::from_utf8(out.stdout).unwrap(), r"D:\برامج\日本 ’x’");
    }

    #[test]
    fn stopping_only_ends_copies_from_the_given_folder() {
        let root = temp_test_dir("stop محمد");
        let ping = PathBuf::from(std::env::var_os("SystemRoot").unwrap()).join(r"System32\PING.EXE");
        let start = |folder: &str| {
            let dir = root.join(folder);
            fs::create_dir_all(&dir).unwrap();
            fs::copy(&ping, dir.join("Peekaboo.exe")).unwrap();
            let child = Command::new(dir.join("Peekaboo.exe"))
                .args(["-n", "60", "127.0.0.1"])
                .stdout(std::process::Stdio::null())
                .creation_flags(CREATE_NO_WINDOW)
                .spawn()
                .unwrap();
            (dir, child)
        };
        let (dir, mut ours) = start("Peekaboo");
        let (_, mut other) = start("Peekaboo 2");
        std::thread::sleep(std::time::Duration::from_millis(300));
        stop_running_peekaboo(&[&dir]);
        let ours_ended = ours.try_wait().unwrap().is_some();
        let other_ended = other.try_wait().unwrap().is_some();
        let _ = ours.kill();
        let _ = other.kill();
        let _ = other.wait();
        assert!(ours_ended && !other_ended, "ours={ours_ended} other={other_ended}");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn safe_guard_rejects_unrelated_directories() {
        let root = temp_test_dir("unrelated");
        let random_dir = root.join("MyDocuments");
        fs::create_dir_all(&random_dir).unwrap();
        fs::write(random_dir.join("notes.txt"), b"important").unwrap();
        assert!(!is_safe_peekaboo_install_dir(&random_dir));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn target_version_matches_root_package_json() {
        assert!(!TARGET_VERSION.is_empty());
        let pkg_raw = fs::read_to_string(Path::new("../../package.json")).unwrap();
        let pkg: serde_json::Value = serde_json::from_str(&pkg_raw).unwrap();
        assert_eq!(TARGET_VERSION, pkg["version"].as_str().unwrap());
    }

    #[test]
    fn saved_prefs_round_trip() {
        let root = temp_test_dir("saved_prefs");
        fs::write(
            root.join("installer_prefs.json"),
            r#"{"installedVersion":"1.0.0","language":"en","desktopShortcut":false,"startMenuShortcut":true,"launchStartup":true}"#,
        )
        .unwrap();
        let p = read_saved_prefs(Some(&root));
        assert_eq!(p.installed_version.as_deref(), Some("1.0.0"));
        assert_eq!(p.language.as_deref(), Some("en"));
        assert_eq!(p.desktop_shortcut, Some(false));
        assert_eq!(p.start_menu_shortcut, Some(true));
        assert_eq!(p.launch_startup, Some(true));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn sfx_selftest_rejects_outside_temp_dir() {
        assert!(!is_confined_to_temp_dir(&expand_default_dir()));
        assert!(!is_confined_to_temp_dir(Path::new(r"C:\Windows\Peekaboo")));
        assert!(!is_confined_to_temp_dir(
            &std::env::temp_dir().join(r"..\Peekaboo")
        ));
        assert!(is_confined_to_temp_dir(
            &std::env::temp_dir().join("peekaboo-install-test")
        ));
    }

    #[test]
    fn clean_install_removes_only_named_peekaboo_user_data_dir() {
        let root = temp_test_dir("clean_userdata");
        let peekaboo_appdata = root.join("Peekaboo");
        let other_dir = root.join("OtherApp");
        fs::create_dir_all(&peekaboo_appdata).unwrap();
        fs::write(peekaboo_appdata.join("settings.json"), b"{}").unwrap();
        fs::create_dir_all(&other_dir).unwrap();
        fs::write(other_dir.join("keep.txt"), b"ok").unwrap();

        assert!(cleanup_user_data_for_clean_install(&other_dir).is_err());
        assert!(other_dir.join("keep.txt").is_file());

        cleanup_user_data_for_clean_install(&peekaboo_appdata).unwrap();
        assert!(!peekaboo_appdata.exists());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn uninstall_script_is_ascii_and_never_wipes_a_folder_of_the_user() {
        let script = build_uninstall_cmd();
        assert!(script.is_ascii(), "cmd would misread other letters");
        assert!(script.contains(r"HKCU\Software\Microsoft\Windows\CurrentVersion\Uninstall\Peekaboo"));
        assert!(script.contains(r#"CurrentVersion\Run" /v "Peekaboo""#));
        assert!(script.contains("--quit"), "brightness is only restored by a normal exit");
        assert!(!script.contains(r"APPDATA%\Peekaboo"), "settings are kept");
        for line in script.lines().filter(|l| l.contains("rmdir /S")) {
            assert!(line.contains(r#""%LOCALAPPDATA%\app.peekaboo.dimmer""#), "{line}");
        }
    }

    /// Runs the real script with registry, desktop and profile pointing into a temp folder.
    #[test]
    fn uninstall_removes_the_app_and_nothing_else() {
        let root = temp_test_dir("uninstall");
        let system = PathBuf::from(std::env::var_os("SystemRoot").unwrap()).join("System32");
        let test_key = format!(r"Software\PeekabooSetupTest_{}", std::process::id());
        let script = build_uninstall_cmd()
            .replace(r"Software\Microsoft\Windows\CurrentVersion", &test_key)
            .replace("[Environment]::GetFolderPath('Desktop')", "$env:USERPROFILE");
        assert_eq!(script.matches(&test_key).count(), 2);
        assert!(!script.contains("GetFolderPath"));

        for (i, name) in ["Peekaboo", "محمد", "A & B ^ (x) !y! 100% 日本"].iter().enumerate() {
            let profile = root.join(format!("profile{i}"));
            let dir = root.join(name);
            let start_menu = profile.join(r"Roaming\Microsoft\Windows\Start Menu\Programs");
            let cache = profile.join(r"Local\app.peekaboo.dimmer\EBWebView");
            let settings = profile.join(r"Roaming\Peekaboo\settings.json");
            for d in [&dir, &start_menu, &cache, &profile.join("Desktop"), settings.parent().unwrap()] {
                fs::create_dir_all(d).unwrap();
            }
            write_old_install(&dir);
            // A harmless program that ends by itself
            fs::copy(system.join("HOSTNAME.EXE"), dir.join("Peekaboo.exe")).unwrap();
            fs::write(dir.join("Uninstall-Peekaboo.cmd"), &script).unwrap();
            let shortcuts = [
                start_menu.join("Peekaboo.lnk"),
                profile.join(r"Desktop\Peekaboo.lnk"),
                profile.join("Peekaboo.lnk"),
            ];
            for lnk in &shortcuts {
                fs::write(lnk, b"x").unwrap();
            }
            fs::write(&settings, b"{}").unwrap();
            let keep_folder = i == 1;
            if keep_folder {
                fs::write(dir.join("thesis.docx"), b"important").unwrap();
            }

            Command::new(dir.join("Uninstall-Peekaboo.cmd"))
                .env("USERPROFILE", &profile)
                .env("APPDATA", profile.join("Roaming"))
                .env("LOCALAPPDATA", profile.join("Local"))
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .creation_flags(CREATE_NO_WINDOW)
                .status()
                .unwrap();

            if keep_folder {
                assert_eq!(names_in(&dir), ["thesis.docx"]);
            } else {
                assert!(!dir.exists(), "{name}: left {:?}", names_in(&dir));
            }
            for lnk in &shortcuts {
                assert!(!lnk.exists(), "{name}: {} is still there", lnk.display());
            }
            assert!(!cache.exists());
            assert!(settings.is_file(), "{name}: settings were deleted");
        }
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn rejects_appdata_peekaboo_and_subdirs_as_dest_dir() {
        let appdata = Path::new(r"C:\Users\Demo\AppData\Roaming\Peekaboo");
        assert!(is_overlapping_appdata_dir(appdata, appdata));
        assert!(is_overlapping_appdata_dir(
            Path::new(r"C:\Users\Demo\AppData\Roaming\Peekaboo\bin"),
            appdata
        ));
        assert!(is_overlapping_appdata_dir(
            Path::new(r"C:\Users\Demo\AppData\Roaming"),
            appdata
        ));
        assert!(!is_overlapping_appdata_dir(
            Path::new(r"C:\Users\Demo\AppData\Local\Peekaboo"),
            appdata
        ));
    }
}
