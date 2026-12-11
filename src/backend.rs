use crate::models::{
    AgentActivityEvent, ContainerEnginePreference, ContainerItem, DisplaySizing, HostCapabilities,
    LibraryStore, RemoteComputer, RemoteConnectionState, RemoteTransport, ScriptLanguage,
    ScriptRun, ScriptRunStatus, VmConfig, VmPhase,
};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::fs::{self, OpenOptions};
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use uuid::Uuid;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VmRuntimeMeta {
    pub vm_id: String,
    pub pid: u32,
    pub qmp_socket: String,
    pub log_path: String,
    pub ssh_port: u16,
    pub paused: bool,
    pub started_at: DateTime<Utc>,
    #[serde(default)]
    pub screen_width: u32,
    #[serde(default)]
    pub screen_height: u32,
}

fn find_binary(name: &str, preferred: &[&str]) -> Option<PathBuf> {
    // When running inside a bundled AppImage, prefer bundled binaries in $APPDIR/usr/bin first.
    if let Ok(appdir) = std::env::var("APPDIR") {
        if !appdir.is_empty() {
            let bundled = PathBuf::from(&appdir).join("usr/bin").join(name);
            if bundled.is_file() {
                return Some(bundled);
            }
        }
    }
    for p in preferred {
        let pb = PathBuf::from(p);
        if pb.is_file() {
            return Some(pb);
        }
    }
    if let Ok(path_var) = std::env::var("PATH") {
        for dir in std::env::split_paths(&path_var) {
            let candidate = dir.join(name);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

fn read_host_memory_mb() -> (u64, u64) {
    let mut total_kb = 0u64;
    let mut avail_kb = 0u64;
    if let Ok(contents) = fs::read_to_string("/proc/meminfo") {
        for line in contents.lines() {
            if let Some(rest) = line.strip_prefix("MemTotal:") {
                if let Some(num) = rest.split_whitespace().next() {
                    total_kb = num.parse().unwrap_or(0);
                }
            } else if let Some(rest) = line.strip_prefix("MemAvailable:") {
                if let Some(num) = rest.split_whitespace().next() {
                    avail_kb = num.parse().unwrap_or(0);
                }
            }
        }
    }
    (total_kb / 1024, avail_kb / 1024)
}

pub fn detect_host_capabilities() -> HostCapabilities {
    let qemu_path = find_binary("qemu-system-x86_64", &["/usr/bin/qemu-system-x86_64"]);
    let qemu_img_path = find_binary("qemu-img", &["/usr/bin/qemu-img", "/bin/qemu-img"]);
    let docker_path = find_binary("docker", &["/usr/bin/docker"]);
    let podman_path = find_binary("podman", &["/usr/bin/podman"]);
    let ssh_path = find_binary("ssh", &["/usr/bin/ssh"]);

    let kvm_available = Path::new("/dev/kvm").exists()
        && OpenOptions::new()
            .read(true)
            .write(true)
            .open("/dev/kvm")
            .is_ok();

    let host_cpus = std::thread::available_parallelism()
        .map(|n| n.get() as u32)
        .unwrap_or(4);
    let (host_ram_total_mb, host_ram_avail_mb) = read_host_memory_mb();

    let data_dir = dirs::data_local_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("vm-studio");
    let _ = fs::create_dir_all(data_dir.join("VMs"));
    let _ = fs::create_dir_all(data_dir.join("runtime"));
    let _ = fs::create_dir_all(data_dir.join("shared"));

    // When running from an AppImage, use the permanent $APPIMAGE path instead of the
    // ephemeral /tmp/.mount_* path so MCP agent registrations survive restarts.
    let exe_path = std::env::var("APPIMAGE")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            std::env::current_exe().unwrap_or_else(|_| PathBuf::from("vm-studio"))
        });

    HostCapabilities {
        qemu_path,
        qemu_img_path,
        docker_path,
        podman_path,
        ssh_path,
        kvm_available,
        host_cpus,
        host_ram_total_mb,
        host_ram_avail_mb,
        data_dir,
        exe_path,
    }
}

pub fn library_path(data_dir: &Path) -> PathBuf {
    data_dir.join("library.json")
}

pub fn runtime_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("runtime")
}

/// Ensures Unix domain socket paths stay well under Linux's 108-byte `sun_path` limit.
fn socket_dir(data_dir: &Path) -> PathBuf {
    let rt = runtime_dir(data_dir);
    let probe = rt.join("0123456789abcdef-console.sock");
    if probe.as_os_str().len() <= 96 {
        return rt;
    }
    let user_key = std::env::var("USER").unwrap_or_else(|_| "user".to_string());
    let fallback = PathBuf::from(format!("/tmp/vm-studio-sock-{}", user_key));
    let _ = fs::create_dir_all(&fallback);
    let _ = fs::set_permissions(&fallback, fs::Permissions::from_mode(0o700));
    fallback
}

/// Stable short key for socket filenames so long VM IDs never exceed `sun_path`.
fn short_sock_key(vm_id: &str) -> String {
    if vm_id.len() <= 24 && vm_id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_') {
        return vm_id.to_string();
    }
    // Simple deterministic FNV-1a 64-bit hash
    let mut h: u64 = 0xcbf29ce484222325;
    for b in vm_id.as_bytes() {
        h ^= *b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    format!("vm-{:016x}", h)
}

pub fn runtime_meta_path(data_dir: &Path, vm_id: &str) -> PathBuf {
    runtime_dir(data_dir).join(format!("{}.json", vm_id))
}

pub fn qmp_socket_path(data_dir: &Path, vm_id: &str) -> PathBuf {
    socket_dir(data_dir).join(format!("{}.qmp", short_sock_key(vm_id)))
}

pub fn vm_log_path(data_dir: &Path, vm_id: &str) -> PathBuf {
    runtime_dir(data_dir).join(format!("{}.log", vm_id))
}

pub fn agent_socket_path(data_dir: &Path, vm_id: &str) -> PathBuf {
    socket_dir(data_dir).join(format!("{}-agent.sock", short_sock_key(vm_id)))
}

pub fn console_socket_path(data_dir: &Path, vm_id: &str) -> PathBuf {
    socket_dir(data_dir).join(format!("{}-console.sock", short_sock_key(vm_id)))
}

pub fn console_log_path(data_dir: &Path, vm_id: &str) -> PathBuf {
    runtime_dir(data_dir).join(format!("{}-console.log", vm_id))
}

pub fn state_file_path(data_dir: &Path, vm_id: &str) -> PathBuf {
    runtime_dir(data_dir).join(format!("{}-state.qemu", vm_id))
}

pub fn efi_vars_path(data_dir: &Path, vm_id: &str) -> PathBuf {
    runtime_dir(data_dir).join(format!("{}-efi-vars.fd", vm_id))
}

pub fn has_suspended_state(data_dir: &Path, vm_id: &str) -> bool {
    state_file_path(data_dir, vm_id).is_file()
}

pub fn activity_log_path(data_dir: &Path) -> PathBuf {
    data_dir.join("agent-activity.jsonl")
}

pub fn library_mtime(data_dir: &Path) -> Option<SystemTime> {
    fs::metadata(library_path(data_dir)).ok()?.modified().ok()
}

/// Lightweight cross-process lockfile guard for serializing writes to `library.json`.
struct LibraryLock {
    path: PathBuf,
}

impl LibraryLock {
    fn acquire(data_dir: &Path) -> Option<Self> {
        let _ = fs::create_dir_all(data_dir);
        let lock_path = data_dir.join("library.lock");
        for _ in 0..40 {
            match OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&lock_path)
            {
                Ok(mut f) => {
                    let _ = writeln!(f, "{}", std::process::id());
                    return Some(Self { path: lock_path });
                }
                Err(_) => {
                    // Clear stale lock older than 15 seconds
                    if let Ok(meta) = fs::metadata(&lock_path) {
                        if let Ok(modified) = meta.modified() {
                            if modified.elapsed().unwrap_or_default() > Duration::from_secs(15) {
                                let _ = fs::remove_file(&lock_path);
                                continue;
                            }
                        }
                    }
                    thread::sleep(Duration::from_millis(25));
                }
            }
        }
        None
    }
}

impl Drop for LibraryLock {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

/// Loads `library.json` safely. Never overwrites a corrupt existing file; backs it up instead.
pub fn load_library(caps: &HostCapabilities) -> LibraryStore {
    load_library_from_dir(&caps.data_dir)
}

pub fn load_library_from_dir(data_dir: &Path) -> LibraryStore {
    let path = library_path(data_dir);
    if !path.exists() {
        let store = LibraryStore::empty_defaults(data_dir);
        let _ = save_library(data_dir, &store);
        return store;
    }

    // Retry briefly in case another process is mid-save
    for attempt in 0..3 {
        if let Ok(raw) = fs::read_to_string(&path) {
            if let Ok(mut store) = serde_json::from_str::<LibraryStore>(&raw) {
                for comp in &mut store.remote_computers {
                    comp.state = RemoteConnectionState::Disconnected;
                    comp.host_info = None;
                }
                if store.strip_legacy_dummy_data() {
                    let _ = save_library(data_dir, &store);
                }
                return store;
            }
        }
        if attempt < 2 {
            thread::sleep(Duration::from_millis(30));
        }
    }

    // Preserve the unreadable/corrupt file so user data is never silently destroyed
    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let backup = data_dir.join(format!("library.json.corrupt.{}", ts));
    let _ = fs::copy(&path, &backup);
    LibraryStore::empty_defaults(data_dir)
}

pub fn save_library(data_dir: &Path, store: &LibraryStore) -> Result<(), String> {
    fs::create_dir_all(data_dir).map_err(|e| e.to_string())?;
    let _lock = LibraryLock::acquire(data_dir);
    let json = serde_json::to_string_pretty(store).map_err(|e| e.to_string())?;
    let tmp = data_dir.join(format!(
        "library.json.{}.{}.tmp",
        std::process::id(),
        &Uuid::new_v4().to_string()[..8]
    ));
    let mut f = fs::File::create(&tmp).map_err(|e| e.to_string())?;
    f.write_all(json.as_bytes()).map_err(|e| e.to_string())?;
    let _ = f.sync_all();
    drop(f);
    fs::rename(&tmp, library_path(data_dir)).map_err(|e| {
        let _ = fs::remove_file(&tmp);
        e.to_string()
    })
}

pub fn append_activity(data_dir: &Path, event: &AgentActivityEvent) {
    let _ = fs::create_dir_all(data_dir);
    if let Ok(line) = serde_json::to_string(event) {
        if let Ok(mut f) = OpenOptions::new()
            .create(true)
            .append(true)
            .open(activity_log_path(data_dir))
        {
            let _ = writeln!(f, "{}", line);
        }
    }
}

/// Reads at most the last `max_bytes` from a file using `SeekFrom::End` so large logs stay O(1).
pub fn read_file_tail_bytes(path: &Path, max_bytes: usize) -> Option<Vec<u8>> {
    let mut file = fs::File::open(path).ok()?;
    let len = file.metadata().ok()?.len();
    if len == 0 || max_bytes == 0 {
        return Some(Vec::new());
    }
    let to_read = (len.min(max_bytes as u64)) as usize;
    if len > max_bytes as u64 {
        file.seek(SeekFrom::End(-(to_read as i64))).ok()?;
    }
    let mut buf = Vec::with_capacity(to_read);
    file.read_to_end(&mut buf).ok()?;
    Some(buf)
}

/// Returns `(mtime, byte_len)` for `activity.jsonl` so callers can skip re-reading unchanged logs.
pub fn activity_file_stamp(data_dir: &Path) -> Option<(SystemTime, u64)> {
    let meta = fs::metadata(activity_log_path(data_dir)).ok()?;
    Some((meta.modified().ok()?, meta.len()))
}

pub fn load_recent_activity(data_dir: &Path, limit: usize) -> Vec<AgentActivityEvent> {
    let Some(bytes) = read_file_tail_bytes(&activity_log_path(data_dir), 128 * 1024) else {
        return Vec::new();
    };
    let raw = String::from_utf8_lossy(&bytes);
    let mut items: Vec<AgentActivityEvent> = raw
        .lines()
        .rev()
        .filter_map(|l| serde_json::from_str::<AgentActivityEvent>(l).ok())
        .take(limit)
        .collect();
    items.shrink_to_fit();
    items
}

pub fn default_data_dir() -> PathBuf {
    dirs::data_local_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("vm-studio")
}

pub fn app_logs_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("logs")
}

pub fn app_log_path(data_dir: &Path) -> PathBuf {
    app_logs_dir(data_dir).join("vm-studio.log")
}

pub fn app_log_stamp(data_dir: &Path) -> Option<(SystemTime, u64)> {
    let meta = fs::metadata(app_log_path(data_dir)).ok()?;
    Some((meta.modified().ok()?, meta.len()))
}

/// Appends a structured diagnostic log entry to `<data_dir>/logs/vm-studio.log` with automatic
/// 5 MiB rotation so long-running real-world sessions never exhaust disk space.
pub fn append_app_log(data_dir: &Path, level: &str, scope: &str, message: &str) {
    let dir = app_logs_dir(data_dir);
    let _ = fs::create_dir_all(&dir);
    let path = app_log_path(data_dir);
    if let Ok(meta) = fs::metadata(&path) {
        if meta.len() >= 5 * 1024 * 1024 {
            let rotated = dir.join("vm-studio.log.1");
            let _ = fs::rename(&path, &rotated);
        }
    }
    let ts = Utc::now().format("%Y-%m-%d %H:%M:%S");
    let clean_msg = message.replace(['\r', '\n'], " ");
    let line = format!("[{}] [{}] [{}] {}", ts, level, scope, clean_msg);
    if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(&path) {
        let _ = writeln!(f, "{}", line);
    }
    if level == "ERROR" || level == "WARN" || level == "PANIC" {
        eprintln!("{}", line);
    }
}

pub fn read_app_log_tail(data_dir: &Path, max_lines: usize) -> Vec<String> {
    let Some(bytes) = read_file_tail_bytes(&app_log_path(data_dir), 256 * 1024) else {
        return Vec::new();
    };
    let raw = String::from_utf8_lossy(&bytes);
    let mut lines: Vec<String> = raw
        .lines()
        .rev()
        .take(max_lines)
        .map(|s| s.to_string())
        .collect();
    lines.reverse();
    lines
}

