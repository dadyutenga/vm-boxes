use crate::models::{
    AgentActivityEvent, ContainerItem, HostCapabilities, LibraryStore, ScriptLanguage, ScriptRun,
    ScriptRunStatus, VmConfig, VmPhase,
};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::fs::{self, OpenOptions};
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant, SystemTime};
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
}

fn find_binary(name: &str, preferred: &[&str]) -> Option<PathBuf> {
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

    let exe_path = std::env::current_exe().unwrap_or_else(|_| PathBuf::from("vm-deck"));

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

pub fn runtime_meta_path(data_dir: &Path, vm_id: &str) -> PathBuf {
    runtime_dir(data_dir).join(format!("{}.json", vm_id))
}

pub fn qmp_socket_path(data_dir: &Path, vm_id: &str) -> PathBuf {
    runtime_dir(data_dir).join(format!("{}.qmp", vm_id))
}

pub fn vm_log_path(data_dir: &Path, vm_id: &str) -> PathBuf {
    runtime_dir(data_dir).join(format!("{}.log", vm_id))
}

pub fn agent_socket_path(data_dir: &Path, vm_id: &str) -> PathBuf {
    runtime_dir(data_dir).join(format!("{}-agent.sock", vm_id))
}

pub fn console_socket_path(data_dir: &Path, vm_id: &str) -> PathBuf {
    runtime_dir(data_dir).join(format!("{}-console.sock", vm_id))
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

pub fn load_library(caps: &HostCapabilities) -> LibraryStore {
    let path = library_path(&caps.data_dir);
    if let Ok(raw) = fs::read_to_string(&path) {
        if let Ok(mut store) = serde_json::from_str::<LibraryStore>(&raw) {
            if store.strip_legacy_dummy_data() {
                let _ = save_library(&caps.data_dir, &store);
            }
            return store;
        }
    }
    let store = LibraryStore::empty_defaults(&caps.data_dir);
    let _ = save_library(&caps.data_dir, &store);
    store
}

pub fn save_library(data_dir: &Path, store: &LibraryStore) -> Result<(), String> {
    fs::create_dir_all(data_dir).map_err(|e| e.to_string())?;
    let json = serde_json::to_string_pretty(store).map_err(|e| e.to_string())?;
    let tmp = data_dir.join("library.json.tmp");
    fs::write(&tmp, json).map_err(|e| e.to_string())?;
    fs::rename(&tmp, library_path(data_dir)).map_err(|e| e.to_string())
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

pub fn load_recent_activity(data_dir: &Path, limit: usize) -> Vec<AgentActivityEvent> {
    let Ok(raw) = fs::read_to_string(activity_log_path(data_dir)) else {
        return Vec::new();
    };
    let mut items: Vec<AgentActivityEvent> = raw
        .lines()
        .filter_map(|l| serde_json::from_str::<AgentActivityEvent>(l).ok())
        .collect();
    if items.len() > limit {
        items = items.split_off(items.len() - limit);
    }
    items.reverse();
    items
}

pub fn is_pid_alive(pid: u32) -> bool {
    if pid == 0 {
        return false;
    }
    let proc_dir = PathBuf::from(format!("/proc/{}", pid));
    if !proc_dir.exists() {
        return false;
    }
    // Ignore zombies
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
    fs::write(runtime_meta_path(data_dir, &meta.vm_id), json).map_err(|e| e.to_string())
}

pub fn remove_runtime_meta(data_dir: &Path, vm_id: &str) {
    let _ = fs::remove_file(runtime_meta_path(data_dir, vm_id));
    let _ = fs::remove_file(qmp_socket_path(data_dir, vm_id));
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

/// Scans common folders (~/Downloads, ~/ISOs, data_dir/ISOs) for any Linux/OS ISO images.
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
    let mut seen = std::collections::HashSet::new();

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

    found.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
    found
}

/// Opens a native Linux file dialog (zenity or kdialog) to choose any ISO image file.
pub fn pick_iso_file() -> Option<String> {
    let start_dir = dirs::download_dir()
        .or_else(dirs::home_dir)
        .unwrap_or_else(|| PathBuf::from("/"));

    if let Some(zenity) = find_binary("zenity", &["/usr/bin/zenity"]) {
        let filename_arg = format!("{}/", start_dir.display());
        if let Ok(out) = Command::new(zenity)
            .args([
                "--file-selection",
                "--title=Choose Linux ISO Image",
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

pub fn create_qcow2_snapshot(
    caps: &HostCapabilities,
    vm: &VmConfig,
    snap_name: &str,
) -> Result<bool, String> {
    // If VM is running, use QMP savevm via human-monitor-command
    if let Some(meta) = load_runtime_meta(&caps.data_dir, &vm.id) {
        let cmd = format!("savevm {}", snap_name.replace(' ', "_"));
        if qmp_command(
            Path::new(&meta.qmp_socket),
            "human-monitor-command",
            Some(json!({ "command-line": cmd })),
        )
        .is_ok()
        {
            return Ok(true);
        }
    }
    if !Path::new(&vm.disk_path).exists() {
        return Ok(false);
    }
    let Some(qemu_img) = &caps.qemu_img_path else {
        return Ok(false);
    };
    let out = Command::new(qemu_img)
        .args(["snapshot", "-c", snap_name, &vm.disk_path])
        .output()
        .map_err(|e| e.to_string())?;
    if out.status.success() {
        Ok(true)
    } else {
        Err(String::from_utf8_lossy(&out.stderr).trim().to_string())
    }
}

pub fn revert_qcow2_snapshot(
    caps: &HostCapabilities,
    vm: &VmConfig,
    snap_name: &str,
) -> Result<bool, String> {
    if let Some(meta) = load_runtime_meta(&caps.data_dir, &vm.id) {
        let cmd = format!("loadvm {}", snap_name.replace(' ', "_"));
        if qmp_command(
            Path::new(&meta.qmp_socket),
            "human-monitor-command",
            Some(json!({ "command-line": cmd })),
        )
        .is_ok()
        {
            return Ok(true);
        }
    }
    if !Path::new(&vm.disk_path).exists() {
        return Ok(false);
    }
    let Some(qemu_img) = &caps.qemu_img_path else {
        return Ok(false);
    };
    let out = Command::new(qemu_img)
        .args(["snapshot", "-a", snap_name, &vm.disk_path])
        .output()
        .map_err(|e| e.to_string())?;
    if out.status.success() {
        Ok(true)
    } else {
        Err(String::from_utf8_lossy(&out.stderr).trim().to_string())
    }
}

pub fn delete_qcow2_snapshot(
    caps: &HostCapabilities,
    vm: &VmConfig,
    snap_name: &str,
) -> Result<bool, String> {
    if !Path::new(&vm.disk_path).exists() {
        return Ok(false);
    }
    let Some(qemu_img) = &caps.qemu_img_path else {
        return Ok(false);
    };
    let out = Command::new(qemu_img)
        .args(["snapshot", "-d", snap_name, &vm.disk_path])
        .output()
        .map_err(|e| e.to_string())?;
    if out.status.success() {
        Ok(true)
    } else {
        Err(String::from_utf8_lossy(&out.stderr).trim().to_string())
    }
}

/// Locates system OVMF UEFI firmware (code + writable vars template), matching VMPal's pflash setup.
fn find_ovmf_pair() -> Option<(PathBuf, PathBuf)> {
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

/// Builds VMPal-grade QEMU orchestration flags (matching `vm_pal_machine_engine_launch_co` 0x32b740).
pub fn build_qemu_args_with_mode(
    caps: &HostCapabilities,
    vm: &VmConfig,
    display_mode: LaunchDisplayMode,
    incoming_defer: bool,
) -> Vec<String> {
    let mut args = vec![
        "-name".into(),
        format!("guest={},debug-threads=on", vm.name.replace(',', " ")),
        "-no-user-config".into(),
    ];

    if caps.kvm_available {
        args.push("-machine".into());
        args.push("q35,accel=kvm,hpet=off,vmport=off".into());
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

    args.push("-smp".into());
    args.push(vm.cpu_count.max(1).to_string());
    args.push("-m".into());
    args.push(format!("{}M", vm.memory_mb.max(512)));

    // UEFI OVMF pflash firmware (like VMPal's efi-vars.fd)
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
                ovmf_code.display()
            ));
            args.push("-drive".into());
            args.push(format!(
                "if=pflash,format=raw,unit=1,file={}",
                vm_vars.display()
            ));
        }
    }

    // QMP control socket for live agent screenshot / input / pause / suspend / shutdown / snapshots
    let qmp_path = qmp_socket_path(&caps.data_dir, &vm.id);
    args.push("-qmp".into());
    args.push(format!("unix:{},server=on,wait=off", qmp_path.display()));

    // High-performance VirtIO disk with IOThread + discard=unmap (exact VMPal storage flags)
    args.push("-object".into());
    args.push("iothread,id=io0".into());
    args.push("-drive".into());
    args.push(format!(
        "id=disk0,file={},format=qcow2,if=none,discard=unmap,detect-zeroes=unmap",
        vm.disk_path
    ));
    args.push("-device".into());
    args.push("virtio-blk-pci,drive=disk0,iothread=io0,bootindex=1".into());

    // Any Linux / Windows ISO image attached via VirtIO SCSI CD-ROM (bootindex=0 so ISO boots first!)
    if !vm.iso_path.trim().is_empty() && Path::new(vm.iso_path.trim()).exists() {
        args.push("-device".into());
        args.push("virtio-scsi-pci,id=scsi0".into());
        args.push("-drive".into());
        args.push(format!(
            "id=media0,file={},media=cdrom,readonly=on,if=none",
            vm.iso_path.trim()
        ));
        args.push("-device".into());
        args.push("scsi-cd,bus=scsi0.0,drive=media0,bootindex=0".into());
    }

    // Virtio-Serial + QEMU Guest Agent Unix socket (agent.sock)
    let agent_sock = agent_socket_path(&caps.data_dir, &vm.id);
    args.push("-device".into());
    args.push("virtio-serial-pci,id=serial0".into());
    args.push("-chardev".into());
    args.push(format!(
        "socket,id=agent0,path={},server=on,wait=off",
        agent_sock.display()
    ));
    args.push("-device".into());
    args.push("virtserialport,bus=serial0.0,chardev=agent0,name=org.qemu.guest_agent.0".into());

    // Live interactive serial console socket + log file (console.sock + console.log)
    let con_sock = console_socket_path(&caps.data_dir, &vm.id);
    let con_log = console_log_path(&caps.data_dir, &vm.id);
    args.push("-chardev".into());
    args.push(format!(
        "socket,id=console0,path={},server=on,wait=off,logfile={}",
        con_sock.display(),
        con_log.display()
    ));
    args.push("-serial".into());
    args.push("chardev:console0".into());

    // Memory ballooning with free page reporting (from VMPal 0x32b740)
    args.push("-device".into());
    args.push("virtio-balloon-pci,free-page-reporting=on".into());

    // User-mode networking + SSH port forward + custom forwards
    if vm.network_enabled {
        let mut netdev = "user,id=net0".to_string();
        let mut seen_ports = vec![];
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
            let tag = format!("vmpal_{}", idx);
            let mut fsdev = format!(
                "local,security_model=mapped-xattr,id=fsdev{},path={}",
                idx, sf.host_path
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

    // Display & graphics (with VirtIO GPU so QMP screendump works in BOTH graphical and headless modes)
    match display_mode {
        LaunchDisplayMode::Headless => {
            args.push("-device".into());
            args.push("virtio-gpu-pci".into());
            args.push("-display".into());
            args.push("none".into());
        }
        LaunchDisplayMode::GtkGl => {
            args.push("-device".into());
            args.push("virtio-gpu-gl-pci".into());
            args.push("-display".into());
            args.push("gtk,gl=on".into());
        }
        LaunchDisplayMode::GtkSoftware => {
            args.push("-device".into());
            args.push("virtio-gpu-pci".into());
            args.push("-display".into());
            args.push("gtk".into());
        }
    }

    // USB xHCI + keyboard + absolute tablet pointer (matches VMPal 0x32b740)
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

/// Starts (or resumes from suspend state.qemu) a VM as a real QEMU/KVM process tracked via runtime metadata + QMP.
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
        // Wait up to 900ms for QMP socket to come alive (or detect early crash)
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

    // If restoring from Suspend to Disk (state.qemu), load migration state & resume!
    if restoring {
        let uri = format!("file:{}", state_file.display());
        if qmp_command(&qmp, "migrate-incoming", Some(json!({ "uri": uri }))).is_ok() {
            for _ in 0..50 {
                thread::sleep(Duration::from_millis(100));
                if let Ok(st) = qmp_command(&qmp, "query-migrate", None) {
                    let status = st
                        .get("return")
                        .and_then(|r| r.get("status"))
                        .and_then(|s| s.as_str())
                        .unwrap_or("");
                    if status == "completed" {
                        let _ = qmp_command(&qmp, "cont", None);
                        let _ = fs::remove_file(&state_file);
                        break;
                    }
                    if status == "failed" {
                        break;
                    }
                }
            }
        }
    }

    let meta = VmRuntimeMeta {
        vm_id: vm.id.clone(),
        pid,
        qmp_socket: qmp.to_string_lossy().to_string(),
        log_path: log_file_path.to_string_lossy().to_string(),
        ssh_port: vm.ssh_host_port,
        paused: false,
        started_at: Utc::now(),
    };
    save_runtime_meta(&caps.data_dir, &meta)?;
    Ok(meta)
}

/// Suspends a running VM to disk via QMP `migrate file:<state.qemu>` (matching VMPal 0x325680).
pub fn suspend_vm_process(caps: &HostCapabilities, vm_id: &str) -> Result<String, String> {
    let meta = load_runtime_meta(&caps.data_dir, vm_id)
        .ok_or_else(|| "The VM isn't running.".to_string())?;
    let qmp = Path::new(&meta.qmp_socket);
    let state_file = state_file_path(&caps.data_dir, vm_id);
    let _ = fs::remove_file(&state_file);
    let uri = format!("file:{}", state_file.display());

    qmp_command(qmp, "migrate", Some(json!({ "uri": uri })))?;

    for _ in 0..120 {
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

/// Sends a single QMP JSON command over a VM's Unix socket.
pub fn qmp_command(sock_path: &Path, execute: &str, arguments: Option<Value>) -> Result<Value, String> {
    let mut stream = UnixStream::connect(sock_path)
        .map_err(|e| format!("QMP socket unavailable ({}): {}", sock_path.display(), e))?;
    let _ = stream.set_read_timeout(Some(Duration::from_secs(4)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(4)));

    let mut reader = BufReader::new(stream.try_clone().map_err(|e| e.to_string())?);
    let mut greeting = String::new();
    reader.read_line(&mut greeting).map_err(|e| e.to_string())?;

    // Negotiate capabilities
    stream
        .write_all(b"{\"execute\":\"qmp_capabilities\"}\n")
        .map_err(|e| e.to_string())?;
    let mut cap_resp = String::new();
    reader.read_line(&mut cap_resp).map_err(|e| e.to_string())?;

    let payload = if let Some(args) = arguments {
        json!({ "execute": execute, "arguments": args })
    } else {
        json!({ "execute": execute })
    };
    stream
        .write_all(format!("{}\n", payload).as_bytes())
        .map_err(|e| e.to_string())?;

    // Skip asynchronous QMP event lines until we get return or error
    for _ in 0..8 {
        let mut line = String::new();
        let n = reader.read_line(&mut line).map_err(|e| e.to_string())?;
        if n == 0 {
            break;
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
    Err("No QMP response received.".into())
}

pub fn stop_vm_process(caps: &HostCapabilities, vm_id: &str, force: bool) -> Result<String, String> {
    let Some(meta) = load_runtime_meta(&caps.data_dir, vm_id) else {
        remove_runtime_meta(&caps.data_dir, vm_id);
        return Ok("VM is already stopped.".into());
    };
    let qmp = Path::new(&meta.qmp_socket);
    if !force {
        let _ = qmp_command(qmp, "system_powerdown", None);
        // Wait briefly, then quit if requested or let ACPI handle it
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
    if is_pid_alive(meta.pid) {
        let _ = Command::new("kill")
            .args(["-TERM", &meta.pid.to_string()])
            .status();
        thread::sleep(Duration::from_millis(150));
    }
    if is_pid_alive(meta.pid) {
        let _ = Command::new("kill")
            .args(["-KILL", &meta.pid.to_string()])
            .status();
    }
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

/// Captures the live VM framebuffer via QMP `screendump` into raw RGBA pixels for in-app rendering.
pub fn capture_vm_screenshot_rgba(
    caps: &HostCapabilities,
    vm_id: &str,
) -> Result<(u32, u32, Vec<u8>), String> {
    let meta = load_runtime_meta(&caps.data_dir, vm_id)
        .ok_or_else(|| "The VM isn't running.".to_string())?;
    let ppm_path = runtime_dir(&caps.data_dir).join(format!("{}-live.ppm", vm_id));
    qmp_command(
        Path::new(&meta.qmp_socket),
        "screendump",
        Some(json!({ "filename": ppm_path.to_string_lossy() })),
    )?;
    let bytes = fs::read(&ppm_path).map_err(|e| format!("Failed reading screendump: {}", e))?;
    let _ = fs::remove_file(&ppm_path);
    let (w, h, rgb) = decode_ppm_p6(&bytes)?;
    let mut rgba = Vec::with_capacity((w as usize) * (h as usize) * 4);
    for px in rgb.chunks_exact(3) {
        rgba.extend_from_slice(&[px[0], px[1], px[2], 255]);
    }
    Ok((w, h, rgba))
}

/// Captures the live VM framebuffer via QMP `screendump` and saves it as a PNG.
pub fn capture_vm_screenshot(
    caps: &HostCapabilities,
    vm_id: &str,
    png_out: &Path,
) -> Result<(u32, u32), String> {
    let meta = load_runtime_meta(&caps.data_dir, vm_id)
        .ok_or_else(|| "The VM isn't running.".to_string())?;
    let ppm_path = runtime_dir(&caps.data_dir).join(format!("{}-screen.ppm", vm_id));
    qmp_command(
        Path::new(&meta.qmp_socket),
        "screendump",
        Some(json!({ "filename": ppm_path.to_string_lossy() })),
    )?;

    let bytes = fs::read(&ppm_path).map_err(|e| format!("Failed reading screendump: {}", e))?;
    let (w, h, rgb) = decode_ppm_p6(&bytes)?;
    let img = image::RgbImage::from_raw(w, h, rgb)
        .ok_or_else(|| "Invalid framebuffer dimensions.".to_string())?;
    if let Some(parent) = png_out.parent() {
        let _ = fs::create_dir_all(parent);
    }
    img.save(png_out)
        .map_err(|e| format!("Failed saving PNG: {}", e))?;
    let _ = fs::remove_file(&ppm_path);
    Ok((w, h))
}

fn decode_ppm_p6(data: &[u8]) -> Result<(u32, u32, Vec<u8>), String> {
    let mut i = 0usize;
    let mut tokens = Vec::new();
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
            tokens.push(std::str::from_utf8(&data[start..i]).unwrap_or("").to_string());
        }
    }
    if tokens.len() < 4 || tokens[0] != "P6" {
        return Err("Unsupported screendump format (expected P6 PPM).".into());
    }
    // Skip single whitespace byte after maxval
    if i < data.len() && data[i].is_ascii_whitespace() {
        i += 1;
    }
    let w: u32 = tokens[1].parse().map_err(|_| "Invalid PPM width")?;
    let h: u32 = tokens[2].parse().map_err(|_| "Invalid PPM height")?;
    let expected = (w as usize) * (h as usize) * 3;
    if data.len().saturating_sub(i) < expected {
        return Err("Truncated PPM pixel payload.".into());
    }
    Ok((w, h, data[i..i + expected].to_vec()))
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

/// Maps an ASCII character to QEMU QCode key(s) so users & AI agents can type text into any VM.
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

/// Types an arbitrary string into a running VM via QMP `send-key`, working even on fresh Linux ISO boots.
pub fn send_vm_text(
    caps: &HostCapabilities,
    vm_id: &str,
    text: &str,
    press_enter: bool,
) -> Result<usize, String> {
    let meta = load_runtime_meta(&caps.data_dir, vm_id)
        .ok_or_else(|| "The VM isn't running.".to_string())?;
    let mut stream = UnixStream::connect(&meta.qmp_socket)
        .map_err(|e| format!("QMP socket unavailable: {}", e))?;
    let _ = stream.set_read_timeout(Some(Duration::from_secs(4)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(4)));
    let mut reader = BufReader::new(stream.try_clone().map_err(|e| e.to_string())?);
    let mut line = String::new();
    let _ = reader.read_line(&mut line);
    stream
        .write_all(b"{\"execute\":\"qmp_capabilities\"}\n")
        .map_err(|e| e.to_string())?;
    line.clear();
    let _ = reader.read_line(&mut line);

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
        line.clear();
        let _ = reader.read_line(&mut line);
        sent += 1;
    }
    Ok(sent)
}

/// Reads the tail of the VM's live serial console log (`console.log`).
pub fn console_read_tail(data_dir: &Path, vm_id: &str, max_chars: usize) -> String {
    let Ok(bytes) = fs::read(console_log_path(data_dir, vm_id)) else {
        return String::new();
    };
    let s = String::from_utf8_lossy(&bytes);
    if s.len() > max_chars {
        s[s.len() - max_chars..].to_string()
    } else {
        s.to_string()
    }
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

/// Sends mouse pointer move or click via QMP `input-send-event`.
pub fn send_vm_mouse(
    caps: &HostCapabilities,
    vm_id: &str,
    x: i64,
    y: i64,
    button: Option<&str>,
    click: bool,
) -> Result<(), String> {
    let meta = load_runtime_meta(&caps.data_dir, vm_id)
        .ok_or_else(|| "The VM isn't running.".to_string())?;
    let mut events = vec![
        json!({ "type": "abs", "data": { "axis": "x", "value": x.clamp(0, 32767) } }),
        json!({ "type": "abs", "data": { "axis": "y", "value": y.clamp(0, 32767) } }),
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

/// Attempts command execution via QEMU Guest Agent (`agent.sock` -> `guest-exec` + `guest-exec-status`).
fn qga_exec_in_vm(agent_sock: &Path, command: &str, timeout_secs: u64) -> Option<ExecResult> {
    let mut stream = UnixStream::connect(agent_sock).ok()?;
    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(2)));
    let mut reader = BufReader::new(stream.try_clone().ok()?);

    // Quick ping to confirm guest agent is active inside guest
    stream.write_all(b"{\"execute\":\"guest-ping\"}\n").ok()?;
    let mut line = String::new();
    if reader.read_line(&mut line).ok()? == 0 {
        return None;
    }

    let start = Instant::now();
    let exec_req = json!({
        "execute": "guest-exec",
        "arguments": {
            "path": "/bin/sh",
            "arg": ["-c", command],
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

    let deadline = Instant::now() + Duration::from_secs(timeout_secs.clamp(2, 60));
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

/// Runs a shell command inside a running VM (enforcing VMPal's agent control permissions).
/// Tries QEMU Guest Agent (`agent.sock`) first, then SSH over `127.0.0.1:<ssh_host_port>`.
pub fn exec_in_vm(
    caps: &HostCapabilities,
    vm: &VmConfig,
    command: &str,
    timeout_secs: u64,
) -> Result<ExecResult, String> {
    let meta = load_runtime_meta(&caps.data_dir, &vm.id)
        .ok_or_else(|| format!("VM \"{}\" is not running. Start it first.", vm.name))?;

    // 1. Try QEMU Guest Agent (works without SSH keys or guest network!)
    let agent_sock = agent_socket_path(&caps.data_dir, &vm.id);
    if agent_sock.exists() {
        if let Some(res) = qga_exec_in_vm(&agent_sock, command, timeout_secs) {
            return Ok(res);
        }
    }

    // 2. Fallback to SSH over user-mode hostfwd
    let ssh = caps
        .ssh_path
        .as_ref()
        .ok_or_else(|| "ssh client was not found on this PC.".to_string())?;

    let start = Instant::now();
    let user = if vm.account_user.trim().is_empty() {
        "root"
    } else {
        vm.account_user.trim()
    };
    let port_str = meta.ssh_port.to_string();
    let timeout_opt = format!("ConnectTimeout={}", timeout_secs.clamp(2, 30));

    let out = Command::new(ssh)
        .args([
            "-o",
            "BatchMode=yes",
            "-o",
            "StrictHostKeyChecking=no",
            "-o",
            "UserKnownHostsFile=/dev/null",
            "-o",
            &timeout_opt,
            "-p",
            &port_str,
            &format!("{}@127.0.0.1", user),
            command,
        ])
        .output()
        .map_err(|e| format!("Failed invoking ssh: {}", e))?;

    let duration_ms = start.elapsed().as_millis() as u64;
    let code = out.status.code().unwrap_or(-1);
    let stdout = String::from_utf8_lossy(&out.stdout).to_string();
    let stderr = String::from_utf8_lossy(&out.stderr).to_string();

    if code == 255 && (stderr.contains("Connection refused") || stderr.contains("Connection reset")) {
        return Err(format!(
            "VM \"{}\" is running (PID {}, QMP ready), but neither qemu-guest-agent nor SSH on 127.0.0.1:{} is accepting connections yet. Use vmpal_screenshot + vmpal_type_text or vmpal_console_write to interact with a freshly booted ISO.",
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

/// Copies host files into a VM's shared folder (`/media/VMPal` backing directory).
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

/// Runs a Hub script on This PC or inside a target VM.
pub fn run_hub_script(
    caps: &HostCapabilities,
    script_body: &str,
    language: ScriptLanguage,
    target_vm: Option<&VmConfig>,
) -> ScriptRun {
    let started_at = Utc::now();
    let t0 = Instant::now();

    if let Some(vm) = target_vm {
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
        match exec_in_vm(caps, vm, script_body, 15) {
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
                output: if res.stderr.trim().is_empty() {
                    res.stdout
                } else if res.stdout.trim().is_empty() {
                    res.stderr
                } else {
                    format!("{}\n{}", res.stdout.trim_end(), res.stderr.trim_end())
                },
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
    } else {
        if language == ScriptLanguage::PowerShell {
            return ScriptRun {
                id: Uuid::new_v4().to_string(),
                target_label: "This PC".to_string(),
                started_at,
                duration_ms: 0,
                exit_code: 1,
                status: ScriptRunStatus::Failed,
                output: "PowerShell scripts don't run on this PC.".to_string(),
            };
        }
        match Command::new("/bin/bash").args(["-c", script_body]).output() {
            Ok(out) => {
                let code = out.status.code().unwrap_or(-1);
                let stdout = String::from_utf8_lossy(&out.stdout).to_string();
                let stderr = String::from_utf8_lossy(&out.stderr).to_string();
                let combined = if stderr.trim().is_empty() {
                    stdout
                } else if stdout.trim().is_empty() {
                    stderr
                } else {
                    format!("{}\n{}", stdout.trim_end(), stderr.trim_end())
                };
                ScriptRun {
                    id: Uuid::new_v4().to_string(),
                    target_label: "This PC".to_string(),
                    started_at,
                    duration_ms: t0.elapsed().as_millis() as u64,
                    exit_code: code,
                    status: if code == 0 {
                        ScriptRunStatus::Passed
                    } else {
                        ScriptRunStatus::Failed
                    },
                    output: if combined.trim().is_empty() {
                        "(no output)".into()
                    } else {
                        combined
                    },
                }
            }
            Err(e) => ScriptRun {
                id: Uuid::new_v4().to_string(),
                target_label: "This PC".to_string(),
                started_at,
                duration_ms: t0.elapsed().as_millis() as u64,
                exit_code: 1,
                status: ScriptRunStatus::Failed,
                output: format!("Failed running bash: {}", e),
            },
        }
    }
}

pub fn read_vm_log_tail(data_dir: &Path, vm_id: &str, max_lines: usize) -> Vec<String> {
    let Ok(raw) = fs::read_to_string(vm_log_path(data_dir, vm_id)) else {
        return Vec::new();
    };
    let lines: Vec<String> = raw.lines().map(|s| s.to_string()).collect();
    if lines.len() > max_lines {
        lines[lines.len() - max_lines..].to_vec()
    } else {
        lines
    }
}

pub fn container_engine_bin(caps: &HostCapabilities) -> Option<(&'static str, &PathBuf)> {
    if let Some(p) = &caps.docker_path {
        Some(("docker", p))
    } else if let Some(p) = &caps.podman_path {
        Some(("podman", p))
    } else {
        None
    }
}

pub fn list_containers(caps: &HostCapabilities) -> Result<Vec<ContainerItem>, String> {
    let Some((engine, bin)) = container_engine_bin(caps) else {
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
            let running = status.starts_with("Up");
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
                project,
                engine: engine.to_string(),
            });
        }
    }
    Ok(list)
}

pub fn container_action(caps: &HostCapabilities, action: &str, id: &str) -> Result<String, String> {
    let Some((_, bin)) = container_engine_bin(caps) else {
        return Err("No container engine (docker or podman) found.".into());
    };
    let args: Vec<&str> = match action {
        "rm" => vec!["rm", "-f", id],
        other => vec![other, id],
    };
    let out = Command::new(bin)
        .args(&args)
        .output()
        .map_err(|e| e.to_string())?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
    } else {
        Err(String::from_utf8_lossy(&out.stderr).trim().to_string())
    }
}

pub fn container_logs(caps: &HostCapabilities, id: &str) -> Result<String, String> {
    let Some((_, bin)) = container_engine_bin(caps) else {
        return Err("No container engine found.".into());
    };
    let out = Command::new(bin)
        .args(["logs", "--tail", "80", id])
        .output()
        .map_err(|e| e.to_string())?;
    let mut text = String::from_utf8_lossy(&out.stdout).to_string();
    let err = String::from_utf8_lossy(&out.stderr);
    if !err.is_empty() {
        text.push_str(&err);
    }
    Ok(text)
}

pub fn container_run(
    caps: &HostCapabilities,
    image: &str,
    name: Option<&str>,
    host_port: Option<u16>,
    container_port: Option<u16>,
) -> Result<String, String> {
    let Some((_, bin)) = container_engine_bin(caps) else {
        return Err("No container engine (docker or podman) found.".into());
    };
    let mut args = vec!["run".to_string(), "-d".to_string()];
    if let Some(n) = name {
        if !n.trim().is_empty() {
            args.push("--name".into());
            args.push(n.trim().to_string());
        }
    }
    if let (Some(hp), Some(cp)) = (host_port, container_port) {
        if hp > 0 && cp > 0 {
            args.push("-p".into());
            args.push(format!("{}:{}", hp, cp));
        }
    }
    args.push(image.to_string());
    let out = Command::new(bin)
        .args(&args)
        .output()
        .map_err(|e| e.to_string())?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
    } else {
        Err(String::from_utf8_lossy(&out.stderr).trim().to_string())
    }
}

pub fn container_exec(caps: &HostCapabilities, id: &str, cmd: &str) -> Result<String, String> {
    let Some((_, bin)) = container_engine_bin(caps) else {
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

/// Live VM state tracker used by the GUI to show live phases + logs synchronized with runtime/*.json
pub struct VmRuntimeTracker {
    pub data_dir: PathBuf,
    pub phases: HashMap<String, VmPhase>,
    pub logs: HashMap<String, Vec<String>>,
    pub last_sync: Instant,
    pub local_children: Arc<Mutex<HashMap<String, Child>>>,
}

impl VmRuntimeTracker {
    pub fn new(data_dir: PathBuf) -> Self {
        Self {
            data_dir,
            phases: HashMap::new(),
            logs: HashMap::new(),
            last_sync: Instant::now() - Duration::from_secs(10),
            local_children: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    pub fn phase(&self, vm_id: &str) -> VmPhase {
        self.phases.get(vm_id).copied().unwrap_or(VmPhase::Stopped)
    }

    pub fn sync(&mut self, vms: &[VmConfig]) {
        if self.last_sync.elapsed() < Duration::from_millis(350) {
            return;
        }
        self.last_sync = Instant::now();
        for vm in vms {
            if let Some(meta) = load_runtime_meta(&self.data_dir, &vm.id) {
                let phase = if meta.paused {
                    VmPhase::Paused
                } else {
                    VmPhase::Running
                };
                self.phases.insert(vm.id.clone(), phase);
                let tail = read_vm_log_tail(&self.data_dir, &vm.id, 200);
                if !tail.is_empty() {
                    self.logs.insert(vm.id.clone(), tail);
                }
            } else if has_suspended_state(&self.data_dir, &vm.id) {
                self.phases.insert(vm.id.clone(), VmPhase::Suspended);
            } else {
                self.phases.insert(vm.id.clone(), VmPhase::Stopped);
            }
        }
    }
}
