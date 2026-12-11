use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum MainSection {
    Machines,
    Remote,
    Containers,
    Hub,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum GuestOs {
    LinuxCustomIso,
    UbuntuDesktop,
    UbuntuServer,
    DebianLinux,
    FedoraLinux,
    ArchLinux,
    AlpineLinux,
    LinuxOther,
    Windows11,
}

impl GuestOs {
    pub fn label(&self) -> &'static str {
        match self {
            GuestOs::LinuxCustomIso => "Linux (Any ISO Image)",
            GuestOs::UbuntuDesktop => "Ubuntu 26.04 LTS",
            GuestOs::UbuntuServer => "Ubuntu Server 26.04 LTS",
            GuestOs::DebianLinux => "Debian Linux",
            GuestOs::FedoraLinux => "Fedora Linux",
            GuestOs::ArchLinux => "Arch Linux",
            GuestOs::AlpineLinux => "Alpine Linux",
            GuestOs::LinuxOther => "Other Linux Distro",
            GuestOs::Windows11 => "Windows 11",
        }
    }

    pub fn family_label(&self) -> &'static str {
        if self.is_windows() {
            "Windows"
        } else {
            "Linux"
        }
    }

    pub fn is_windows(&self) -> bool {
        matches!(self, GuestOs::Windows11)
    }

    pub fn default_hardware(&self) -> (u32, u32, u32) {
        // (cpu_cores, ram_mb, disk_gb)
        match self {
            GuestOs::LinuxCustomIso => (2, 2048, 32),
            GuestOs::UbuntuDesktop => (4, 4096, 64),
            GuestOs::UbuntuServer => (2, 2048, 32),
            GuestOs::DebianLinux => (2, 2048, 32),
            GuestOs::FedoraLinux => (4, 4096, 40),
            GuestOs::ArchLinux => (2, 2048, 32),
            GuestOs::AlpineLinux => (2, 1024, 16),
            GuestOs::LinuxOther => (2, 2048, 32),
            GuestOs::Windows11 => (4, 8192, 64),
        }
    }

    pub fn all() -> &'static [GuestOs] {
        &[
            GuestOs::LinuxCustomIso,
            GuestOs::UbuntuDesktop,
            GuestOs::UbuntuServer,
            GuestOs::DebianLinux,
            GuestOs::FedoraLinux,
            GuestOs::ArchLinux,
            GuestOs::AlpineLinux,
            GuestOs::LinuxOther,
            GuestOs::Windows11,
        ]
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum VmPhase {
    Stopped,
    Starting,
    Running,
    Paused,
    Suspended,
    Saving,
    Stopping,
}