pub fn clear_app_log(data_dir: &Path) -> Result<(), String> {
    let path = app_log_path(data_dir);
    if path.exists() {
        fs::write(&path, "").map_err(|e| format!("Failed clearing log file: {}", e))?;
    }
    append_app_log(data_dir, "INFO", "logs", "Log file cleared by user.");
    Ok(())
}

/// Exports a single timestamped diagnostics report (host capabilities, VMs, and recent app logs).
pub fn export_diagnostics_bundle(
    caps: &HostCapabilities,
    store: &LibraryStore,
) -> Result<PathBuf, String> {
    let dir = app_logs_dir(&caps.data_dir);
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let ts = Utc::now().format("%Y%m%d-%H%M%S");
    let out_path = dir.join(format!("vm-studio-diagnostics-{}.txt", ts));

    let mut report = String::new();
    report.push_str("=== VM Studio Diagnostics Report ===\n");
    report.push_str(&format!("Generated: {}\n", Utc::now().to_rfc3339()));
    report.push_str(&format!("Version:   {}\n", env!("CARGO_PKG_VERSION")));
    report.push_str(&format!("Exe:       {}\n", caps.exe_path.display()));
    if let Ok(ai) = std::env::var("APPIMAGE") {
        report.push_str(&format!("AppImage:  {}\n", ai));
    }
    report.push_str(&format!("Data dir:  {}\n", caps.data_dir.display()));
    report.push_str(&format!(
        "Host:      {} CPUs, {} MB RAM free / {} MB total, KVM={}\n",
        caps.host_cpus, caps.host_ram_avail_mb, caps.host_ram_total_mb, caps.kvm_available
    ));
    report.push_str(&format!(
        "Binaries:  qemu={:?}, qemu-img={:?}, docker={:?}, podman={:?}\n",
        caps.qemu_path, caps.qemu_img_path, caps.docker_path, caps.podman_path
    ));
    report.push_str(&format!(
        "Library:   {} VMs, {} Remote Computers, {} Hub Scripts\n\n",
        store.vms.len(),
        store.remote_computers.len(),
        store.scripts.len()
    ));

    report.push_str("--- Recent App Logs (last 500 lines) ---\n");
    for line in read_app_log_tail(&caps.data_dir, 500) {
        report.push_str(&line);
        report.push('\n');
    }

    fs::write(&out_path, report).map_err(|e| format!("Failed writing diagnostics: {}", e))?;
    append_app_log(
        &caps.data_dir,
        "INFO",
        "logs",
        &format!("Exported diagnostics bundle to {}", out_path.display()),
    );
    Ok(out_path)
}

pub fn next_free_ssh_port(vms: &[VmConfig]) -> u16 {
    let mut used = HashSet::new();
    for v in vms {
        if v.ssh_host_port > 0 {
            used.insert(v.ssh_host_port);
        }
        for pf in &v.port_forwards {
            used.insert(pf.host_port);
        }
    }
    for port in 2222u16..=65534u16 {
        if !used.contains(&port) {
            return port;
        }
    }
    2222
}

pub fn is_pid_alive(pid: u32) -> bool {
    if pid == 0 {
        return false;
    }
    let proc_dir = PathBuf::from(format!("/proc/{}", pid));
    if !proc_dir.exists() {
        return false;
    }
    if let Ok(stat) = fs::read_to_string(proc_dir.join("stat")) {
        if let Some(rparen) = stat.rfind(')') {
            let after = stat[rparen + 1..].trim();
            if after.starts_with('Z') {
                return false;
            }
        }
    }
    true
}

pub fn load_runtime_meta(data_dir: &Path, vm_id: &str) -> Option<VmRuntimeMeta> {
    let path = runtime_meta_path(data_dir, vm_id);
    let raw = fs::read_to_string(&path).ok()?;
    let meta: VmRuntimeMeta = serde_json::from_str(&raw).ok()?;
    if is_pid_alive(meta.pid) {
        Some(meta)
    } else {
        let _ = fs::remove_file(&path);
        let _ = fs::remove_file(&meta.qmp_socket);
        None
    }
}

pub fn save_runtime_meta(data_dir: &Path, meta: &VmRuntimeMeta) -> Result<(), String> {
    fs::create_dir_all(runtime_dir(data_dir)).map_err(|e| e.to_string())?;
    let json = serde_json::to_string_pretty(meta).map_err(|e| e.to_string())?;
    let target = runtime_meta_path(data_dir, &meta.vm_id);
    let tmp = runtime_dir(data_dir).join(format!(
        "{}.{}.json.tmp",
        meta.vm_id,
        &Uuid::new_v4().to_string()[..6]
    ));
    fs::write(&tmp, json).map_err(|e| e.to_string())?;
    fs::rename(&tmp, &target).map_err(|e| {
        let _ = fs::remove_file(&tmp);
        e.to_string()
    })
}

pub fn remove_runtime_meta(data_dir: &Path, vm_id: &str) {
    let _ = fs::remove_file(runtime_meta_path(data_dir, vm_id));
    let _ = fs::remove_file(qmp_socket_path(data_dir, vm_id));
    let _ = fs::remove_file(agent_socket_path(data_dir, vm_id));
    let _ = fs::remove_file(console_socket_path(data_dir, vm_id));
}

/// Stops the VM if running, deletes runtime artifacts, and moves its disk image to FreeDesktop Trash (or removes it).
pub fn delete_vm_files(caps: &HostCapabilities, vm: &VmConfig) -> Result<String, String> {
    let _ = stop_vm_process(caps, &vm.id, true);
    remove_runtime_meta(&caps.data_dir, &vm.id);
    let _ = fs::remove_file(vm_log_path(&caps.data_dir, &vm.id));
    let _ = fs::remove_file(console_log_path(&caps.data_dir, &vm.id));
    let _ = fs::remove_file(state_file_path(&caps.data_dir, &vm.id));
    let _ = fs::remove_file(efi_vars_path(&caps.data_dir, &vm.id));
    let rt = runtime_dir(&caps.data_dir);
    let _ = fs::remove_file(rt.join(format!("{}-shot.png", vm.id)));
    let _ = fs::remove_file(rt.join(format!("{}-live.ppm", vm.id)));
    let _ = fs::remove_file(rt.join(format!("{}-screen.ppm", vm.id)));

    let disk = Path::new(&vm.disk_path);
    if !disk.exists() {
        return Ok(format!("Deleted VM \"{}\".", vm.name));
    }

    if move_file_to_trash(disk).is_ok() {
        Ok(format!("Moved \"{}\" and its disk image to Trash.", vm.name))
    } else {
        fs::remove_file(disk)
            .map_err(|e| format!("Removed VM entry, but failed deleting disk {}: {}", vm.disk_path, e))?;
        Ok(format!("Deleted \"{}\" and removed its disk image.", vm.name))
    }
}

fn move_file_to_trash(path: &Path) -> Result<(), String> {
    let data_home = dirs::data_local_dir().ok_or_else(|| "No local data dir".to_string())?;
    let trash_files = data_home.join("Trash/files");
    let trash_info = data_home.join("Trash/info");
    fs::create_dir_all(&trash_files).map_err(|e| e.to_string())?;
    fs::create_dir_all(&trash_info).map_err(|e| e.to_string())?;

    let base_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| "Invalid filename".to_string())?;
    let mut dest_name = base_name.to_string();
    let mut dest = trash_files.join(&dest_name);
    if dest.exists() {
        dest_name = format!("{}-{}", &Uuid::new_v4().to_string()[..6], base_name);
        dest = trash_files.join(&dest_name);
    }

    let abs_path = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let info_content = format!(
        "[Trash Info]\nPath={}\nDeletionDate={}\n",
        abs_path.display(),
        Utc::now().format("%Y-%m-%dT%H:%M:%S")
    );
    let info_path = trash_info.join(format!("{}.trashinfo", dest_name));
    fs::write(&info_path, info_content).map_err(|e| e.to_string())?;

    if let Err(e) = fs::rename(path, &dest) {
        let _ = fs::remove_file(&info_path);
        return Err(e.to_string());
    }
    Ok(())
}

pub fn format_bytes(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = KB * 1024.0;
    const GB: f64 = MB * 1024.0;
    let b = bytes as f64;
    if b >= GB {
        format!("{:.2} GB", b / GB)
    } else if b >= MB {
        format!("{:.1} MB", b / MB)
    } else if b >= KB {
        format!("{:.0} KB", b / KB)
    } else {
        format!("{} B", bytes)
    }
}

pub fn disk_file_size(path: &str) -> Option<u64> {
    fs::metadata(path).ok().map(|m| m.len())
}

#[derive(Debug, Clone)]
pub struct LocalIsoInfo {
    pub name: String,
    pub path: String,
    pub size_bytes: u64,
}

/// Scans common folders (~/Downloads, ~/ISOs, data_dir/ISOs) for Linux/OS ISO images.
pub fn discover_local_isos(data_dir: &Path) -> Vec<LocalIsoInfo> {
    let mut dirs_to_scan = Vec::new();
    if let Some(dl) = dirs::download_dir() {
        dirs_to_scan.push(dl);
    }
    if let Some(home) = dirs::home_dir() {
        dirs_to_scan.push(home.join("ISOs"));
        dirs_to_scan.push(home.join("isos"));
    }
    dirs_to_scan.push(data_dir.join("ISOs"));

    let mut found = Vec::new();
    let mut seen = HashSet::new();

    for dir in dirs_to_scan {
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_file() {
                continue;
            }
            let ext = path
                .extension()
                .and_then(|e| e.to_str())
                .map(|s| s.to_ascii_lowercase())
                .unwrap_or_default();
            if ext != "iso" && ext != "img" {
                continue;
            }
            let path_str = path.to_string_lossy().to_string();
            if !seen.insert(path_str.clone()) {
                continue;
            }
            let name = path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("image.iso")
                .to_string();
            let size_bytes = entry.metadata().map(|m| m.len()).unwrap_or(0);
            found.push(LocalIsoInfo {
                name,
                path: path_str,
                size_bytes,
            });
        }
    }

    found.sort_by_key(|a| a.name.to_lowercase());
    found
}

/// Opens a native Linux file dialog (zenity or kdialog) to choose an ISO image file.
pub fn pick_iso_file() -> Option<String> {
    let start_dir = dirs::download_dir()
        .or_else(dirs::home_dir)
        .unwrap_or_else(|| PathBuf::from("/"));

    if let Some(zenity) = find_binary("zenity", &["/usr/bin/zenity"]) {
        let filename_arg = format!("{}/", start_dir.display());
        if let Ok(out) = Command::new(zenity)
            .args([
                "--file-selection",
                "--title=Choose OS ISO Image",
                "--filename",
                &filename_arg,
                "--file-filter=ISO / Disk Images (*.iso *.ISO *.img) | *.iso *.ISO *.img",
                "--file-filter=All Files | *",
            ])
            .output()
        {
            if out.status.success() {
                let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
                if !s.is_empty() {
                    return Some(s);
                }
            }
            return None;
        }
    }

    if let Some(kdialog) = find_binary("kdialog", &["/usr/bin/kdialog"]) {
        if let Ok(out) = Command::new(kdialog)
            .args([
                "--getopenfilename",
                &start_dir.to_string_lossy(),
                "*.iso *.ISO *.img|ISO / Disk Images",
            ])
            .output()
        {
            if out.status.success() {
                let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
                if !s.is_empty() {
                    return Some(s);
                }
            }
        }
    }

    None
}

/// Derives a friendly VM name and guest OS preset from any ISO filename.
pub fn infer_vm_from_iso(iso_path: &str) -> (String, crate::models::GuestOs) {
    let stem = Path::new(iso_path)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("Linux VM");
    let lower = stem.to_lowercase();
    let guest = if lower.contains("alpine") {
        crate::models::GuestOs::AlpineLinux
    } else if lower.contains("ubuntu") && lower.contains("server") {
        crate::models::GuestOs::UbuntuServer
    } else if lower.contains("ubuntu") {
        crate::models::GuestOs::UbuntuDesktop
    } else if lower.contains("debian") {
        crate::models::GuestOs::DebianLinux
    } else if lower.contains("fedora") {
        crate::models::GuestOs::FedoraLinux
    } else if lower.contains("arch") {
        crate::models::GuestOs::ArchLinux
    } else if lower.contains("win") {
        crate::models::GuestOs::Windows11
    } else {
        crate::models::GuestOs::LinuxCustomIso
    };
    let clean_name = stem
        .replace(['_', '-'], " ")
        .split_whitespace()
        .take(3)
        .collect::<Vec<_>>()
        .join(" ");
    let name = if clean_name.is_empty() {
        guest.label().to_string()
    } else {
        clean_name
    };
    (name, guest)
}

pub fn create_disk_image(caps: &HostCapabilities, vm: &VmConfig) -> Result<String, String> {
    let qemu_img = caps
        .qemu_img_path
        .as_ref()
        .ok_or_else(|| "qemu-img was not found on this PC.".to_string())?;

    let disk = Path::new(&vm.disk_path);
    if let Some(parent) = disk.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("Failed creating disk folder: {}", e))?;
    }
    if disk.exists() {
        return Ok(format!("Disk already exists at {}", vm.disk_path));
    }

    let size_arg = format!("{}G", vm.disk_limit_gb.max(4));
    let output = Command::new(qemu_img)
        .args(["create", "-f", "qcow2", &vm.disk_path, &size_arg])
        .output()
        .map_err(|e| format!("Failed to run qemu-img: {}", e))?;

    if output.status.success() {
        Ok(format!("Created {} GB qcow2 disk.", vm.disk_limit_gb))
    } else {
        Err(String::from_utf8_lossy(&output.stderr).trim().to_string())
    }
}

/// Queries the virtual size in GB of an existing qcow2 disk image via `qemu-img info`.
pub fn query_disk_virtual_size_gb(caps: &HostCapabilities, disk_path: &str) -> Option<u32> {
    let qemu_img = caps.qemu_img_path.as_ref()?;
    if !Path::new(disk_path).exists() {
        return None;
    }
    let out = Command::new(qemu_img)
        .args(["info", "--output=json", disk_path])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let val: Value = serde_json::from_slice(&out.stdout).ok()?;
    let bytes = val.get("virtual-size")?.as_u64()?;
    Some((bytes / (1024 * 1024 * 1024)).max(1) as u32)
}

/// Grows a stopped VM's qcow2 disk image to `new_size_gb`.
pub fn resize_disk_image(
    caps: &HostCapabilities,
    vm: &VmConfig,
    new_size_gb: u32,
) -> Result<String, String> {
    if load_runtime_meta(&caps.data_dir, &vm.id).is_some() {
        return Err("Shut down the VM before resizing its disk.".into());
    }
    if !Path::new(&vm.disk_path).exists() {
        return Ok(format!(
            "Disk not created yet; {} GB limit will apply when created.",
            new_size_gb
        ));
    }
    let qemu_img = caps
        .qemu_img_path
        .as_ref()
        .ok_or_else(|| "qemu-img was not found on this PC.".to_string())?;
    if let Some(cur_gb) = query_disk_virtual_size_gb(caps, &vm.disk_path) {
        if new_size_gb < cur_gb {
            return Err(format!(
                "Cannot shrink qcow2 disk below its current virtual size ({} GB).",
                cur_gb
            ));
        }
        if new_size_gb == cur_gb {
            return Ok(format!("Disk is already {} GB.", cur_gb));
        }
    }
    let size_arg = format!("{}G", new_size_gb.max(4));
    let out = Command::new(qemu_img)
        .args(["resize", &vm.disk_path, &size_arg])
        .output()
        .map_err(|e| format!("Failed running qemu-img resize: {}", e))?;
    if out.status.success() {
        Ok(format!("Resized disk image to {} GB.", new_size_gb))
    } else {
        Err(String::from_utf8_lossy(&out.stderr).trim().to_string())
    }
}

pub fn clone_disk_image(
    caps: &HostCapabilities,
    source_disk: &str,
    dest_disk: &str,
) -> Result<String, String> {
    let src = Path::new(source_disk);
    if !src.exists() {
        return Ok("Source disk not created yet; clone will create disk on first start.".into());
    }
    let dst = Path::new(dest_disk);
    if let Some(parent) = dst.parent() {
        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    if let Some(qemu_img) = &caps.qemu_img_path {
        let out = Command::new(qemu_img)
            .args(["convert", "-O", "qcow2", source_disk, dest_disk])
            .output()
            .map_err(|e| e.to_string())?;
        if out.status.success() {
            return Ok(format!("Cloned qcow2 disk to {}", dest_disk));
        }
    }
    fs::copy(src, dst).map_err(|e| e.to_string())?;
    Ok(format!("Copied disk image to {}", dest_disk))
}

/// Produces a deterministic snapshot tag safe for both QEMU HMP (`savevm`/`loadvm`/`delvm`) and `qemu-img snapshot`.
pub fn snapshot_tag(name: &str) -> String {
    let cleaned: String = name
        .trim()
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.' {
                c
            } else {
                '_'
            }
        })
        .collect();
    let trimmed = cleaned.trim_matches('_');
    if trimmed.is_empty() {
        "snapshot".to_string()
    } else {
        trimmed.to_string()
    }
}

pub fn is_hmp_error(output: &str) -> bool {
    let lower = output.trim().to_lowercase();
    if lower.is_empty() {
        return false;
    }
    lower.contains("error")
        || lower.contains("could not")
        || lower.contains("failed")
        || lower.contains("no block device")
        || lower.contains("not found")
        || lower.contains("doesn't exist")
        || lower.contains("does not exist")
        || lower.contains("does not support")
        || lower.contains("doesn't support")
        || lower.contains("cannot ")
        || lower.contains("can't ")
}

fn hmp_command(sock_path: &Path, command_line: &str) -> Result<String, String> {
    let val = qmp_command(
        sock_path,
        "human-monitor-command",
        Some(json!({ "command-line": command_line })),
    )?;
    let ret = val
        .get("return")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .to_string();
    if is_hmp_error(&ret) {
        return Err(ret);
    }
    Ok(ret)
}

/// Creates a real snapshot using QMP HMP `savevm` (if running) or `qemu-img snapshot -c` (if stopped).
/// Returns `(tag, size_bytes)` on success.
pub fn create_qcow2_snapshot(
    caps: &HostCapabilities,
    vm: &VmConfig,
    snap_name: &str,
) -> Result<(String, u64), String> {
    let tag = snapshot_tag(snap_name);
    if let Some(meta) = load_runtime_meta(&caps.data_dir, &vm.id) {
        let cmd = format!("savevm {}", tag);
        hmp_command(Path::new(&meta.qmp_socket), &cmd)?;
        let size = query_snapshot_size_bytes(caps, &vm.disk_path, &tag).unwrap_or(0);
        return Ok((tag, size));
    }
    if !Path::new(&vm.disk_path).exists() {
        return Err("VM disk image has not been created yet.".into());
    }
    let qemu_img = caps
        .qemu_img_path
        .as_ref()
        .ok_or_else(|| "qemu-img was not found on this PC.".to_string())?;
    let out = Command::new(qemu_img)
        .args(["snapshot", "-c", &tag, &vm.disk_path])
        .output()
        .map_err(|e| e.to_string())?;
    if out.status.success() {
        let size = query_snapshot_size_bytes(caps, &vm.disk_path, &tag).unwrap_or(0);
        Ok((tag, size))
    } else {
        Err(String::from_utf8_lossy(&out.stderr).trim().to_string())
    }
}

/// Parses snapshot VM-state size from `qemu-img info --output=json` when available.
fn query_snapshot_size_bytes(caps: &HostCapabilities, disk_path: &str, tag: &str) -> Option<u64> {
    let qemu_img = caps.qemu_img_path.as_ref()?;
    let out = Command::new(qemu_img)
        .args(["info", "--output=json", disk_path])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let val: Value = serde_json::from_slice(&out.stdout).ok()?;
    let snaps = val.get("snapshots")?.as_array()?;
    snaps
        .iter()
        .find(|s| s.get("name").and_then(|n| n.as_str()) == Some(tag))
        .and_then(|s| s.get("vm-state-size").and_then(|v| v.as_u64()))
}

pub fn revert_qcow2_snapshot(
    caps: &HostCapabilities,
    vm: &VmConfig,
    snap_name_or_tag: &str,
) -> Result<(), String> {
    let tag = snapshot_tag(snap_name_or_tag);
    if let Some(meta) = load_runtime_meta(&caps.data_dir, &vm.id) {
        let cmd = format!("loadvm {}", tag);
        hmp_command(Path::new(&meta.qmp_socket), &cmd)?;
        return Ok(());
    }
    if !Path::new(&vm.disk_path).exists() {
        return Err("VM disk image does not exist.".into());
    }
    let qemu_img = caps
        .qemu_img_path
        .as_ref()
        .ok_or_else(|| "qemu-img was not found on this PC.".to_string())?;
    let out = Command::new(qemu_img)
        .args(["snapshot", "-a", &tag, &vm.disk_path])
        .output()
        .map_err(|e| e.to_string())?;
    if out.status.success() {
        Ok(())
    } else {
        Err(String::from_utf8_lossy(&out.stderr).trim().to_string())
    }
}

pub fn delete_qcow2_snapshot(
    caps: &HostCapabilities,
    vm: &VmConfig,
    snap_name_or_tag: &str,
) -> Result<(), String> {
    let tag = snapshot_tag(snap_name_or_tag);
    if let Some(meta) = load_runtime_meta(&caps.data_dir, &vm.id) {
        let cmd = format!("delvm {}", tag);
        hmp_command(Path::new(&meta.qmp_socket), &cmd)?;
        return Ok(());
    }
    if !Path::new(&vm.disk_path).exists() {
        return Ok(());
    }
    let qemu_img = caps
        .qemu_img_path
        .as_ref()
        .ok_or_else(|| "qemu-img was not found on this PC.".to_string())?;
    let out = Command::new(qemu_img)
        .args(["snapshot", "-d", &tag, &vm.disk_path])
        .output()
        .map_err(|e| e.to_string())?;
    if out.status.success() {
        Ok(())
    } else {
        Err(String::from_utf8_lossy(&out.stderr).trim().to_string())
    }
}

/// Escapes commas in QEMU key=value option strings (QEMU expects `,,` for literal `,`).
pub fn escape_qemu_opt(value: &str) -> String {
    value.replace(',', ",,")
}

/// Detects the best available host audio backend for graphical QEMU sessions.
fn detect_audio_driver() -> &'static str {
    if let Ok(xdg) = std::env::var("XDG_RUNTIME_DIR") {
        let xdg_path = Path::new(&xdg);
        if xdg_path.join("pipewire-0").exists() {
            return "pipewire";
        }
        if xdg_path.join("pulse/native").exists() {
            return "pa";
        }
    }
    if Path::new("/dev/snd").exists() {
        "alsa"
    } else {
        "none"
    }
}