impl VmPhase {
    pub fn label(&self) -> &'static str {
        match self {
            VmPhase::Stopped => "Stopped",
            VmPhase::Starting => "Starting…",
            VmPhase::Running => "Running",
            VmPhase::Paused => "Paused",
            VmPhase::Suspended => "Suspended",
            VmPhase::Saving => "Saving…",
            VmPhase::Stopping => "Stopping…",
        }
    }

    pub fn is_active(&self) -> bool {
        matches!(
            self,
            VmPhase::Starting | VmPhase::Running | VmPhase::Paused | VmPhase::Saving
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum DisplaySizing {
    MatchWindow,
    Fixed,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SharedFolder {
    pub id: String,
    pub name: String,
    pub host_path: String,
    pub read_only: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PortForward {
    pub id: String,
    pub label: String,
    pub host_port: u16,
    pub guest_port: u16,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VmSnapshot {
    pub id: String,
    pub name: String,
    pub created_at: DateTime<Utc>,
    pub while_running: bool,
    pub size_bytes: u64,
    pub real_qcow2: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VmConfig {
    pub id: String,
    pub name: String,
    pub guest: GuestOs,
    pub location: String,
    pub disk_path: String,
    pub iso_path: String,
    pub cpu_count: u32,
    pub memory_mb: u32,
    pub disk_limit_gb: u32,
    pub gpu_acceleration: bool,
    pub nested_virtualization: bool,
    pub speakers_enabled: bool,
    pub microphone_enabled: bool,
    pub network_enabled: bool,
    pub clipboard_enabled: bool,
    pub drag_and_drop_enabled: bool,
    pub terminal_only: bool,
    pub display_sizing: DisplaySizing,
    pub display_width: u32,
    pub display_height: u32,
    pub display_scale: f32,
    pub account_user: String,
    pub account_password_saved: bool,
    pub ssh_host_port: u16,
    pub agent_control_enabled: bool,
    pub shared_folders: Vec<SharedFolder>,
    pub port_forwards: Vec<PortForward>,
    pub snapshots: Vec<VmSnapshot>,
    pub created_at: DateTime<Utc>,
    pub last_started_at: Option<DateTime<Utc>>,
}

impl VmConfig {
    pub fn memory_gb_display(&self) -> String {
        if self.memory_mb % 1024 == 0 {
            format!("{} GB RAM", self.memory_mb / 1024)
        } else {
            format!("{:.1} GB RAM", self.memory_mb as f32 / 1024.0)
        }
    }

    pub fn summary_detail(&self, phase: VmPhase) -> String {
        let mut parts = vec![
            phase.label().to_string(),
            format!("{} CPU", self.cpu_count),
            self.memory_gb_display(),
            format!("{} GB", self.disk_limit_gb),
        ];
        if self.agent_control_enabled {
            parts.push("Agent control".to_string());
        }
        parts.join(" · ")
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum RemoteTransport {
    DirectSsh,
    Tailscale,
    CloudflareTunnel,
}

impl RemoteTransport {
    pub fn label(&self) -> &'static str {
        match self {
            RemoteTransport::DirectSsh => "Network (SSH)",
            RemoteTransport::Tailscale => "Tailscale",
            RemoteTransport::CloudflareTunnel => "Cloudflare Tunnel",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum RemoteConnectionState {
    Disconnected,
    Connecting,
    Connected,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RemoteComputer {
    pub id: String,
    pub name: String,
    pub address: String,
    pub port: u16,
    pub username: String,
    pub transport: RemoteTransport,
    pub use_ssh_key: bool,
    pub key_path: String,
    pub cf_client_id: String,
    pub state: RemoteConnectionState,
    pub last_connected: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum HubColor {
    Red,
    Orange,
    Yellow,
    Green,
    Mint,
    Teal,
    Cyan,
    Blue,
    Indigo,
    Purple,
    Pink,
    Brown,
    Gray,
}

impl HubColor {
    pub fn all() -> &'static [HubColor] {
        &[
            HubColor::Red,
            HubColor::Orange,
            HubColor::Yellow,
            HubColor::Green,
            HubColor::Mint,
            HubColor::Teal,
            HubColor::Cyan,
            HubColor::Blue,
            HubColor::Indigo,
            HubColor::Purple,
            HubColor::Pink,
            HubColor::Brown,
            HubColor::Gray,
        ]
    }

    pub fn name(&self) -> &'static str {
        match self {
            HubColor::Red => "Red",
            HubColor::Orange => "Orange",
            HubColor::Yellow => "Yellow",
            HubColor::Green => "Green",
            HubColor::Mint => "Mint",
            HubColor::Teal => "Teal",
            HubColor::Cyan => "Cyan",
            HubColor::Blue => "Blue",
            HubColor::Indigo => "Indigo",
            HubColor::Purple => "Purple",
            HubColor::Pink => "Pink",
            HubColor::Brown => "Brown",
            HubColor::Gray => "Gray",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ScriptLanguage {
    Shell,
    PowerShell,
}

impl ScriptLanguage {
    pub fn label(&self) -> &'static str {
        match self {
            ScriptLanguage::Shell => "Shell",
            ScriptLanguage::PowerShell => "PowerShell",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ScriptRunStatus {
    Passed,
    Failed,
    Running,
    Stopped,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScriptRun {
    pub id: String,
    pub target_label: String,
    pub started_at: DateTime<Utc>,
    pub duration_ms: u64,
    pub exit_code: i32,
    pub status: ScriptRunStatus,
    pub output: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HubScript {
    pub id: String,
    pub name: String,
    pub language: ScriptLanguage,
    pub color: HubColor,
    pub body: String,
    pub run_on_this_pc: bool,
    pub target_vm_ids: Vec<String>,
    pub clone_each_run: bool,
    pub timeout_seconds: u32,
    pub runs: Vec<ScriptRun>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum HostScriptsPolicy {
    Off,
    AskInApp,
    Allow,
}

impl HostScriptsPolicy {
    pub fn label(&self) -> &'static str {
        match self {
            HostScriptsPolicy::Off => "Off",
            HostScriptsPolicy::AskInApp => "Ask in App",
            HostScriptsPolicy::Allow => "Allow (agents ask you)",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RemoteControlSettings {
    pub enabled: bool,
    pub ssh_port: u16,
    pub see_screen: bool,
    pub mouse_keyboard: bool,
    pub share_clipboard: bool,
    pub run_commands: bool,
    pub run_admin_commands: bool,
    pub tailscale_enabled: bool,
    pub tailscale_anyone_in_tailnet: bool,
    pub cloudflare_mode: String, // "off" | "quick" | "fixed"
}

impl Default for RemoteControlSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            ssh_port: 22,
            see_screen: true,
            mouse_keyboard: true,
            share_clipboard: true,
            run_commands: true,
            run_admin_commands: false,
            tailscale_enabled: false,
            tailscale_anyone_in_tailnet: false,
            cloudflare_mode: "off".to_string(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ContainersSettings {
    pub enabled: bool,
    pub cpu_limit: u32,
    pub memory_limit_gb: u32,
    pub start_on_login: bool,
    pub docker_context_ready: bool,
}

impl Default for ContainersSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            cpu_limit: 4,
            memory_limit_gb: 4,
            start_on_login: false,
            docker_context_ready: false,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BaseOsItem {
    pub id: String,
    pub name: String,
    pub guest: GuestOs,
    pub file_path: String,
    pub size_bytes: u64,
    pub downloaded: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentActivityEvent {
    pub timestamp: DateTime<Utc>,
    pub source: String,
    pub tool: String,
    pub target: String,
    pub ok: bool,
    pub summary: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LibraryStore {
    pub version: u32,
    pub dark_mode: bool,
    pub agents_can_manage_vms: bool,
    pub host_scripts_policy: HostScriptsPolicy,
    pub remote_control: RemoteControlSettings,
    pub containers: ContainersSettings,
    pub locations: Vec<String>,
    pub base_images: Vec<BaseOsItem>,
    pub vms: Vec<VmConfig>,
    pub remote_computers: Vec<RemoteComputer>,
    pub scripts: Vec<HubScript>,
}

impl LibraryStore {
    /// Clean production defaults — zero dummy VMs, zero fake scripts, zero fake snapshots.
    pub fn empty_defaults(data_dir: &Path) -> Self {
        let default_loc = data_dir.join("VMs").to_string_lossy().to_string();
        Self {
            version: 2,
            dark_mode: true,
            agents_can_manage_vms: true,
            host_scripts_policy: HostScriptsPolicy::AskInApp,
            remote_control: RemoteControlSettings::default(),
            containers: ContainersSettings::default(),
            locations: vec![default_loc],
            base_images: Vec::new(),
            vms: Vec::new(),
            remote_computers: Vec::new(),
            scripts: Vec::new(),
        }
    }

    /// Removes legacy sample/dummy entries from v1 dev configs whose disks were never created.
    pub fn strip_legacy_dummy_data(&mut self) -> bool {
        if self.version >= 2 {
            return false;
        }
        let dummy_vm_ids = ["vm-ubuntu-dev", "vm-alpine-agent", "vm-windows-11"];
        self.vms
            .retain(|v| !dummy_vm_ids.contains(&v.id.as_str()) || Path::new(&v.disk_path).exists());

        let dummy_script_ids = ["script-health", "script-agent-smoke", "script-cleanup"];
        self.scripts
            .retain(|s| !dummy_script_ids.contains(&s.id.as_str()));

        self.base_images.retain(|b| !b.file_path.is_empty());
        self.version = 2;
        true
    }
}

#[derive(Debug, Clone)]
pub struct HostCapabilities {
    pub qemu_path: Option<PathBuf>,
    pub qemu_img_path: Option<PathBuf>,
    pub docker_path: Option<PathBuf>,
    pub podman_path: Option<PathBuf>,
    pub ssh_path: Option<PathBuf>,
    pub kvm_available: bool,
    pub host_cpus: u32,
    pub host_ram_total_mb: u64,
    pub host_ram_avail_mb: u64,
    pub data_dir: PathBuf,
    pub exe_path: PathBuf,
}

#[derive(Debug, Clone)]
pub struct ContainerItem {
    pub id: String,
    pub name: String,
    pub image: String,
    pub status: String,
    pub ports: String,
    pub running: bool,
    pub project: Option<String>,
    pub engine: String,
}

#[derive(Debug, Clone)]
pub struct GalleryImage {
    pub name: &'static str,
    pub publisher: &'static str,
    pub description: &'static str,
    pub tag: &'static str,
    pub default_port: u16,
    pub archs: &'static [&'static str],
    pub tint: [u8; 3],
    pub glyph: &'static str,
}

pub const GALLERY_IMAGES: &[GalleryImage] = &[
    GalleryImage {
        name: "nginx",
        publisher: "Official",
        description: "High-performance web server and reverse proxy",
        tag: "latest",
        default_port: 80,
        archs: &["amd64", "arm64"],
        tint: [48, 209, 88],
        glyph: "N",
    },
    GalleryImage {
        name: "postgres",
        publisher: "Official",
        description: "Relational SQL database with JSON and vector extensions",
        tag: "16",
        default_port: 5432,
        archs: &["amd64", "arm64"],
        tint: [10, 132, 255],
        glyph: "PG",
    },
    GalleryImage {
        name: "redis",
        publisher: "Official",
        description: "In-memory key-value store, cache, and message broker",
        tag: "7-alpine",
        default_port: 6379,
        archs: &["amd64", "arm64"],
        tint: [255, 69, 58],
        glyph: "R",
    },
    GalleryImage {
        name: "ubuntu",
        publisher: "Official",
        description: "Ubuntu Linux container environment for builds and agents",
        tag: "24.04",
        default_port: 0,
        archs: &["amd64", "arm64"],
        tint: [255, 149, 0],
        glyph: "U",
    },
    GalleryImage {
        name: "python",
        publisher: "Official",
        description: "Python runtime for data workflows and automation",
        tag: "3.12-slim",
        default_port: 8000,
        archs: &["amd64", "arm64"],
        tint: [88, 86, 214],
        glyph: "Py",
    },
    GalleryImage {
        name: "node",
        publisher: "Official",
        description: "Node.js JavaScript runtime for web services and tooling",
        tag: "22-alpine",
        default_port: 3000,
        archs: &["amd64", "arm64"],
        tint: [52, 199, 89],
        glyph: "JS",
    },
];