/// Locates bundled or system OVMF UEFI firmware (code + writable vars template).
fn find_ovmf_pair() -> Option<(PathBuf, PathBuf)> {
    if let Ok(appdir) = std::env::var("APPDIR") {
        if !appdir.is_empty() {
            let cp = PathBuf::from(&appdir).join("usr/share/qemu/ovmf/OVMF_CODE.fd");
            let vp = PathBuf::from(&appdir).join("usr/share/qemu/ovmf/OVMF_VARS.fd");
            if cp.is_file() && vp.is_file() {
                return Some((cp, vp));
            }
        }
    }
    let candidates = [
        (
            "/usr/share/edk2/ovmf/OVMF_CODE.fd",
            "/usr/share/edk2/ovmf/OVMF_VARS.fd",
        ),
        (
            "/usr/share/OVMF/OVMF_CODE_4M.fd",
            "/usr/share/OVMF/OVMF_VARS_4M.fd",
        ),
        (
            "/usr/share/OVMF/OVMF_CODE.fd",
            "/usr/share/OVMF/OVMF_VARS.fd",
        ),
        (
            "/usr/share/qemu/OVMF_CODE.fd",
            "/usr/share/qemu/OVMF_VARS.fd",
        ),
    ];
    for (code, vars) in candidates {
        let cp = PathBuf::from(code);
        let vp = PathBuf::from(vars);
        if cp.is_file() && vp.is_file() {
            return Some((cp, vp));
        }
    }
    None
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LaunchDisplayMode {
    GtkGl,
    GtkSoftware,
    Headless,
}

/// Builds QEMU orchestration arguments for a VM.
pub fn build_qemu_args_with_mode(
    caps: &HostCapabilities,
    vm: &VmConfig,
    display_mode: LaunchDisplayMode,
    incoming_defer: bool,
) -> Vec<String> {
    let mut args = vec![
        "-name".into(),
        format!("guest={},debug-threads=on", escape_qemu_opt(&vm.name)),
        "-no-user-config".into(),
    ];

    if caps.kvm_available {
        args.push("-machine".into());
        args.push("q35,accel=kvm,kernel_irqchip=on,hpet=off,vmport=off".into());
        args.push("-cpu".into());
        if vm.nested_virtualization {
            args.push("host".into());
        } else {
            args.push("host,-vmx,-svm".into());
        }
    } else {
        args.push("-machine".into());
        args.push("q35,hpet=off".into());
        args.push("-cpu".into());
        args.push("max".into());
    }

    args.push("-rtc".into());
    args.push("base=utc,clock=host,driftfix=slew".into());

    args.push("-smp".into());
    args.push(vm.cpu_count.max(1).to_string());
    args.push("-m".into());
    args.push(format!("{}M", vm.memory_mb.max(512)));

    // UEFI OVMF pflash firmware
    if let Some((ovmf_code, ovmf_vars_tpl)) = find_ovmf_pair() {
        let vm_vars = efi_vars_path(&caps.data_dir, &vm.id);
        if !vm_vars.exists() {
            let _ = fs::create_dir_all(runtime_dir(&caps.data_dir));
            let _ = fs::copy(&ovmf_vars_tpl, &vm_vars);
        }
        if vm_vars.exists() {
            args.push("-drive".into());
            args.push(format!(
                "if=pflash,format=raw,unit=0,readonly=on,file={}",
                escape_qemu_opt(&ovmf_code.to_string_lossy())
            ));
            args.push("-drive".into());
            args.push(format!(
                "if=pflash,format=raw,unit=1,file={}",
                escape_qemu_opt(&vm_vars.to_string_lossy())
            ));
        }
    }

    // QMP control socket for live screenshot / input / pause / suspend / shutdown / snapshots
    let qmp_path = qmp_socket_path(&caps.data_dir, &vm.id);
    args.push("-qmp".into());
    args.push(format!(
        "unix:{},server=on,wait=off",
        escape_qemu_opt(&qmp_path.to_string_lossy())
    ));

    // High-performance VirtIO disk with IOThread + writeback cache + threaded AIO + discard=unmap
    args.push("-object".into());
    args.push("iothread,id=io0".into());
    args.push("-drive".into());
    args.push(format!(
        "id=disk0,file={},format=qcow2,if=none,cache=writeback,aio=threads,discard=unmap,detect-zeroes=unmap",
        escape_qemu_opt(&vm.disk_path)
    ));
    args.push("-device".into());
    args.push("virtio-blk-pci,drive=disk0,iothread=io0,bootindex=1".into());

    // Fast VirtIO entropy source prevents Linux boot/SSH/TLS stalls waiting for randomness
    args.push("-object".into());
    args.push("rng-random,id=rng0,filename=/dev/urandom".into());
    args.push("-device".into());
    args.push("virtio-rng-pci,rng=rng0".into());

    // Attached ISO image via VirtIO SCSI CD-ROM (bootindex=0 so installer ISO boots first)
    if !vm.iso_path.trim().is_empty() && Path::new(vm.iso_path.trim()).exists() {
        args.push("-device".into());
        args.push("virtio-scsi-pci,id=scsi0".into());
        args.push("-drive".into());
        args.push(format!(
            "id=media0,file={},media=cdrom,readonly=on,if=none",
            escape_qemu_opt(vm.iso_path.trim())
        ));
        args.push("-device".into());
        args.push("scsi-cd,bus=scsi0.0,drive=media0,bootindex=0".into());
    }

    // Virtio-Serial + QEMU Guest Agent Unix socket
    let agent_sock = agent_socket_path(&caps.data_dir, &vm.id);
    args.push("-device".into());
    args.push("virtio-serial-pci,id=serial0".into());
    args.push("-chardev".into());
    args.push(format!(
        "socket,id=agent0,path={},server=on,wait=off",
        escape_qemu_opt(&agent_sock.to_string_lossy())
    ));
    args.push("-device".into());
    args.push("virtserialport,bus=serial0.0,chardev=agent0,name=org.qemu.guest_agent.0".into());

    // Live interactive serial console socket + log file
    let con_sock = console_socket_path(&caps.data_dir, &vm.id);
    let con_log = console_log_path(&caps.data_dir, &vm.id);
    args.push("-chardev".into());
    args.push(format!(
        "socket,id=console0,path={},server=on,wait=off,logfile={}",
        escape_qemu_opt(&con_sock.to_string_lossy()),
        escape_qemu_opt(&con_log.to_string_lossy())
    ));
    args.push("-serial".into());
    args.push("chardev:console0".into());

    // Memory ballooning with free page reporting
    args.push("-device".into());
    args.push("virtio-balloon-pci,free-page-reporting=on".into());

    // Audio hardware (speakers / microphone) in graphical modes
    if display_mode != LaunchDisplayMode::Headless && (vm.speakers_enabled || vm.microphone_enabled)
    {
        let drv = detect_audio_driver();
        args.push("-audiodev".into());
        args.push(format!("{},id=snd0", drv));
        args.push("-device".into());
        args.push("intel-hda".into());
        args.push("-device".into());
        if vm.microphone_enabled {
            args.push("hda-duplex,audiodev=snd0".into());
        } else {
            args.push("hda-output,audiodev=snd0".into());
        }
    }

    // User-mode networking + SSH port forward + custom forwards
    if vm.network_enabled {
        let mut netdev = "user,id=net0".to_string();
        let mut seen_ports = Vec::new();
        if vm.ssh_host_port >= 1024 {
            netdev.push_str(&format!(",hostfwd=tcp:127.0.0.1:{}-:22", vm.ssh_host_port));
            seen_ports.push(vm.ssh_host_port);
        }
        for pf in &vm.port_forwards {
            if pf.host_port >= 1024 && pf.guest_port > 0 && !seen_ports.contains(&pf.host_port) {
                netdev.push_str(&format!(
                    ",hostfwd=tcp:127.0.0.1:{}-:{}",
                    pf.host_port, pf.guest_port
                ));
                seen_ports.push(pf.host_port);
            }
        }
        args.push("-netdev".into());
        args.push(netdev);
        args.push("-device".into());
        args.push("virtio-net-pci,netdev=net0".into());
    } else {
        args.push("-nic".into());
        args.push("none".into());
    }

    // Shared folders via 9p virtfs
    for (idx, sf) in vm.shared_folders.iter().enumerate() {
        if Path::new(&sf.host_path).is_dir() {
            let tag = format!("vmstudio_{}", idx);
            let mut fsdev = format!(
                "local,security_model=mapped-xattr,id=fsdev{},path={}",
                idx,
                escape_qemu_opt(&sf.host_path)
            );
            if sf.read_only {
                fsdev.push_str(",readonly=on");
            }
            args.push("-fsdev".into());
            args.push(fsdev);
            args.push("-device".into());
            args.push(format!(
                "virtio-9p-pci,id=fs{},fsdev=fsdev{},mount_tag={}",
                idx, idx, tag
            ));
        }
    }

    // Display & graphics (with VirtIO GPU + optional fixed resolution)
    let res_suffix = if vm.display_sizing == DisplaySizing::Fixed {
        let w = (vm.display_width.clamp(640, 7680)) & !7;
        let h = vm.display_height.clamp(480, 4320);
        format!(",xres={},yres={}", w, h)
    } else {
        String::new()
    };

    match display_mode {
        LaunchDisplayMode::Headless => {
            args.push("-device".into());
            args.push(format!("virtio-gpu-pci{}", res_suffix));
            args.push("-display".into());
            args.push("none".into());
        }
        LaunchDisplayMode::GtkGl => {
            args.push("-device".into());
            args.push(format!("virtio-gpu-gl-pci{}", res_suffix));
            args.push("-display".into());
            args.push("gtk,gl=on".into());
        }
        LaunchDisplayMode::GtkSoftware => {
            args.push("-device".into());
            args.push(format!("virtio-gpu-pci{}", res_suffix));
            args.push("-display".into());
            args.push("gtk".into());
        }
    }

    // USB xHCI + keyboard + absolute tablet pointer
    args.push("-device".into());
    args.push("qemu-xhci,id=xhci".into());
    args.push("-device".into());
    args.push("usb-kbd,bus=xhci.0".into());
    args.push("-device".into());
    args.push("usb-tablet,bus=xhci.0".into());

    if incoming_defer {
        args.push("-incoming".into());
        args.push("defer".into());
    }

    args
}

/// Spawns a tiny reaper thread so child QEMU processes never linger as zombies.
fn spawn_reaper(mut child: Child) {
    thread::spawn(move || {
        let _ = child.wait();
    });
}

fn terminate_pid(pid: u32) {
    if is_pid_alive(pid) {
        let _ = Command::new("kill")
            .args(["-TERM", &pid.to_string()])
            .status();
        thread::sleep(Duration::from_millis(150));
    }
    if is_pid_alive(pid) {
        let _ = Command::new("kill")
            .args(["-KILL", &pid.to_string()])
            .status();
    }
}

/// Starts (or resumes from suspend state) a VM as a real QEMU/KVM process tracked via runtime metadata + QMP.
pub fn start_vm_process(
    caps: &HostCapabilities,
    vm: &VmConfig,
    headless: bool,
) -> Result<VmRuntimeMeta, String> {
    if let Some(existing) = load_runtime_meta(&caps.data_dir, &vm.id) {
        return Ok(existing);
    }

    let qemu = caps
        .qemu_path
        .as_ref()
        .ok_or_else(|| "qemu-system-x86_64 was not found on this PC.".to_string())?;

    if !Path::new(&vm.disk_path).exists() {
        create_disk_image(caps, vm)?;
    }

    let qmp = qmp_socket_path(&caps.data_dir, &vm.id);
    let _ = fs::remove_file(&qmp);
    let _ = fs::remove_file(agent_socket_path(&caps.data_dir, &vm.id));
    let _ = fs::remove_file(console_socket_path(&caps.data_dir, &vm.id));
    let log_file_path = vm_log_path(&caps.data_dir, &vm.id);
    fs::create_dir_all(runtime_dir(&caps.data_dir)).map_err(|e| e.to_string())?;
    if let Some(parent) = qmp.parent() {
        let _ = fs::create_dir_all(parent);
    }

    let state_file = state_file_path(&caps.data_dir, &vm.id);
    let restoring = state_file.is_file();

    let modes: Vec<LaunchDisplayMode> = if headless || vm.terminal_only {
        vec![LaunchDisplayMode::Headless]
    } else if vm.gpu_acceleration && !restoring {
        vec![
            LaunchDisplayMode::GtkGl,
            LaunchDisplayMode::GtkSoftware,
            LaunchDisplayMode::Headless,
        ]
    } else {
        vec![LaunchDisplayMode::GtkSoftware, LaunchDisplayMode::Headless]
    };

    let mut launched_pid = None;
    for (attempt, mode) in modes.iter().enumerate() {
        let _ = fs::remove_file(&qmp);
        let args = build_qemu_args_with_mode(caps, vm, *mode, restoring);
        let mut log_f = OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(attempt == 0)
            .append(attempt > 0)
            .open(&log_file_path)
            .map_err(|e| e.to_string())?;
        let _ = writeln!(
            log_f,
            "[{}] Starting QEMU ({:?}{}): {} {}",
            Utc::now().format("%H:%M:%S"),
            mode,
            if restoring { ", restoring suspend state" } else { "" },
            qemu.display(),
            args.join(" ")
        );
        let log_err = log_f.try_clone().map_err(|e| e.to_string())?;

        let child = Command::new(qemu)
            .args(&args)
            .stdin(Stdio::null())
            .stdout(Stdio::from(log_f))
            .stderr(Stdio::from(log_err))
            .spawn()
            .map_err(|e| format!("Failed to start QEMU: {}", e))?;

        let pid = child.id();
        spawn_reaper(child);

        // Wait up to 900ms for QMP socket to come alive (or detect early exit)
        let mut alive = true;
        for _ in 0..9 {
            thread::sleep(Duration::from_millis(100));
            if !is_pid_alive(pid) {
                alive = false;
                break;
            }
            if qmp.exists() {
                break;
            }
        }
        if alive {
            launched_pid = Some(pid);
            break;
        }
    }

    let pid = launched_pid.ok_or_else(|| {
        let tail = read_vm_log_tail(&caps.data_dir, &vm.id, 6).join(" | ");
        format!("QEMU exited immediately. Log: {}", tail)
    })?;

    // If restoring from Suspend to Disk, load migration state & verify completion
    if restoring {
        let uri = format!("file:{}", state_file.display());
        let mut restored_ok = false;
        let mut restore_err = String::from("Timed out while restoring suspended VM state.");

        match qmp_command(&qmp, "migrate-incoming", Some(json!({ "uri": uri }))) {
            Ok(_) => {
                for _ in 0..100 {
                    thread::sleep(Duration::from_millis(100));
                    if !is_pid_alive(pid) {
                        restore_err = "QEMU exited while restoring suspended state.".into();
                        break;
                    }
                    if let Ok(st) = qmp_command(&qmp, "query-migrate", None) {
                        let status = st
                            .get("return")
                            .and_then(|r| r.get("status"))
                            .and_then(|s| s.as_str())
                            .unwrap_or("");
                        if status == "completed" {
                            let _ = qmp_command(&qmp, "cont", None);
                            let _ = fs::remove_file(&state_file);
                            restored_ok = true;
                            break;
                        }
                        if status == "failed" {
                            restore_err =
                                "QEMU failed to restore the suspended state file.".into();
                            break;
                        }
                    }
                }
            }
            Err(e) => {
                restore_err = format!("Failed invoking migrate-incoming: {}", e);
            }
        }

        if !restored_ok {
            let _ = qmp_command(&qmp, "quit", None);
            terminate_pid(pid);
            remove_runtime_meta(&caps.data_dir, &vm.id);
            return Err(restore_err);
        }
    }

    let (init_w, init_h) = if vm.display_sizing == DisplaySizing::Fixed {
        (vm.display_width.clamp(640, 7680) & !7, vm.display_height.clamp(480, 4320))
    } else {
        (1280, 800)
    };

    let meta = VmRuntimeMeta {
        vm_id: vm.id.clone(),
        pid,
        qmp_socket: qmp.to_string_lossy().to_string(),
        log_path: log_file_path.to_string_lossy().to_string(),
        ssh_port: vm.ssh_host_port,
        paused: false,
        started_at: Utc::now(),
        screen_width: init_w,
        screen_height: init_h,
    };
    save_runtime_meta(&caps.data_dir, &meta)?;
    Ok(meta)
}

/// Suspends a running VM to disk via QMP `migrate file:<state.qemu>`.
pub fn suspend_vm_process(caps: &HostCapabilities, vm_id: &str) -> Result<String, String> {
    let meta = load_runtime_meta(&caps.data_dir, vm_id)
        .ok_or_else(|| "The VM isn't running.".to_string())?;
    let qmp = Path::new(&meta.qmp_socket);
    let state_file = state_file_path(&caps.data_dir, vm_id);
    let _ = fs::remove_file(&state_file);
    let uri = format!("file:{}", state_file.display());

    qmp_command(qmp, "migrate", Some(json!({ "uri": uri })))?;

    for _ in 0..150 {
        thread::sleep(Duration::from_millis(120));
        if let Ok(resp) = qmp_command(qmp, "query-migrate", None) {
            let st = resp
                .get("return")
                .and_then(|r| r.get("status"))
                .and_then(|s| s.as_str())
                .unwrap_or("");
            if st == "completed" {
                let _ = qmp_command(qmp, "quit", None);
                thread::sleep(Duration::from_millis(120));
                remove_runtime_meta(&caps.data_dir, vm_id);
                return Ok("VM suspended to disk.".into());
            }
            if st == "failed" {
                let _ = fs::remove_file(&state_file);
                return Err("The session couldn't be saved (QEMU migration failed).".into());
            }
        }
    }
    Err("Timed out while saving VM session to disk.".into())
}

/// Reads QMP JSON lines, skipping asynchronous `{"event": ...}` messages until `return` or `error`.
fn qmp_read_response(reader: &mut BufReader<UnixStream>) -> Result<Value, String> {
    for _ in 0..32 {
        let mut line = String::new();
        let n = reader.read_line(&mut line).map_err(|e| e.to_string())?;
        if n == 0 {
            return Err("QMP socket closed before response.".into());
        }
        if let Ok(val) = serde_json::from_str::<Value>(&line) {
            if val.get("return").is_some() {
                return Ok(val);
            }
            if let Some(err) = val.get("error") {
                return Err(err.to_string());
            }
        }
    }
    Err("No QMP response received (too many asynchronous events).".into())
}

fn qmp_connect(sock_path: &Path) -> Result<(UnixStream, BufReader<UnixStream>), String> {
    let mut stream = UnixStream::connect(sock_path)
        .map_err(|e| format!("QMP socket unavailable ({}): {}", sock_path.display(), e))?;
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));

    let mut reader = BufReader::new(stream.try_clone().map_err(|e| e.to_string())?);
    let mut greeting = String::new();
    let n = reader.read_line(&mut greeting).map_err(|e| e.to_string())?;
    if n == 0 {
        return Err("QMP socket closed during greeting.".into());
    }

    stream
        .write_all(b"{\"execute\":\"qmp_capabilities\"}\n")
        .map_err(|e| e.to_string())?;
    qmp_read_response(&mut reader)?;
    Ok((stream, reader))
}

/// Sends a single QMP JSON command over a VM's Unix socket.
pub fn qmp_command(sock_path: &Path, execute: &str, arguments: Option<Value>) -> Result<Value, String> {
    let (mut stream, mut reader) = qmp_connect(sock_path)?;
    let payload = if let Some(args) = arguments {
        json!({ "execute": execute, "arguments": args })
    } else {
        json!({ "execute": execute })
    };
    stream
        .write_all(format!("{}\n", payload).as_bytes())
        .map_err(|e| e.to_string())?;
    qmp_read_response(&mut reader)
}

pub fn stop_vm_process(caps: &HostCapabilities, vm_id: &str, force: bool) -> Result<String, String> {
    let Some(meta) = load_runtime_meta(&caps.data_dir, vm_id) else {
        remove_runtime_meta(&caps.data_dir, vm_id);
        return Ok("VM is already stopped.".into());
    };
    let qmp = Path::new(&meta.qmp_socket);
    if !force {
        let _ = qmp_command(qmp, "system_powerdown", None);
        for _ in 0..10 {
            thread::sleep(Duration::from_millis(120));
            if !is_pid_alive(meta.pid) {
                remove_runtime_meta(&caps.data_dir, vm_id);
                return Ok("VM shut down cleanly.".into());
            }
        }
    }
    let _ = qmp_command(qmp, "quit", None);
    thread::sleep(Duration::from_millis(150));
    terminate_pid(meta.pid);
    remove_runtime_meta(&caps.data_dir, vm_id);
    Ok(if force {
        "VM stopped immediately.".into()
    } else {
        "VM stopped.".into()
    })
}

pub fn pause_vm_process(caps: &HostCapabilities, vm_id: &str) -> Result<String, String> {
    let mut meta = load_runtime_meta(&caps.data_dir, vm_id)
        .ok_or_else(|| "The VM isn't running.".to_string())?;
    qmp_command(Path::new(&meta.qmp_socket), "stop", None)?;
    meta.paused = true;
    save_runtime_meta(&caps.data_dir, &meta)?;
    Ok("VM paused.".into())
}

pub fn resume_vm_process(caps: &HostCapabilities, vm_id: &str) -> Result<String, String> {
    let mut meta = load_runtime_meta(&caps.data_dir, vm_id)
        .ok_or_else(|| "The VM isn't running.".to_string())?;
    qmp_command(Path::new(&meta.qmp_socket), "cont", None)?;
    meta.paused = false;
    save_runtime_meta(&caps.data_dir, &meta)?;
    Ok("VM resumed.".into())
}

pub fn reset_vm_process(caps: &HostCapabilities, vm_id: &str) -> Result<String, String> {
    let meta = load_runtime_meta(&caps.data_dir, vm_id)
        .ok_or_else(|| "The VM isn't running.".to_string())?;
    qmp_command(Path::new(&meta.qmp_socket), "system_reset", None)?;
    Ok("VM reset sent.".into())
}

fn record_screen_dimensions(data_dir: &Path, vm_id: &str, w: u32, h: u32) {
    if let Some(mut meta) = load_runtime_meta(data_dir, vm_id) {
        if meta.screen_width != w || meta.screen_height != h {
            meta.screen_width = w;
            meta.screen_height = h;
            let _ = save_runtime_meta(data_dir, &meta);
        }
    }
}

/// Outcome of a live VM framebuffer capture with change detection.
pub enum ScreenCaptureOutcome {
    Unchanged,
    Frame {
        width: u32,
        height: u32,
        rgba: Vec<u8>,
        hash: u64,
    },
}

fn fnv1a_hash_bytes(data: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    let (chunks, rem) = data.as_chunks::<8>();
    for chunk in chunks {
        let v = u64::from_ne_bytes(*chunk);
        h ^= v;
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    for &b in rem {
        h ^= b as u64;
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

fn live_screendump_path(data_dir: &Path, vm_id: &str) -> PathBuf {
    let shm = Path::new("/dev/shm");
    if shm.is_dir() {
        return shm.join(format!("vm-studio-{}-{}-live.ppm", std::process::id(), vm_id));
    }
    runtime_dir(data_dir).join(format!("{}-live.ppm", vm_id))
}

/// Captures the live VM framebuffer via QMP `screendump` into raw RGBA pixels, skipping RGBA
/// allocation and GPU upload when the framebuffer hash matches `prev_hash`.
pub fn capture_vm_screenshot_rgba_if_changed(
    caps: &HostCapabilities,
    vm_id: &str,
    prev_hash: Option<u64>,
) -> Result<ScreenCaptureOutcome, String> {
    let meta = load_runtime_meta(&caps.data_dir, vm_id)
        .ok_or_else(|| "The VM isn't running.".to_string())?;
    let ppm_path = live_screendump_path(&caps.data_dir, vm_id);
    qmp_command(
        Path::new(&meta.qmp_socket),
        "screendump",
        Some(json!({ "filename": ppm_path.to_string_lossy() })),
    )?;
    let bytes = fs::read(&ppm_path).map_err(|e| format!("Failed reading screendump: {}", e))?;
    let _ = fs::remove_file(&ppm_path);
    let (w, h, rgb) = decode_ppm_p6_slice(&bytes)?;
    if meta.screen_width != w || meta.screen_height != h {
        record_screen_dimensions(&caps.data_dir, vm_id, w, h);
    }
    let hash = fnv1a_hash_bytes(rgb) ^ ((w as u64) << 32) ^ (h as u64);
    if prev_hash == Some(hash) {
        return Ok(ScreenCaptureOutcome::Unchanged);
    }
    let pixel_count = (w as usize) * (h as usize);
    let mut rgba = vec![255u8; pixel_count * 4];
    for (src, dst) in rgb.as_chunks::<3>().0.iter().zip(rgba.as_chunks_mut::<4>().0.iter_mut()) {
        dst[0] = src[0];
        dst[1] = src[1];
        dst[2] = src[2];
    }
    Ok(ScreenCaptureOutcome::Frame {
        width: w,
        height: h,
        rgba,
        hash,
    })
}

/// Captures the live VM framebuffer via QMP `screendump` and saves it as a PNG.
pub fn capture_vm_screenshot(
    caps: &HostCapabilities,
    vm_id: &str,
    png_out: &Path,
) -> Result<(u32, u32), String> {
    let meta = load_runtime_meta(&caps.data_dir, vm_id)
        .ok_or_else(|| "The VM isn't running.".to_string())?;
    let ppm_path = live_screendump_path(&caps.data_dir, vm_id);
    qmp_command(
        Path::new(&meta.qmp_socket),
        "screendump",
        Some(json!({ "filename": ppm_path.to_string_lossy() })),
    )?;

    let bytes = fs::read(&ppm_path).map_err(|e| format!("Failed reading screendump: {}", e))?;
    let _ = fs::remove_file(&ppm_path);
    let (w, h, rgb_slice) = decode_ppm_p6_slice(&bytes)?;
    if meta.screen_width != w || meta.screen_height != h {
        record_screen_dimensions(&caps.data_dir, vm_id, w, h);
    }
    let img = image::RgbImage::from_raw(w, h, rgb_slice.to_vec())
        .ok_or_else(|| "Invalid framebuffer dimensions.".to_string())?;
    if let Some(parent) = png_out.parent() {
        let _ = fs::create_dir_all(parent);
    }
    img.save(png_out)
        .map_err(|e| format!("Failed saving PNG: {}", e))?;
    Ok((w, h))
}

fn decode_ppm_p6_slice(data: &[u8]) -> Result<(u32, u32, &[u8]), String> {
    let mut i = 0usize;
    let mut tokens = Vec::with_capacity(4);
    while tokens.len() < 4 && i < data.len() {
        while i < data.len() && data[i].is_ascii_whitespace() {
            i += 1;
        }
        if i < data.len() && data[i] == b'#' {
            while i < data.len() && data[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        let start = i;
        while i < data.len() && !data[i].is_ascii_whitespace() {
            i += 1;
        }
        if i > start {
            tokens.push(std::str::from_utf8(&data[start..i]).unwrap_or(""));
        }
    }
    if tokens.len() < 4 || tokens[0] != "P6" {
        return Err("Unsupported screendump format (expected P6 PPM).".into());
    }
    if i < data.len() && data[i].is_ascii_whitespace() {
        i += 1;
    }
    let w: u32 = tokens[1].parse().map_err(|_| "Invalid PPM width")?;
    let h: u32 = tokens[2].parse().map_err(|_| "Invalid PPM height")?;
    let expected = (w as usize) * (h as usize) * 3;
    if data.len().saturating_sub(i) < expected {
        return Err("Truncated PPM pixel payload.".into());
    }
    Ok((w, h, &data[i..i + expected]))
}

/// Sends keyboard keys into a running VM via QMP `send-key`.
pub fn send_vm_keys(caps: &HostCapabilities, vm_id: &str, keys: &[String]) -> Result<(), String> {
    let meta = load_runtime_meta(&caps.data_dir, vm_id)
        .ok_or_else(|| "The VM isn't running.".to_string())?;
    let qcode_keys: Vec<Value> = keys
        .iter()
        .map(|k| json!({ "type": "qcode", "data": k }))
        .collect();
    qmp_command(
        Path::new(&meta.qmp_socket),
        "send-key",
        Some(json!({ "keys": qcode_keys })),
    )?;
    Ok(())
}

fn char_to_qcodes(c: char) -> Option<Vec<&'static str>> {
    match c {
        'a'..='z' => Some(vec![match c {
            'a' => "a", 'b' => "b", 'c' => "c", 'd' => "d", 'e' => "e",
            'f' => "f", 'g' => "g", 'h' => "h", 'i' => "i", 'j' => "j",
            'k' => "k", 'l' => "l", 'm' => "m", 'n' => "n", 'o' => "o",
            'p' => "p", 'q' => "q", 'r' => "r", 's' => "s", 't' => "t",
            'u' => "u", 'v' => "v", 'w' => "w", 'x' => "x", 'y' => "y",
            _ => "z",
        }]),
        'A'..='Z' => {
            let low = char_to_qcodes(c.to_ascii_lowercase())?;
            Some(vec!["shift", low[0]])
        }
        '0'..='9' => Some(vec![match c {
            '0' => "0", '1' => "1", '2' => "2", '3' => "3", '4' => "4",
            '5' => "5", '6' => "6", '7' => "7", '8' => "8", _ => "9",
        }]),
        ' ' => Some(vec!["spc"]),
        '\n' | '\r' => Some(vec!["ret"]),
        '\t' => Some(vec!["tab"]),
        '-' => Some(vec!["minus"]),
        '_' => Some(vec!["shift", "minus"]),
        '=' => Some(vec!["equal"]),
        '+' => Some(vec!["shift", "equal"]),
        '.' => Some(vec!["dot"]),
        '>' => Some(vec!["shift", "dot"]),
        ',' => Some(vec!["comma"]),
        '<' => Some(vec!["shift", "comma"]),
        '/' => Some(vec!["slash"]),
        '?' => Some(vec!["shift", "slash"]),
        '\\' => Some(vec!["backslash"]),
        '|' => Some(vec!["shift", "backslash"]),
        ';' => Some(vec!["semicolon"]),
        ':' => Some(vec!["shift", "semicolon"]),
        '\'' => Some(vec!["apostrophe"]),
        '"' => Some(vec!["shift", "apostrophe"]),
        '[' => Some(vec!["bracket_left"]),
        '{' => Some(vec!["shift", "bracket_left"]),
        ']' => Some(vec!["bracket_right"]),
        '}' => Some(vec!["shift", "bracket_right"]),
        '`' => Some(vec!["grave_accent"]),
        '~' => Some(vec!["shift", "grave_accent"]),
        '!' => Some(vec!["shift", "1"]),
        '@' => Some(vec!["shift", "2"]),
        '#' => Some(vec!["shift", "3"]),
        '$' => Some(vec!["shift", "4"]),
        '%' => Some(vec!["shift", "5"]),
        '^' => Some(vec!["shift", "6"]),
        '&' => Some(vec!["shift", "7"]),
        '*' => Some(vec!["shift", "8"]),
        '(' => Some(vec!["shift", "9"]),
        ')' => Some(vec!["shift", "0"]),
        _ => None,
    }
}

/// Types an arbitrary ASCII string into a running VM via QMP `send-key`.
pub fn send_vm_text(
    caps: &HostCapabilities,
    vm_id: &str,
    text: &str,
    press_enter: bool,
) -> Result<usize, String> {
    let meta = load_runtime_meta(&caps.data_dir, vm_id)
        .ok_or_else(|| "The VM isn't running.".to_string())?;
    let (mut stream, mut reader) = qmp_connect(Path::new(&meta.qmp_socket))?;

    let mut sent = 0usize;
    let mut seq: Vec<Vec<&'static str>> = text.chars().filter_map(char_to_qcodes).collect();
    if press_enter {
        seq.push(vec!["ret"]);
    }
    for combo in seq {
        let keys: Vec<Value> = combo
            .into_iter()
            .map(|k| json!({ "type": "qcode", "data": k }))
            .collect();
        let payload = json!({ "execute": "send-key", "arguments": { "keys": keys } });
        stream
            .write_all(format!("{}\n", payload).as_bytes())
            .map_err(|e| e.to_string())?;
        qmp_read_response(&mut reader)?;
        sent += 1;
    }
    Ok(sent)
}

/// UTF-8 safe tail reader for a VM's serial console log (`console.log`) using O(1) seek-from-end.
pub fn console_read_tail(data_dir: &Path, vm_id: &str, max_chars: usize) -> String {
    let read_cap = max_chars.saturating_mul(2).max(4096);
    let Some(bytes) = read_file_tail_bytes(&console_log_path(data_dir, vm_id), read_cap) else {
        return String::new();
    };
    tail_utf8_safe(&String::from_utf8_lossy(&bytes), max_chars)
}

pub fn tail_utf8_safe(s: &str, max_bytes: usize) -> String {
    if s.len() <= max_bytes {
        return s.to_string();
    }
    let mut start = s.len().saturating_sub(max_bytes);
    while start < s.len() && !s.is_char_boundary(start) {
        start += 1;
    }
    s[start..].to_string()
}

/// Writes text directly into a running VM's serial console socket (`console.sock`).
pub fn console_write(data_dir: &Path, vm_id: &str, text: &str) -> Result<(), String> {
    let sock = console_socket_path(data_dir, vm_id);
    let mut stream = UnixStream::connect(&sock)
        .map_err(|e| format!("Serial console unavailable ({}): {}", sock.display(), e))?;
    let _ = stream.set_write_timeout(Some(Duration::from_secs(3)));
    stream
        .write_all(text.as_bytes())
        .map_err(|e| e.to_string())?;
    let _ = stream.flush();
    Ok(())
}

/// Converts a screen pixel coordinate (`0..dim`) into QEMU USB-tablet normalized range (`0..=32767`).
pub fn scale_pixel_to_qmp_abs(px: i64, dim: u32) -> i64 {
    if dim <= 1 {
        return px.clamp(0, 32767);
    }
    let clamped = px.clamp(0, (dim - 1) as i64);
    ((clamped * 32767) + ((dim as i64 - 1) / 2)) / (dim as i64 - 1)
}

/// Sends mouse pointer move or click using explicit framebuffer pixel coordinates.
pub fn send_vm_mouse_pixels(
    caps: &HostCapabilities,
    vm_id: &str,
    pos_px: (i64, i64),
    screen_dim: (u32, u32),
    button: Option<&str>,
    click: bool,
) -> Result<(), String> {
    let meta = load_runtime_meta(&caps.data_dir, vm_id)
        .ok_or_else(|| "The VM isn't running.".to_string())?;
    let abs_x = scale_pixel_to_qmp_abs(pos_px.0, screen_dim.0);
    let abs_y = scale_pixel_to_qmp_abs(pos_px.1, screen_dim.1);
    let mut events = vec![
        json!({ "type": "abs", "data": { "axis": "x", "value": abs_x } }),
        json!({ "type": "abs", "data": { "axis": "y", "value": abs_y } }),
    ];
    if let Some(btn) = button {
        if click {
            events.push(json!({ "type": "btn", "data": { "down": true, "button": btn } }));
            events.push(json!({ "type": "btn", "data": { "down": false, "button": btn } }));
        }
    }
    qmp_command(
        Path::new(&meta.qmp_socket),
        "input-send-event",
        Some(json!({ "events": events })),
    )?;
    Ok(())
}

/// Sends mouse pointer move or click using screenshot pixel coordinates, auto-scaling to QMP tablet coordinates.
pub fn send_vm_mouse(
    caps: &HostCapabilities,
    vm_id: &str,
    x_px: i64,
    y_px: i64,
    button: Option<&str>,
    click: bool,
) -> Result<(), String> {
    let meta = load_runtime_meta(&caps.data_dir, vm_id)
        .ok_or_else(|| "The VM isn't running.".to_string())?;
    let screen = if meta.screen_width > 0 && meta.screen_height > 0 {
        (meta.screen_width, meta.screen_height)
    } else {
        (1280, 800)
    };
    send_vm_mouse_pixels(caps, vm_id, (x_px, y_px), screen, button, click)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExecResult {
    pub exit_code: i32,
    pub stdout: String,
    pub stderr: String,
    pub duration_ms: u64,
    pub transport: String,
}

fn decode_base64(input: &str) -> Vec<u8> {
    let mut out = Vec::new();
    let mut buf = 0u32;
    let mut bits = 0u8;
    for b in input.bytes() {
        let val = match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            b'=' => break,
            _ => continue,
        };
        buf = (buf << 6) | (val as u32);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push(((buf >> bits) & 0xFF) as u8);
        }
    }
    out
}

/// Attempts command execution via QEMU Guest Agent (`agent.sock` -> `guest-sync` + `guest-exec`).
fn qga_exec_in_vm(
    agent_sock: &Path,
    command: &str,
    language: ScriptLanguage,
    is_windows: bool,
    timeout_secs: u64,
) -> Option<ExecResult> {
    let mut stream = UnixStream::connect(agent_sock).ok()?;
    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(2)));
    let mut reader = BufReader::new(stream.try_clone().ok()?);

    // Sync guest-agent stream to flush any stale unread output
    let sync_id = (SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.subsec_nanos())
        .unwrap_or(1) as i64)
        .max(1);
    let sync_req = json!({ "execute": "guest-sync", "arguments": { "id": sync_id } });
    stream
        .write_all(format!("{}\n", sync_req).as_bytes())
        .ok()?;
    let mut synced = false;
    let mut line = String::new();
    for _ in 0..8 {
        line.clear();
        if reader.read_line(&mut line).ok()? == 0 {
            return None;
        }
        if let Ok(v) = serde_json::from_str::<Value>(&line) {
            if v.get("return").and_then(|r| r.as_i64()) == Some(sync_id) {
                synced = true;
                break;
            }
        }
    }
    if !synced {
        return None;
    }

    let start = Instant::now();
    let (exec_path, exec_args): (&str, Vec<&str>) = if is_windows {
        match language {
            ScriptLanguage::PowerShell => (
                "powershell.exe",
                vec!["-NoProfile", "-NonInteractive", "-Command", command],
            ),
            ScriptLanguage::Shell => ("cmd.exe", vec!["/c", command]),
        }
    } else {
        ("/bin/sh", vec!["-c", command])
    };

    let exec_req = json!({
        "execute": "guest-exec",
        "arguments": {
            "path": exec_path,
            "arg": exec_args,
            "capture-output": true
        }
    });
    stream
        .write_all(format!("{}\n", exec_req).as_bytes())
        .ok()?;
    line.clear();
    reader.read_line(&mut line).ok()?;
    let resp: Value = serde_json::from_str(&line).ok()?;
    let pid = resp.get("return")?.get("pid")?.as_i64()?;

    let deadline = Instant::now() + Duration::from_secs(timeout_secs.clamp(2, 300));
    while Instant::now() < deadline {
        thread::sleep(Duration::from_millis(80));
        let st_req = json!({ "execute": "guest-exec-status", "arguments": { "pid": pid } });
        stream.write_all(format!("{}\n", st_req).as_bytes()).ok()?;
        line.clear();
        reader.read_line(&mut line).ok()?;
        if let Ok(st_val) = serde_json::from_str::<Value>(&line) {
            if let Some(ret) = st_val.get("return") {
                if ret.get("exited").and_then(|v| v.as_bool()) == Some(true) {
                    let exit_code = ret.get("exitcode").and_then(|v| v.as_i64()).unwrap_or(0) as i32;
                    let stdout = ret
                        .get("out-data")
                        .and_then(|v| v.as_str())
                        .map(|s| String::from_utf8_lossy(&decode_base64(s)).to_string())
                        .unwrap_or_default();
                    let stderr = ret
                        .get("err-data")
                        .and_then(|v| v.as_str())
                        .map(|s| String::from_utf8_lossy(&decode_base64(s)).to_string())
                        .unwrap_or_default();
                    return Some(ExecResult {
                        exit_code,
                        stdout,
                        stderr,
                        duration_ms: start.elapsed().as_millis() as u64,
                        transport: "qemu-guest-agent".to_string(),
                    });
                }
            }
        }
    }
    None
}

/// Runs a shell command inside a running VM.
pub fn exec_in_vm(
    caps: &HostCapabilities,
    vm: &VmConfig,
    command: &str,
    timeout_secs: u64,
) -> Result<ExecResult, String> {
    exec_in_vm_with_lang(caps, vm, command, ScriptLanguage::Shell, timeout_secs)
}

/// Runs a Shell or PowerShell command inside a running VM via QEMU Guest Agent first, then SSH.
pub fn exec_in_vm_with_lang(
    caps: &HostCapabilities,
    vm: &VmConfig,
    command: &str,
    language: ScriptLanguage,
    timeout_secs: u64,
) -> Result<ExecResult, String> {
    let meta = load_runtime_meta(&caps.data_dir, &vm.id)
        .ok_or_else(|| format!("VM \"{}\" is not running. Start it first.", vm.name))?;

    // 1. Try QEMU Guest Agent (works without SSH keys or guest network)
    let agent_sock = agent_socket_path(&caps.data_dir, &vm.id);
    if agent_sock.exists() {
        if let Some(res) = qga_exec_in_vm(
            &agent_sock,
            command,
            language,
            vm.guest.is_windows(),
            timeout_secs,
        ) {
            return Ok(res);
        }
    }

    // 2. Fallback to SSH over user-mode hostfwd
    if meta.ssh_port == 0 {
        return Err(format!(
            "VM \"{}\" has no SSH port forwarding enabled and qemu-guest-agent is not responding.",
            vm.name
        ));
    }
    let ssh = caps
        .ssh_path
        .as_ref()
        .ok_or_else(|| "ssh client was not found on this PC.".to_string())?;

    let user = if vm.account_user.trim().is_empty() {
        "root"
    } else {
        vm.account_user.trim()
    };
    let port_str = meta.ssh_port.to_string();
    let connect_timeout = format!("ConnectTimeout={}", timeout_secs.clamp(2, 30));
    let remote_cmd = if vm.guest.is_windows() && language == ScriptLanguage::PowerShell {
        format!(
            "powershell -NoProfile -NonInteractive -Command \"{}\"",
            command.replace('"', "\\\"")
        )
    } else {
        command.to_string()
    };

    let args = vec![
        "-o".to_string(),
        "BatchMode=yes".to_string(),
        "-o".to_string(),
        "StrictHostKeyChecking=no".to_string(),
        "-o".to_string(),
        "UserKnownHostsFile=/dev/null".to_string(),
        "-o".to_string(),
        connect_timeout,
        "-p".to_string(),
        port_str,
        format!("{}@127.0.0.1", user),
        remote_cmd,
    ];

    let (code, stdout, stderr, duration_ms) =
        run_command_with_timeout(ssh, &args, timeout_secs.clamp(2, 300))?;

    if code == 255 && (stderr.contains("Connection refused") || stderr.contains("Connection reset"))
    {
        return Err(format!(
            "VM \"{}\" is running (PID {}, QMP ready), but neither qemu-guest-agent nor SSH on 127.0.0.1:{} is accepting connections yet. Use vmstudio_screenshot + vmstudio_type_text or vmstudio_console_write to interact with a freshly booted ISO.",
            vm.name, meta.pid, meta.ssh_port
        ));
    }

    Ok(ExecResult {
        exit_code: code,
        stdout,
        stderr,
        duration_ms,
        transport: format!("ssh://{}@127.0.0.1:{}", user, meta.ssh_port),
    })
}

/// Runs an external command with piped stdout/stderr and a hard wall-clock timeout.
fn run_command_with_timeout(
    program: &Path,
    args: &[String],
    timeout_secs: u64,
) -> Result<(i32, String, String, u64), String> {
    let start = Instant::now();
    let mut child = Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("Failed starting {}: {}", program.display(), e))?;

    let mut child_out = child.stdout.take();
    let mut child_err = child.stderr.take();

    let out_handle = thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(mut r) = child_out.take() {
            let _ = r.read_to_end(&mut buf);
        }
        buf
    });
    let err_handle = thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(mut r) = child_err.take() {
            let _ = r.read_to_end(&mut buf);
        }
        buf
    });

    let deadline = start + Duration::from_secs(timeout_secs.max(1));
    let mut timed_out = false;
    let status = loop {
        match child.try_wait() {
            Ok(Some(st)) => break Some(st),
            Ok(None) => {
                if Instant::now() >= deadline {
                    timed_out = true;
                    let _ = child.kill();
                    let _ = child.wait();
                    break None;
                }
                thread::sleep(Duration::from_millis(50));
            }
            Err(e) => {
                let _ = child.kill();
                return Err(format!("Failed waiting on process: {}", e));
            }
        }
    };

    let stdout_bytes = out_handle.join().unwrap_or_default();
    let stderr_bytes = err_handle.join().unwrap_or_default();
    let stdout = String::from_utf8_lossy(&stdout_bytes).to_string();
    let mut stderr = String::from_utf8_lossy(&stderr_bytes).to_string();
    let duration_ms = start.elapsed().as_millis() as u64;

    if timed_out {
        if !stderr.is_empty() && !stderr.ends_with('\n') {
            stderr.push('\n');
        }
        stderr.push_str(&format!("Timed out after {}s.", timeout_secs));
        return Ok((124, stdout, stderr, duration_ms));
    }

    let code = status.and_then(|s| s.code()).unwrap_or(-1);
    Ok((code, stdout, stderr, duration_ms))
}

/// Copies host files into a VM's shared folder (`/media/VMStudio` backing directory).
pub fn send_files_to_vm(
    caps: &HostCapabilities,
    vm: &VmConfig,
    paths: &[String],
) -> Result<Vec<String>, String> {
    let dest_dir = vm
        .shared_folders
        .first()
        .map(|s| PathBuf::from(&s.host_path))
        .unwrap_or_else(|| caps.data_dir.join("shared").join(&vm.id));
    fs::create_dir_all(&dest_dir).map_err(|e| e.to_string())?;
    let mut copied = Vec::new();
    for src_str in paths {
        let src = Path::new(src_str);
        if !src.exists() {
            return Err(format!("{} isn't a file or folder on this PC.", src_str));
        }
        let fname = src
            .file_name()
            .ok_or_else(|| format!("Invalid path: {}", src_str))?;
        let dst = dest_dir.join(fname);
        if src.is_file() {
            fs::copy(src, &dst).map_err(|e| e.to_string())?;
            copied.push(dst.to_string_lossy().to_string());
        } else {
            return Err(format!("Folder copy not yet supported for {}", src_str));
        }
    }
    Ok(copied)
}

/// Explicit target for Hub scripts so a missing VM can never silently fall back to the host PC.
pub enum HubScriptTarget<'a> {
    ThisPc,
    Vm(&'a VmConfig),
}

/// Runs a Hub script on This PC or inside a target VM, honoring `timeout_seconds`.
pub fn run_hub_script(
    caps: &HostCapabilities,
    script_body: &str,
    language: ScriptLanguage,
    target: HubScriptTarget<'_>,
    timeout_seconds: u32,
) -> ScriptRun {
    let started_at = Utc::now();
    let t0 = Instant::now();
    let timeout = (timeout_seconds.max(1)) as u64;

    match target {
        HubScriptTarget::Vm(vm) => {
            if language == ScriptLanguage::PowerShell && !vm.guest.is_windows() {
                return ScriptRun {
                    id: Uuid::new_v4().to_string(),
                    target_label: vm.name.clone(),
                    started_at,
                    duration_ms: 0,
                    exit_code: 1,
                    status: ScriptRunStatus::Failed,
                    output: format!("{} can't run PowerShell scripts.", vm.name),
                };
            }
            match exec_in_vm_with_lang(caps, vm, script_body, language, timeout) {
                Ok(res) => ScriptRun {
                    id: Uuid::new_v4().to_string(),
                    target_label: vm.name.clone(),
                    started_at,
                    duration_ms: res.duration_ms,
                    exit_code: res.exit_code,
                    status: if res.exit_code == 0 {
                        ScriptRunStatus::Passed
                    } else {
                        ScriptRunStatus::Failed
                    },
                    output: combine_output(&res.stdout, &res.stderr),
                },
                Err(e) => ScriptRun {
                    id: Uuid::new_v4().to_string(),
                    target_label: vm.name.clone(),
                    started_at,
                    duration_ms: t0.elapsed().as_millis() as u64,
                    exit_code: 1,
                    status: ScriptRunStatus::Failed,
                    output: e,
                },
            }
        }
        HubScriptTarget::ThisPc => {
            if language == ScriptLanguage::PowerShell {
                return ScriptRun {
                    id: Uuid::new_v4().to_string(),
                    target_label: "This PC".to_string(),
                    started_at,
                    duration_ms: 0,
                    exit_code: 1,
                    status: ScriptRunStatus::Failed,
                    output: "PowerShell scripts don't run on Linux host.".to_string(),
                };
            }
            let args = vec!["-c".to_string(), script_body.to_string()];
            match run_command_with_timeout(Path::new("/bin/bash"), &args, timeout) {
                Ok((code, stdout, stderr, duration_ms)) => ScriptRun {
                    id: Uuid::new_v4().to_string(),
                    target_label: "This PC".to_string(),
                    started_at,
                    duration_ms,
                    exit_code: code,
                    status: if code == 0 {
                        ScriptRunStatus::Passed
                    } else {
                        ScriptRunStatus::Failed
                    },
                    output: combine_output(&stdout, &stderr),
                },
                Err(e) => ScriptRun {
                    id: Uuid::new_v4().to_string(),
                    target_label: "This PC".to_string(),
                    started_at,
                    duration_ms: t0.elapsed().as_millis() as u64,
                    exit_code: 1,
                    status: ScriptRunStatus::Failed,
                    output: e,
                },
            }
        }
    }
}

/// Clones a stopped VM into an ephemeral VM, boots it headless, runs the script, then destroys the clone.
pub fn run_hub_script_on_cloned_vm(
    caps: &HostCapabilities,
    script_body: &str,
    language: ScriptLanguage,
    source_vm: &VmConfig,
    all_vms: &[VmConfig],
    timeout_seconds: u32,
) -> ScriptRun {
    let started_at = Utc::now();
    let t0 = Instant::now();
    let label = format!("{} (ephemeral clone)", source_vm.name);

    if load_runtime_meta(&caps.data_dir, &source_vm.id).is_some() {
        return ScriptRun {
            id: Uuid::new_v4().to_string(),
            target_label: label,
            started_at,
            duration_ms: 0,
            exit_code: 1,
            status: ScriptRunStatus::Failed,
            output: format!(
                "Shut down \"{}\" before running with 'Clone each run'.",
                source_vm.name
            ),
        };
    }

    let mut temp_vm = source_vm.clone();
    temp_vm.id = format!("vm-ephemeral-{}", &Uuid::new_v4().to_string()[..8]);
    temp_vm.name = label.clone();
    temp_vm.ssh_host_port = next_free_ssh_port(all_vms);
    temp_vm.disk_path = runtime_dir(&caps.data_dir)
        .join(format!("{}.qcow2", temp_vm.id))
        .to_string_lossy()
        .to_string();

    if let Err(e) = clone_disk_image(caps, &source_vm.disk_path, &temp_vm.disk_path) {
        return ScriptRun {
            id: Uuid::new_v4().to_string(),
            target_label: label,
            started_at,
            duration_ms: t0.elapsed().as_millis() as u64,
            exit_code: 1,
            status: ScriptRunStatus::Failed,
            output: format!("Failed cloning VM disk: {}", e),
        };
    }

    if let Err(e) = start_vm_process(caps, &temp_vm, true) {
        let _ = delete_vm_files(caps, &temp_vm);
        return ScriptRun {
            id: Uuid::new_v4().to_string(),
            target_label: label,
            started_at,
            duration_ms: t0.elapsed().as_millis() as u64,
            exit_code: 1,
            status: ScriptRunStatus::Failed,
            output: format!("Failed starting ephemeral clone: {}", e),
        };
    }

    // Wait up to 45s for QGA or SSH inside the cloned VM to accept connections
    let wait_deadline = Instant::now() + Duration::from_secs(45);
    let mut ready = false;
    while Instant::now() < wait_deadline {
        if exec_in_vm(caps, &temp_vm, "true", 4).is_ok() {
            ready = true;
            break;
        }
        thread::sleep(Duration::from_secs(2));
    }

    let run = if ready {
        run_hub_script(
            caps,
            script_body,
            language,
            HubScriptTarget::Vm(&temp_vm),
            timeout_seconds,
        )
    } else {
        ScriptRun {
            id: Uuid::new_v4().to_string(),
            target_label: label,
            started_at,
            duration_ms: t0.elapsed().as_millis() as u64,
            exit_code: 1,
            status: ScriptRunStatus::Failed,
            output: "Ephemeral clone booted, but qemu-guest-agent / SSH did not become ready within 45s."
                .to_string(),
        }
    };

    let _ = stop_vm_process(caps, &temp_vm.id, true);
    let _ = fs::remove_file(&temp_vm.disk_path);
    let _ = delete_vm_files(caps, &temp_vm);
    run
}

fn combine_output(stdout: &str, stderr: &str) -> String {
    let combined = if stderr.trim().is_empty() {
        stdout.to_string()
    } else if stdout.trim().is_empty() {
        stderr.to_string()
    } else {
        format!("{}\n{}", stdout.trim_end(), stderr.trim_end())
    };
    if combined.trim().is_empty() {
        "(no output)".to_string()
    } else {
        combined
    }
}

pub fn read_vm_log_tail(data_dir: &Path, vm_id: &str, max_lines: usize) -> Vec<String> {
    let Some(bytes) = read_file_tail_bytes(&vm_log_path(data_dir, vm_id), 64 * 1024) else {
        return Vec::new();
    };
    let raw = String::from_utf8_lossy(&bytes);
    let mut lines: Vec<String> = raw.lines().rev().take(max_lines).map(|s| s.to_string()).collect();
    lines.reverse();
    lines
}

// ============================================================================
// REAL REMOTE COMPUTERS (SSH / Tailscale / Cloudflare Tunnel)
// ============================================================================

pub fn build_remote_ssh_args(
    comp: &RemoteComputer,
    command: &str,
    connect_timeout_secs: u64,
) -> Vec<String> {
    let mut args = vec![
        "-o".to_string(),
        "BatchMode=yes".to_string(),
        "-o".to_string(),
        "StrictHostKeyChecking=accept-new".to_string(),
        "-o".to_string(),
        format!("ConnectTimeout={}", connect_timeout_secs.clamp(2, 30)),
    ];
    if comp.port > 0 && comp.port != 22 {
        args.push("-p".to_string());
        args.push(comp.port.to_string());
    }
    if comp.use_ssh_key && !comp.key_path.trim().is_empty() {
        args.push("-i".to_string());
        args.push(comp.key_path.trim().to_string());
    }
    if comp.transport == RemoteTransport::CloudflareTunnel {
        args.push("-o".to_string());
        args.push("ProxyCommand=cloudflared access ssh --hostname %h".to_string());
    }
    let target = if comp.username.trim().is_empty() {
        comp.address.trim().to_string()
    } else {
        format!("{}@{}", comp.username.trim(), comp.address.trim())
    };
    args.push(target);
    args.push(command.to_string());
    args
}

/// Probes a remote computer over real SSH (or Tailscale / Cloudflare Tunnel) and returns host info.
pub fn connect_remote_computer(
    caps: &HostCapabilities,
    comp: &RemoteComputer,
) -> Result<String, String> {
    let ssh = caps
        .ssh_path
        .as_ref()
        .ok_or_else(|| "ssh client was not found on this PC.".to_string())?;
    if comp.transport == RemoteTransport::CloudflareTunnel
        && find_binary("cloudflared", &["/usr/bin/cloudflared", "/usr/local/bin/cloudflared"])
            .is_none()
    {
        return Err("cloudflared was not found in PATH (required for Cloudflare Tunnel).".into());
    }
    let probe = "printf '%s | %s' \"$(hostname)\" \"$(uname -sr)\"";
    let args = build_remote_ssh_args(comp, probe, 8);
    let (code, stdout, stderr, _) = run_command_with_timeout(ssh, &args, 12)?;
    if code == 0 {
        let info = stdout.trim().to_string();
        Ok(if info.is_empty() {
            "SSH connected".to_string()
        } else {
            info
        })
    } else {
        let msg = stderr.trim();
        Err(if msg.is_empty() {
            format!("SSH connection failed (exit {}).", code)
        } else {
            msg.to_string()
        })
    }
}

/// Executes a command on a remote computer over real SSH.
pub fn exec_remote_computer(
    caps: &HostCapabilities,
    comp: &RemoteComputer,
    command: &str,
    timeout_secs: u64,
) -> Result<ExecResult, String> {
    let ssh = caps
        .ssh_path
        .as_ref()
        .ok_or_else(|| "ssh client was not found on this PC.".to_string())?;
    let args = build_remote_ssh_args(comp, command, timeout_secs.clamp(3, 20));
    let (code, stdout, stderr, duration_ms) =
        run_command_with_timeout(ssh, &args, timeout_secs.clamp(5, 300))?;
    Ok(ExecResult {
        exit_code: code,
        stdout,
        stderr,
        duration_ms,
        transport: format!(
            "{}://{}@{}:{}",
            comp.transport.label(),
            comp.username,
            comp.address,
            comp.port
        ),
    })
}

// ============================================================================
// CONTAINERS (Docker / Podman)
// ============================================================================

pub fn container_engine_bin(caps: &HostCapabilities) -> Option<(&'static str, &PathBuf)> {
    container_engine_bin_for(caps, ContainerEnginePreference::Auto)
}

pub fn container_engine_bin_for(
    caps: &HostCapabilities,
    pref: ContainerEnginePreference,
) -> Option<(&'static str, &PathBuf)> {
    match pref {
        ContainerEnginePreference::Docker => caps.docker_path.as_ref().map(|p| ("docker", p)),
        ContainerEnginePreference::Podman => caps.podman_path.as_ref().map(|p| ("podman", p)),
        ContainerEnginePreference::Auto => {
            if let Some(p) = &caps.docker_path {
                Some(("docker", p))
            } else if let Some(p) = &caps.podman_path {
                Some(("podman", p))
            } else {
                None
            }
        }
    }
}

pub fn list_containers(
    caps: &HostCapabilities,
    pref: ContainerEnginePreference,
) -> Result<Vec<ContainerItem>, String> {
    let Some((engine, bin)) = container_engine_bin_for(caps, pref) else {
        return Ok(Vec::new());
    };
    let out = Command::new(bin)
        .args([
            "ps",
            "-a",
            "--format",
            "{{.ID}}\t{{.Names}}\t{{.Image}}\t{{.Status}}\t{{.Ports}}\t{{.Label \"com.docker.compose.project\"}}",
        ])
        .output()
        .map_err(|e| e.to_string())?;
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).trim().to_string());
    }
    let mut list = Vec::new();
    for line in String::from_utf8_lossy(&out.stdout).lines() {
        let cols: Vec<&str> = line.split('\t').collect();
        if cols.len() >= 4 {
            let status = cols[3].to_string();
            let paused = status.contains("(Paused)") || status.eq_ignore_ascii_case("Paused");
            let running = status.starts_with("Up") || paused;
            let project = cols
                .get(5)
                .map(|s| s.trim())
                .filter(|s| !s.is_empty() && *s != "<no value>")
                .map(|s| s.to_string());
            list.push(ContainerItem {
                id: cols[0].to_string(),
                name: cols[1].to_string(),
                image: cols[2].to_string(),
                status,
                ports: cols.get(4).copied().unwrap_or("").to_string(),
                running,
                paused,
                project,
                engine: engine.to_string(),
            });
        }
    }
    Ok(list)
}

pub fn container_action(
    caps: &HostCapabilities,
    pref: ContainerEnginePreference,
    action: &str,
    id: &str,
) -> Result<String, String> {
    let Some((_, bin)) = container_engine_bin_for(caps, pref) else {
        return Err("No container engine (docker or podman) found.".into());
    };
    // Podman refuses to stop or clean up a paused (frozen cgroup) container; unpause first if needed.
    if action == "stop" || action == "rm" {
        let _ = Command::new(bin)
            .args(["unpause", id])
            .stdin(Stdio::null())
            .output();
    }
    let args: Vec<&str> = match action {
        "rm" => vec!["rm", "-f", id],
        other => vec![other, id],
    };
    let out = Command::new(bin)
        .args(&args)
        .stdin(Stdio::null())
        .output()
        .map_err(|e| e.to_string())?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
    } else {
        Err(String::from_utf8_lossy(&out.stderr).trim().to_string())
    }
}

pub fn container_logs(
    caps: &HostCapabilities,
    pref: ContainerEnginePreference,
    id: &str,
) -> Result<String, String> {
    let Some((_, bin)) = container_engine_bin_for(caps, pref) else {
        return Err("No container engine found.".into());
    };
    let out = Command::new(bin)
        .args(["logs", "--tail", "200", id])
        .stdin(Stdio::null())
        .output()
        .map_err(|e| e.to_string())?;
    let mut text = String::from_utf8_lossy(&out.stdout).to_string();
    let err = String::from_utf8_lossy(&out.stderr);
    if !err.is_empty() {
        text.push_str(&err);
    }
    Ok(text)
}

/// Finds a free local TCP port starting at `preferred` so container creation doesn't fail on port conflicts.
pub fn find_available_host_port(preferred: u16) -> u16 {
    let start = preferred.max(1024);
    for port in start..=65534 {
        if std::net::TcpListener::bind(("127.0.0.1", port)).is_ok() {
            return port;
        }
    }
    start
}

#[allow(clippy::too_many_arguments)]
pub fn container_run(
    caps: &HostCapabilities,
    pref: ContainerEnginePreference,
    image: &str,
    name: Option<&str>,
    host_port: Option<u16>,
    container_port: Option<u16>,
    cpu_limit: Option<u32>,
    memory_limit_gb: Option<u32>,
) -> Result<String, String> {
    let Some((engine, bin)) = container_engine_bin_for(caps, pref) else {
        return Err("No container engine (docker or podman) found.".into());
    };
    let image_ref = image.trim();
    if image_ref.is_empty() {
        return Err("Enter a container image name.".into());
    }
    let qualified_image = if engine == "podman" && !image_ref.contains('/') {
        format!("docker.io/library/{}", image_ref)
    } else {
        image_ref.to_string()
    };

    let lower = image_ref.to_ascii_lowercase();
    let mut args = vec!["run".to_string(), "-d".to_string()];

    // Keep interactive base images alive instead of exiting immediately
    let base_name = lower.split(':').next().unwrap_or("");
    let is_interactive_base = matches!(
        base_name,
        "ubuntu" | "debian" | "alpine" | "fedora" | "archlinux" | "python" | "node"
    );
    if is_interactive_base {
        args.push("-t".into());
        args.push("-i".into());
    }

    // Provide a default dev password for official postgres images so startup succeeds
    if base_name == "postgres" {
        args.push("-e".into());
        args.push("POSTGRES_PASSWORD=postgres".into());
    }

    if let Some(n) = name {
        if !n.trim().is_empty() {
            args.push("--name".into());
            args.push(n.trim().to_string());
        }
    }
    if let Some(cpus) = cpu_limit {
        if cpus > 0 {
            args.push("--cpus".into());
            args.push(cpus.to_string());
        }
    }
    if let Some(mem_gb) = memory_limit_gb {
        if mem_gb > 0 {
            args.push("--memory".into());
            args.push(format!("{}g", mem_gb));
        }
    }
    if let (Some(hp), Some(cp)) = (host_port, container_port) {
        if hp > 0 && cp > 0 {
            let free_hp = find_available_host_port(hp);
            args.push("-p".into());
            args.push(format!("{}:{}", free_hp, cp));
        }
    }
    args.push(qualified_image);
    let out = Command::new(bin)
        .args(&args)
        .stdin(Stdio::null())
        .output()
        .map_err(|e| e.to_string())?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
    } else {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
        Err(if !stderr.is_empty() { stderr } else { stdout })
    }
}

pub fn container_exec(
    caps: &HostCapabilities,
    pref: ContainerEnginePreference,
    id: &str,
    cmd: &str,
) -> Result<String, String> {
    let Some((_, bin)) = container_engine_bin_for(caps, pref) else {
        return Err("No container engine found.".into());
    };
    let out = Command::new(bin)
        .args(["exec", id, "/bin/sh", "-c", cmd])
        .output()
        .map_err(|e| e.to_string())?;
    let mut text = String::from_utf8_lossy(&out.stdout).to_string();
    let err = String::from_utf8_lossy(&out.stderr);
    if !err.is_empty() {
        text.push_str(&err);
    }
    if out.status.success() {
        Ok(text)
    } else {
        Err(text)
    }
}

fn file_stamp(path: &Path) -> Option<(SystemTime, u64)> {
    let meta = fs::metadata(path).ok()?;
    Some((meta.modified().ok()?, meta.len()))
}

/// Live VM state tracker used by the GUI to synchronize phases, runtime meta, and logs with runtime/*.json.
pub struct VmRuntimeTracker {
    pub data_dir: PathBuf,
    pub phases: HashMap<String, VmPhase>,
    pub metas: HashMap<String, VmRuntimeMeta>,
    pub logs: HashMap<String, Vec<String>>,
    pub console_tails: HashMap<String, String>,
    log_stamps: HashMap<String, Option<(SystemTime, u64)>>,
    console_stamps: HashMap<String, Option<(SystemTime, u64)>>,
    pub last_sync: Instant,
}

impl VmRuntimeTracker {
    pub fn new(data_dir: PathBuf) -> Self {
        Self {
            data_dir,
            phases: HashMap::new(),
            metas: HashMap::new(),
            logs: HashMap::new(),
            console_tails: HashMap::new(),
            log_stamps: HashMap::new(),
            console_stamps: HashMap::new(),
            last_sync: Instant::now() - Duration::from_secs(10),
        }
    }

    pub fn phase(&self, vm_id: &str) -> VmPhase {
        self.phases.get(vm_id).copied().unwrap_or(VmPhase::Stopped)
    }

    pub fn meta(&self, vm_id: &str) -> Option<&VmRuntimeMeta> {
        self.metas.get(vm_id)
    }

    pub fn console_tail(&self, vm_id: &str) -> &str {
        self.console_tails
            .get(vm_id)
            .map(|s| s.as_str())
            .unwrap_or("")
    }

    pub fn sync(&mut self, vms: &[VmConfig]) {
        if self.last_sync.elapsed() < Duration::from_millis(350) {
            return;
        }
        self.last_sync = Instant::now();
        for vm in vms {
            // Preserve transitional UI phases until background jobs complete
            let current = self.phase(&vm.id);
            if matches!(current, VmPhase::Starting | VmPhase::Stopping | VmPhase::Saving) {
                continue;
            }
            if let Some(meta) = load_runtime_meta(&self.data_dir, &vm.id) {
                let phase = if meta.paused {
                    VmPhase::Paused
                } else {
                    VmPhase::Running
                };
                self.phases.insert(vm.id.clone(), phase);
                self.metas.insert(vm.id.clone(), meta);

                let log_stamp = file_stamp(&vm_log_path(&self.data_dir, &vm.id));
                if self.log_stamps.get(&vm.id).copied().flatten() != log_stamp {
                    self.log_stamps.insert(vm.id.clone(), log_stamp);
                    let tail = read_vm_log_tail(&self.data_dir, &vm.id, 200);
                    if !tail.is_empty() {
                        self.logs.insert(vm.id.clone(), tail);
                    }
                }

                let con_stamp = file_stamp(&console_log_path(&self.data_dir, &vm.id));
                if self.console_stamps.get(&vm.id).copied().flatten() != con_stamp {
                    self.console_stamps.insert(vm.id.clone(), con_stamp);
                    let console = console_read_tail(&self.data_dir, &vm.id, 4000);
                    if !console.is_empty() {
                        self.console_tails.insert(vm.id.clone(), console);
                    }
                }
            } else {
                self.metas.remove(&vm.id);
                if has_suspended_state(&self.data_dir, &vm.id) {
                    self.phases.insert(vm.id.clone(), VmPhase::Suspended);
                } else {
                    self.phases.insert(vm.id.clone(), VmPhase::Stopped);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{GuestOs, PortForward};

    #[test]
    fn tail_utf8_safe_never_panics_on_multibyte_boundaries() {
        // Box-drawing characters are 3 bytes each; emojis are 4 bytes each
        let sample = "┌──────┐\n│ VM 🚀 │\n└──────┘";
        for max_bytes in 0..=sample.len() + 4 {
            let tail = tail_utf8_safe(sample, max_bytes);
            assert!(sample.ends_with(&tail));
            assert!(tail.len() <= max_bytes || max_bytes == 0 && tail.is_empty());
        }
    }

    #[test]
    fn escape_qemu_opt_doubles_commas() {
        assert_eq!(
            escape_qemu_opt("/home/user/My, VMs/disk,1.qcow2"),
            "/home/user/My,, VMs/disk,,1.qcow2"
        );
    }

    #[test]
    fn snapshot_tag_is_consistent_and_safe() {
        assert_eq!(snapshot_tag("Snapshot 1"), "Snapshot_1");
        assert_eq!(snapshot_tag("  before / upgrade! "), "before___upgrade");
        assert_eq!(snapshot_tag("   "), "snapshot");
    }

    #[test]
    fn hmp_error_detection_catches_qemu_failures() {
        assert!(!is_hmp_error(""));
        assert!(is_hmp_error("Error: Could not find snapshot 'foo'"));
        assert!(is_hmp_error("Device 'disk0' is writable but does not support snapshots"));
        assert!(is_hmp_error("No block device can accept snapshots"));
    }

    #[test]
    fn scale_pixel_to_qmp_abs_maps_corners_and_center() {
        assert_eq!(scale_pixel_to_qmp_abs(0, 1280), 0);
        assert_eq!(scale_pixel_to_qmp_abs(1279, 1280), 32767);
        assert_eq!(scale_pixel_to_qmp_abs(640, 1280), 16396);
        assert_eq!(scale_pixel_to_qmp_abs(-50, 1280), 0);
        assert_eq!(scale_pixel_to_qmp_abs(9999, 1280), 32767);
    }

    #[test]
    fn load_library_preserves_corrupt_file_instead_of_wiping() {
        let tmp_dir = std::env::temp_dir().join(format!("vmstudio-test-{}", Uuid::new_v4()));
        fs::create_dir_all(&tmp_dir).unwrap();
        let lib = library_path(&tmp_dir);
        fs::write(&lib, "{ this is corrupt json").unwrap();

        let store = load_library_from_dir(&tmp_dir);
        assert!(store.vms.is_empty());
        // Original corrupt file was NOT overwritten with empty defaults
        assert_eq!(fs::read_to_string(&lib).unwrap(), "{ this is corrupt json");
        // Backup copy was created
        let has_backup = fs::read_dir(&tmp_dir)
            .unwrap()
            .flatten()
            .any(|e| e.file_name().to_string_lossy().starts_with("library.json.corrupt."));
        assert!(has_backup);

        let _ = fs::remove_dir_all(&tmp_dir);
    }

    #[test]
    fn build_qemu_args_includes_fixed_display_and_escaped_paths() {
        let tmp_dir = std::env::temp_dir().join(format!("vmstudio-args-{}", Uuid::new_v4()));
        let caps = HostCapabilities {
            qemu_path: Some(PathBuf::from("/usr/bin/qemu-system-x86_64")),
            qemu_img_path: Some(PathBuf::from("/usr/bin/qemu-img")),
            docker_path: None,
            podman_path: None,
            ssh_path: None,
            kvm_available: false,
            host_cpus: 4,
            host_ram_total_mb: 8192,
            host_ram_avail_mb: 4096,
            data_dir: tmp_dir.clone(),
            exe_path: PathBuf::from("/usr/bin/vm-studio"),
        };
        let vm = VmConfig {
            id: "vm-test-1".into(),
            name: "Dev, Box".into(),
            guest: GuestOs::UbuntuDesktop,
            location: tmp_dir.to_string_lossy().to_string(),
            disk_path: "/tmp/a,b/disk.qcow2".into(),
            iso_path: String::new(),
            cpu_count: 2,
            memory_mb: 2048,
            disk_limit_gb: 20,
            gpu_acceleration: false,
            nested_virtualization: false,
            speakers_enabled: true,
            microphone_enabled: true,
            network_enabled: true,
            terminal_only: false,
            display_sizing: DisplaySizing::Fixed,
            display_width: 1923, // should align down to 1920
            display_height: 1080,
            account_user: "dev".into(),
            ssh_host_port: 2222,
            agent_control_enabled: true,
            shared_folders: vec![],
            port_forwards: vec![PortForward {
                id: "pf1".into(),
                label: "HTTP".into(),
                host_port: 8080,
                guest_port: 80,
            }],
            snapshots: vec![],
            created_at: Utc::now(),
            last_started_at: None,
        };
        let args = build_qemu_args_with_mode(&caps, &vm, LaunchDisplayMode::GtkSoftware, false);
        assert!(args.iter().any(|a| a.contains("guest=Dev,, Box")));
        assert!(args.iter().any(|a| a.contains("file=/tmp/a,,b/disk.qcow2")));
        assert!(args.iter().any(|a| a == "virtio-gpu-pci,xres=1920,yres=1080"));
        assert!(args.iter().any(|a| a == "hda-duplex,audiodev=snd0"));
        let _ = fs::remove_dir_all(&tmp_dir);
    }

    #[test]
    fn host_script_enforces_timeout() {
        let caps = detect_host_capabilities();
        let run = run_hub_script(
            &caps,
            "sleep 5",
            ScriptLanguage::Shell,
            HubScriptTarget::ThisPc,
            1,
        );
        assert_eq!(run.status, ScriptRunStatus::Failed);
        assert_eq!(run.exit_code, 124);
        assert!(run.output.contains("Timed out"));
    }

    #[test]
    fn remote_ssh_args_include_key_port_and_cloudflare_proxy() {
        let comp = RemoteComputer {
            id: "r1".into(),
            name: "CF Host".into(),
            address: "ssh.example.com".into(),
            port: 2222,
            username: "admin".into(),
            transport: RemoteTransport::CloudflareTunnel,
            use_ssh_key: true,
            key_path: "/home/u/.ssh/id_ed25519".into(),
            state: RemoteConnectionState::Disconnected,
            host_info: None,
            last_connected: None,
        };
        let args = build_remote_ssh_args(&comp, "uptime", 5);
        assert!(args.contains(&"-p".to_string()));
        assert!(args.contains(&"2222".to_string()));
        assert!(args.contains(&"-i".to_string()));
        assert!(args.contains(&"/home/u/.ssh/id_ed25519".to_string()));
        assert!(args.iter().any(|a| a.contains("cloudflared access ssh")));
        assert!(args.contains(&"admin@ssh.example.com".to_string()));
    }

    #[test]
    fn read_file_tail_bytes_reads_only_tail() {
        let tmp_file = std::env::temp_dir().join(format!("vmstudio-tail-{}.log", Uuid::new_v4()));
        fs::write(&tmp_file, b"0123456789abcdefghij").unwrap();
        assert_eq!(
            read_file_tail_bytes(&tmp_file, 6).unwrap(),
            b"efghij".to_vec()
        );
        assert_eq!(
            read_file_tail_bytes(&tmp_file, 100).unwrap(),
            b"0123456789abcdefghij".to_vec()
        );
        assert_eq!(read_file_tail_bytes(&tmp_file, 0).unwrap(), Vec::<u8>::new());
        let _ = fs::remove_file(&tmp_file);
    }
}
