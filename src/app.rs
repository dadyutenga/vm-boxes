use crate::agents::{self, AgentInstallStatus, CodingAgentEntry};
use crate::backend::{self, HubScriptTarget, VmRuntimeTracker};
use crate::models::{
    AgentActivityEvent, ContainerEnginePreference, ContainerItem, DisplaySizing, GuestOs,
    HostCapabilities, HostScriptsPolicy, HubColor, HubScript, LibraryStore, MainSection,
    PortForward, RemoteComputer, RemoteConnectionState, RemoteTransport, ScriptLanguage,
    ScriptRun, ScriptRunStatus, SharedFolder, VmConfig, VmPhase, VmSnapshot, GALLERY_IMAGES,
};
use crate::theme::{self, Palette, PaneTint};
use chrono::Utc;
use eframe::egui::{self, Color32, CornerRadius, Margin, Pos2, Stroke, StrokeKind, Ui, Vec2};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;
use std::time::{Duration, Instant, SystemTime};
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AppSettingsPane {
    VirtualMachines,
    Containers,
    Locations,
    BaseOs,
    AiAgents,
    Logs,
    About,
}

impl AppSettingsPane {
    fn all() -> &'static [AppSettingsPane] {
        &[
            AppSettingsPane::VirtualMachines,
            AppSettingsPane::Containers,
            AppSettingsPane::Locations,
            AppSettingsPane::BaseOs,
            AppSettingsPane::AiAgents,
            AppSettingsPane::Logs,
            AppSettingsPane::About,
        ]
    }

    fn title(&self) -> &'static str {
        match self {
            AppSettingsPane::VirtualMachines => "Virtual Machines",
            AppSettingsPane::Containers => "Containers",
            AppSettingsPane::Locations => "Locations",
            AppSettingsPane::BaseOs => "Base OS",
            AppSettingsPane::AiAgents => "AI Agents",
            AppSettingsPane::Logs => "App Logs",
            AppSettingsPane::About => "About",
        }
    }

    fn tint(&self) -> PaneTint {
        match self {
            AppSettingsPane::VirtualMachines => PaneTint::Blue,
            AppSettingsPane::Containers => PaneTint::Brown,
            AppSettingsPane::Locations => PaneTint::Indigo,
            AppSettingsPane::BaseOs => PaneTint::Teal,
            AppSettingsPane::AiAgents => PaneTint::Purple,
            AppSettingsPane::Logs => PaneTint::Teal,
            AppSettingsPane::About => PaneTint::Gray,
        }
    }

    fn glyph(&self) -> &'static str {
        match self {
            AppSettingsPane::VirtualMachines => "VM",
            AppSettingsPane::Containers => "C",
            AppSettingsPane::Locations => "F",
            AppSettingsPane::BaseOs => "OS",
            AppSettingsPane::AiAgents => "AI",
            AppSettingsPane::Logs => "LG",
            AppSettingsPane::About => "i",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AppLogFilter {
    All,
    Errors,
    Warnings,
    Info,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum VmSettingsPane {
    General,
    Hardware,
    Sharing,
    Snapshots,
    AiAgents,
}

impl VmSettingsPane {
    fn all() -> &'static [VmSettingsPane] {
        &[
            VmSettingsPane::General,
            VmSettingsPane::Hardware,
            VmSettingsPane::Sharing,
            VmSettingsPane::Snapshots,
            VmSettingsPane::AiAgents,
        ]
    }

    fn title(&self) -> &'static str {
        match self {
            VmSettingsPane::General => "General",
            VmSettingsPane::Hardware => "Hardware",
            VmSettingsPane::Sharing => "Sharing",
            VmSettingsPane::Snapshots => "Snapshots",
            VmSettingsPane::AiAgents => "AI Agents",
        }
    }

    fn tint(&self) -> PaneTint {
        match self {
            VmSettingsPane::General => PaneTint::Gray,
            VmSettingsPane::Hardware => PaneTint::Blue,
            VmSettingsPane::Sharing => PaneTint::Indigo,
            VmSettingsPane::Snapshots => PaneTint::Teal,
            VmSettingsPane::AiAgents => PaneTint::Purple,
        }
    }

    fn glyph(&self) -> &'static str {
        match self {
            VmSettingsPane::General => "G",
            VmSettingsPane::Hardware => "H",
            VmSettingsPane::Sharing => "S",
            VmSettingsPane::Snapshots => "SN",
            VmSettingsPane::AiAgents => "AI",
        }
    }
}

#[derive(Debug, Clone)]
enum IsoPickTarget {
    NewVm,
    VmSettings(String),
    BaseOs,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ContainerLogLevel {
    Normal,
    Warn,
    Error,
}

fn contains_ascii_ignore_case(haystack: &str, needle: &[u8]) -> bool {
    if needle.is_empty() || haystack.len() < needle.len() {
        return false;
    }
    haystack
        .as_bytes()
        .windows(needle.len())
        .any(|w| w.eq_ignore_ascii_case(needle))
}

fn parse_container_log_lines(text: &str) -> Vec<(ContainerLogLevel, String)> {
    text.lines()
        .map(|line| {
            let level = if contains_ascii_ignore_case(line, b"error")
                || contains_ascii_ignore_case(line, b"fatal")
                || contains_ascii_ignore_case(line, b"panic")
                || contains_ascii_ignore_case(line, b"[emerg]")
            {
                ContainerLogLevel::Error
            } else if contains_ascii_ignore_case(line, b"warn") {
                ContainerLogLevel::Warn
            } else {
                ContainerLogLevel::Normal
            };
            (level, line.to_string())
        })
        .collect()
}

enum BgEvent {
    VmStarted {
        vm_id: String,
        vm_name: String,
        result: Result<backend::VmRuntimeMeta, String>,
    },
    VmStopped {
        vm_id: String,
        result: Result<String, String>,
    },
    VmSuspended {
        vm_id: String,
        result: Result<String, String>,
    },
    VmPaused {
        vm_id: String,
        result: Result<String, String>,
    },
    VmResumed {
        vm_id: String,
        result: Result<String, String>,
    },
    VmReset {
        result: Result<String, String>,
    },
    VmCloned {
        clone: VmConfig,
        orig_name: String,
        result: Result<String, String>,
    },
    VmDeleted {
        result: Result<String, String>,
    },
    VmSnapshotCreated {
        vm_id: String,
        name: String,
        running: bool,
        result: Result<(String, u64), String>,
    },
    VmSnapshotReverted {
        vm_name: String,
        snap_name: String,
        result: Result<(), String>,
    },
    VmSnapshotDeleted {
        vm_id: String,
        snap_id: String,
        snap_name: String,
        result: Result<(), String>,
    },
    VmDiskResized {
        vm_id: String,
        new_gb: u32,
        result: Result<String, String>,
    },
    VmScreenCaptured {
        vm_id: String,
        result: Result<backend::ScreenCaptureOutcome, String>,
    },
    VmScreenshotSaved {
        result: Result<(u32, u32, PathBuf), String>,
    },
    VmKeysSent {
        result: Result<usize, String>,
    },
    VmMouseSent {
        result: Result<(), String>,
    },
    VmExecFinished {
        vm_id: String,
        cmd: String,
        result: Result<backend::ExecResult, String>,
    },
    HubScriptFinished {
        script_id: String,
        script_name: String,
        run: ScriptRun,
    },
    ContainersListed {
        result: Result<Vec<ContainerItem>, String>,
    },
    ContainerActionDone {
        op: String,
        result: Result<String, String>,
    },
    ContainerRunDone {
        image: String,
        result: Result<String, String>,
    },
    ContainerLogsLoaded {
        container_id: String,
        result: Result<String, String>,
    },
    RemoteConnectDone {
        comp_id: String,
        result: Result<String, String>,
    },
    RemoteExecDone {
        comp_id: String,
        cmd: String,
        result: Result<backend::ExecResult, String>,
    },
    IsoPicked {
        target: IsoPickTarget,
        path: Option<String>,
    },
    VmDiskCreated {
        vm_name: String,
        result: Result<String, String>,
    },
    LocalIsosDiscovered {
        isos: Vec<backend::LocalIsoInfo>,
    },
    CodingAgentsDetected {
        agents: Vec<CodingAgentEntry>,
    },
}

struct EmptyStateSpec<'a> {
    glyph: &'a str,
    title: &'a str,
    message: &'a str,
    cta: &'a str,
}

struct NewVmDraft {
    name: String,
    guest: GuestOs,
    iso_path: String,
    iso_size_cache: (String, Option<u64>),
    account_user: String,
    cpu_count: u32,
    memory_mb: u32,
    disk_limit_gb: u32,
    gpu_acceleration: bool,
    agent_control: bool,
    error: Option<String>,
}

impl NewVmDraft {
    fn new(host_cpus: u32, host_ram_mb: u64) -> Self {
        let guest = GuestOs::LinuxCustomIso;
        let (c, r, d) = guest.default_hardware();
        Self {
            name: "Linux VM".to_string(),
            guest,
            iso_path: String::new(),
            iso_size_cache: (String::new(), None),
            account_user: "developer".to_string(),
            cpu_count: c.min(host_cpus.max(1)),
            memory_mb: r.min(host_ram_mb.max(1024) as u32),
            disk_limit_gb: d,
            gpu_acceleration: true,
            agent_control: true,
            error: None,
        }
    }

    fn apply_iso(&mut self, iso_path: String, host_cpus: u32, host_ram_mb: u64) {
        let (inferred_name, inferred_guest) = backend::infer_vm_from_iso(&iso_path);
        self.iso_path = iso_path;
        self.guest = inferred_guest;
        let (c, r, d) = inferred_guest.default_hardware();
        self.cpu_count = c.min(host_cpus.max(1));
        self.memory_mb = r.min(host_ram_mb.max(1024) as u32);
        self.disk_limit_gb = d;
        self.gpu_acceleration = !inferred_guest.is_windows();
        self.name = inferred_name;
        self.error = None;
    }
}

struct NewComputerDraft {
    name: String,
    address: String,
    port: String,
    username: String,
    transport: RemoteTransport,
    use_ssh_key: bool,
    key_path: String,
    error: Option<String>,
}

impl Default for NewComputerDraft {
    fn default() -> Self {
        Self {
            name: String::new(),
            address: String::new(),
            port: "22".to_string(),
            username: whoami_fallback(),
            transport: RemoteTransport::DirectSsh,
            use_ssh_key: true,
            key_path: String::new(),
            error: None,
        }
    }
}

fn whoami_fallback() -> String {
    std::env::var("USER").unwrap_or_else(|_| "user".to_string())
}

fn centered_column(ui: &mut Ui, max_width: f32, add_contents: impl FnOnce(&mut Ui)) {
    let avail_w = ui.available_width();
    let inner_w = (avail_w - 32.0).clamp(240.0, max_width);
    let side_pad = ((avail_w - inner_w) * 0.5).max(16.0);
    ui.add_space(12.0);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        ui.add_space(side_pad);
        ui.allocate_ui_with_layout(
            Vec2::new(inner_w, 0.0),
            egui::Layout::top_down(egui::Align::Min),
            |ui| {
                ui.set_width(inner_w);
                add_contents(ui);
            },
        );
    });
    ui.add_space(24.0);
}

pub struct VmStudioApp {
    caps: HostCapabilities,
    store: LibraryStore,
    last_library_mtime: Option<SystemTime>,
    last_library_poll: Instant,

    // Background worker channel
    bg_tx: Sender<BgEvent>,
    bg_rx: Receiver<BgEvent>,
    screen_capture_in_flight: bool,
    containers_refresh_in_flight: bool,
    running_script_ids: HashSet<String>,
    busy_status: Option<String>,

    tracker: VmRuntimeTracker,
    section: MainSection,
    selected_vm_id: Option<String>,
    open_console_vm_id: Option<String>,
    console_cmd_input: String,
    console_cmd_output: String,
    console_type_input: String,
    vm_screen_texture: Option<egui::TextureHandle>,
    vm_screen_size: [u32; 2],
    vm_screen_hash: Option<u64>,
    last_screen_refresh: Instant,
    vm_show_logs_tab: bool,
    applied_dark_mode: Option<bool>,
    cached_palette: Palette,

    // Modals
    show_app_settings: bool,
    app_settings_pane: AppSettingsPane,
    vm_settings_target_id: Option<String>,
    vm_settings_pane: VmSettingsPane,
    show_new_vm: bool,
    new_vm: NewVmDraft,
    show_add_computer: bool,
    new_computer: NewComputerDraft,
    snapshot_modal_vm_id: Option<String>,
    snapshot_name_input: String,
    snapshot_modal_error: Option<String>,
    show_container_gallery: bool,
    gallery_search: String,
    gallery_host_port: String,
    gallery_container_port: String,
    container_creating: Option<String>,
    container_create_error: Option<String>,

    // Settings inline inputs
    new_location_input: String,
    new_folder_name: String,
    new_folder_path: String,
    new_folder_ro: bool,
    new_pf_label: String,
    new_pf_host: String,
    new_pf_guest: String,
    pf_error: Option<String>,

    // Remote section exec inputs & outputs per computer ID
    remote_cmd_inputs: HashMap<String, String>,
    remote_cmd_outputs: HashMap<String, String>,

    // Containers section
    containers_sidebar_open: bool,
    containers: Vec<ContainerItem>,
    containers_error: Option<String>,
    selected_container_id: Option<String>,
    container_logs_text: String,
    container_log_lines: Vec<(ContainerLogLevel, String)>,
    container_logs_in_flight: bool,
    last_container_logs_refresh: Instant,
    last_containers_refresh: Instant,

    // Hub section
    hub_sidebar_open: bool,
    hub_editing: bool,
    selected_script_id: Option<String>,

    // Agents state, discovered ISOs & app logs
    coding_agents: Vec<CodingAgentEntry>,
    coding_agents_in_flight: bool,
    recent_activity: Vec<AgentActivityEvent>,
    last_activity_poll: Instant,
    last_activity_stamp: Option<(SystemTime, u64)>,
    local_isos: Vec<backend::LocalIsoInfo>,
    local_isos_in_flight: bool,
    initial_bg_scans_triggered: bool,
    app_log_lines: Vec<String>,
    app_log_stamp: Option<(SystemTime, u64)>,
    last_app_log_poll: Instant,
    app_log_filter: AppLogFilter,

    // Toast feedback
    toast: Option<(String, bool, Instant)>,

    // Screenshot automation mode (--screenshot <file.png>)
    screenshot_path: Option<PathBuf>,
    frame_count: u32,
    screenshot_requested: bool,
    screenshot_done: bool,
}

impl VmStudioApp {
    pub fn new(screenshot_path: Option<PathBuf>, initial_view: Option<String>) -> Self {
        let caps = backend::detect_host_capabilities();
        let appimage_tag = std::env::var("APPIMAGE").unwrap_or_else(|_| "native".into());
        backend::append_app_log(
            &caps.data_dir,
            "INFO",
            "startup",
            &format!(
                "VM Studio v{} started (source={}, kvm={}, cpus={}, ram_mb={}, qemu={}, docker={}, podman={})",
                env!("CARGO_PKG_VERSION"),
                appimage_tag,
                caps.kvm_available,
                caps.host_cpus,
                caps.host_ram_total_mb,
                caps.qemu_path.is_some(),
                caps.docker_path.is_some(),
                caps.podman_path.is_some(),
            ),
        );
        let store = backend::load_library(&caps);
        let app_log_lines = backend::read_app_log_tail(&caps.data_dir, 400);
        let app_log_stamp = backend::app_log_stamp(&caps.data_dir);
        let last_library_mtime = backend::library_mtime(&caps.data_dir);
        let selected_vm_id = store.vms.first().map(|v| v.id.clone());
        let selected_script_id = store.scripts.first().map(|s| s.id.clone());
        let coding_agents = Vec::new();
        let recent_activity = backend::load_recent_activity(&caps.data_dir, 25);
        let last_activity_stamp = backend::activity_file_stamp(&caps.data_dir);
        let local_isos = Vec::new();
        let cached_palette = if store.dark_mode {
            Palette::dark()
        } else {
            Palette::light()
        };
        let mut tracker = VmRuntimeTracker::new(caps.data_dir.clone());
        tracker.sync(&store.vms);

        let new_vm = NewVmDraft::new(caps.host_cpus, caps.host_ram_total_mb);
        let (bg_tx, bg_rx) = mpsc::channel();

        let (section, show_app_settings, app_settings_pane, vm_settings_target_id, show_new_vm) =
            match initial_view.as_deref() {
                Some("remote") => (MainSection::Remote, false, AppSettingsPane::AiAgents, None, false),
                Some("containers") => {
                    (MainSection::Containers, false, AppSettingsPane::AiAgents, None, false)
                }
                Some("hub") => (MainSection::Hub, false, AppSettingsPane::AiAgents, None, false),
                Some("settings") => {
                    (MainSection::Machines, true, AppSettingsPane::AiAgents, None, false)
                }
                Some("base-os") => {
                    (MainSection::Machines, true, AppSettingsPane::BaseOs, None, false)
                }
                Some("new-vm") => {
                    (MainSection::Machines, false, AppSettingsPane::AiAgents, None, true)
                }
                Some("vm-settings") => (
                    MainSection::Machines,
                    false,
                    AppSettingsPane::AiAgents,
                    selected_vm_id.clone(),
                    false,
                ),
                _ => (MainSection::Machines, false, AppSettingsPane::AiAgents, None, false),
            };

        Self {
            caps,
            store,
            last_library_mtime,
            last_library_poll: Instant::now(),
            bg_tx,
            bg_rx,
            screen_capture_in_flight: false,
            containers_refresh_in_flight: false,
            running_script_ids: HashSet::new(),
            busy_status: None,
            tracker,
            section,
            selected_vm_id,
            open_console_vm_id: None,
            console_cmd_input: String::new(),
            console_cmd_output: String::new(),
            console_type_input: String::new(),
            vm_screen_texture: None,
            vm_screen_size: [0, 0],
            vm_screen_hash: None,
            last_screen_refresh: Instant::now() - Duration::from_secs(10),
            vm_show_logs_tab: false,
            applied_dark_mode: None,
            cached_palette,
            show_app_settings,
            app_settings_pane,
            vm_settings_target_id,
            vm_settings_pane: VmSettingsPane::General,
            show_new_vm,
            new_vm,
            show_add_computer: false,
            new_computer: NewComputerDraft::default(),
            snapshot_modal_vm_id: None,
            snapshot_name_input: String::new(),
            snapshot_modal_error: None,
            show_container_gallery: false,
            gallery_search: String::new(),
            gallery_host_port: String::new(),
            gallery_container_port: String::new(),
            container_creating: None,
            container_create_error: None,
            new_location_input: String::new(),
            new_folder_name: String::new(),
            new_folder_path: String::new(),
            new_folder_ro: false,
            new_pf_label: String::new(),
            new_pf_host: "8080".to_string(),
            new_pf_guest: "80".to_string(),
            pf_error: None,
            remote_cmd_inputs: HashMap::new(),
            remote_cmd_outputs: HashMap::new(),
            containers_sidebar_open: true,
            containers: Vec::new(),
            containers_error: None,
            selected_container_id: None,
            container_logs_text: String::new(),
            container_log_lines: Vec::new(),
            container_logs_in_flight: false,
            last_container_logs_refresh: Instant::now() - Duration::from_secs(30),
            last_containers_refresh: Instant::now() - Duration::from_secs(30),
            hub_sidebar_open: true,
            hub_editing: false,
            selected_script_id,
            coding_agents,
            coding_agents_in_flight: false,
            recent_activity,
            last_activity_poll: Instant::now(),
            last_activity_stamp,
            local_isos,
            local_isos_in_flight: false,
            initial_bg_scans_triggered: false,
            app_log_lines,
            app_log_stamp,
            last_app_log_poll: Instant::now(),
            app_log_filter: AppLogFilter::All,
            toast: None,
            screenshot_path,
            frame_count: 0,
            screenshot_requested: false,
            screenshot_done: false,
        }
    }

    fn persist(&mut self) {
        if let Err(e) = backend::save_library(&self.caps.data_dir, &self.store) {
            self.set_toast(format!("Failed saving library: {}", e), true);
        } else {
            self.last_library_mtime = backend::library_mtime(&self.caps.data_dir);
        }
    }

    fn set_toast(&mut self, msg: impl Into<String>, is_error: bool) {
        let msg = msg.into();
        backend::append_app_log(
            &self.caps.data_dir,
            if is_error { "ERROR" } else { "INFO" },
            "app",
            &msg,
        );
        self.toast = Some((msg, is_error, Instant::now()));
    }

    fn open_vm_console(&mut self, vm_id: String) {
        if self.open_console_vm_id.as_deref() != Some(vm_id.as_str()) {
            self.vm_screen_texture = None;
            self.vm_screen_size = [0, 0];
            self.vm_screen_hash = None;
            self.console_cmd_output.clear();
            self.console_type_input.clear();
            self.last_screen_refresh = Instant::now() - Duration::from_secs(10);
            self.open_console_vm_id = Some(vm_id);
        }
    }

    fn spawn_bg(&self, ctx: &egui::Context, f: impl FnOnce(Sender<BgEvent>) + Send + 'static) {
        let tx = self.bg_tx.clone();
        let ctx_clone = ctx.clone();
        thread::spawn(move || {
            f(tx);
            ctx_clone.request_repaint();
        });
    }

    fn drain_bg_events(&mut self, ctx: &egui::Context) {
        while let Ok(ev) = self.bg_rx.try_recv() {
            match ev {
                BgEvent::VmStarted {
                    vm_id,
                    vm_name,
                    result,
                } => {
                    self.busy_status = None;
                    match result {
                        Ok(meta) => {
                            if let Some(vm) = self.store.vms.iter_mut().find(|v| v.id == vm_id) {
                                vm.last_started_at = Some(Utc::now());
                            }
                            self.tracker.phases.insert(vm_id, VmPhase::Running);
                            self.persist();
                            self.set_toast(
                                format!("Started \"{}\" (PID {}, QMP ready).", vm_name, meta.pid),
                                false,
                            );
                        }
                        Err(e) => {
                            let phase = if backend::has_suspended_state(&self.caps.data_dir, &vm_id)
                            {
                                VmPhase::Suspended
                            } else {
                                VmPhase::Stopped
                            };
                            self.tracker.phases.insert(vm_id, phase);
                            self.set_toast(format!("Couldn't start \"{}\": {}", vm_name, e), true);
                        }
                    }
                }
                BgEvent::VmStopped { vm_id, result } => {
                    self.busy_status = None;
                    match result {
                        Ok(msg) => {
                            self.tracker.phases.insert(vm_id, VmPhase::Stopped);
                            self.set_toast(msg, false);
                        }
                        Err(e) => {
                            self.tracker.phases.insert(vm_id, VmPhase::Running);
                            self.set_toast(e, true);
                        }
                    }
                }
                BgEvent::VmSuspended { vm_id, result } => {
                    self.busy_status = None;
                    match result {
                        Ok(msg) => {
                            self.tracker.phases.insert(vm_id, VmPhase::Suspended);
                            self.set_toast(msg, false);
                        }
                        Err(e) => {
                            self.tracker.phases.insert(vm_id, VmPhase::Running);
                            self.set_toast(e, true);
                        }
                    }
                }
                BgEvent::VmPaused { vm_id, result } => match result {
                    Ok(msg) => {
                        self.tracker.phases.insert(vm_id, VmPhase::Paused);
                        self.set_toast(msg, false);
                    }
                    Err(e) => self.set_toast(e, true),
                },
                BgEvent::VmResumed { vm_id, result } => match result {
                    Ok(msg) => {
                        self.tracker.phases.insert(vm_id, VmPhase::Running);
                        self.set_toast(msg, false);
                    }
                    Err(e) => self.set_toast(e, true),
                },
                BgEvent::VmReset { result } => match result {
                    Ok(msg) => self.set_toast(msg, false),
                    Err(e) => self.set_toast(e, true),
                },
                BgEvent::VmCloned {
                    clone,
                    orig_name,
                    result,
                } => {
                    self.busy_status = None;
                    match result {
                        Ok(_) => {
                            let name = clone.name.clone();
                            self.selected_vm_id = Some(clone.id.clone());
                            self.store.vms.push(clone);
                            self.persist();
                            self.set_toast(format!("Cloned \"{}\".", name), false);
                        }
                        Err(e) => {
                            self.set_toast(format!("Couldn't clone \"{}\": {}", orig_name, e), true)
                        }
                    }
                }
                BgEvent::VmDeleted { result } => {
                    self.busy_status = None;
                    match result {
                        Ok(msg) => self.set_toast(msg, false),
                        Err(e) => self.set_toast(e, true),
                    }
                }
                BgEvent::VmSnapshotCreated {
                    vm_id,
                    name,
                    running,
                    result,
                } => {
                    self.busy_status = None;
                    match result {
                        Ok((tag, size_bytes)) => {
                            if let Some(vm) = self.store.vms.iter_mut().find(|v| v.id == vm_id) {
                                vm.snapshots.insert(
                                    0,
                                    VmSnapshot {
                                        id: Uuid::new_v4().to_string(),
                                        name: name.clone(),
                                        tag,
                                        created_at: Utc::now(),
                                        while_running: running,
                                        size_bytes,
                                        real_qcow2: true,
                                    },
                                );
                                self.persist();
                                self.set_toast(format!("Snapshot \"{}\" saved.", name), false);
                            }
                        }
                        Err(e) => self.set_toast(format!("Snapshot failed: {}", e), true),
                    }
                }
                BgEvent::VmSnapshotReverted {
                    vm_name,
                    snap_name,
                    result,
                } => {
                    self.busy_status = None;
                    match result {
                        Ok(()) => self.set_toast(
                            format!("Reverted \"{}\" to \"{}\".", vm_name, snap_name),
                            false,
                        ),
                        Err(e) => self.set_toast(format!("Revert failed: {}", e), true),
                    }
                }
                BgEvent::VmSnapshotDeleted {
                    vm_id,
                    snap_id,
                    snap_name,
                    result,
                } => {
                    self.busy_status = None;
                    match result {
                        Ok(()) => {
                            if let Some(vm) = self.store.vms.iter_mut().find(|v| v.id == vm_id) {
                                vm.snapshots.retain(|s| s.id != snap_id);
                                self.persist();
                            }
                            self.set_toast(format!("Deleted snapshot \"{}\".", snap_name), false);
                        }
                        Err(e) => self.set_toast(format!("Delete snapshot failed: {}", e), true),
                    }
                }
                BgEvent::VmDiskResized {
                    vm_id,
                    new_gb,
                    result,
                } => {
                    self.busy_status = None;
                    match result {
                        Ok(msg) => {
                            if let Some(vm) = self.store.vms.iter_mut().find(|v| v.id == vm_id) {
                                vm.disk_limit_gb = new_gb;
                                self.persist();
                            }
                            self.set_toast(msg, false);
                        }
                        Err(e) => self.set_toast(e, true),
                    }
                }
                BgEvent::VmScreenCaptured { vm_id, result } => {
                    self.screen_capture_in_flight = false;
                    if self.open_console_vm_id.as_deref() == Some(vm_id.as_str()) {
                        if let Ok(backend::ScreenCaptureOutcome::Frame {
                            width,
                            height,
                            rgba,
                            hash,
                        }) = result
                        {
                            let img = egui::ColorImage::from_rgba_unmultiplied(
                                [width as usize, height as usize],
                                &rgba,
                            );
                            self.vm_screen_size = [width, height];
                            self.vm_screen_hash = Some(hash);
                            if let Some(tex) = &mut self.vm_screen_texture {
                                tex.set(img, egui::TextureOptions::LINEAR);
                            } else {
                                self.vm_screen_texture = Some(ctx.load_texture(
                                    format!("vm-screen-{}", vm_id),
                                    img,
                                    egui::TextureOptions::LINEAR,
                                ));
                            }
                        }
                    }
                }
                BgEvent::VmScreenshotSaved { result } => match result {
                    Ok((w, h, path)) => {
                        self.set_toast(
                            format!("Saved {}x{} frame to {}", w, h, path.display()),
                            false,
                        );
                    }
                    Err(e) => self.set_toast(e, true),
                },
                BgEvent::VmKeysSent { result } => match result {
                    Ok(n) => self.set_toast(format!("Sent {} keys to VM.", n), false),
                    Err(e) => self.set_toast(e, true),
                },
                BgEvent::VmMouseSent { result } => {
                    if let Err(e) = result {
                        self.set_toast(e, true);
                    }
                }
                BgEvent::VmExecFinished { vm_id, cmd, result } => {
                    self.busy_status = None;
                    if self.open_console_vm_id.as_deref() == Some(vm_id.as_str()) {
                        match result {
                            Ok(res) => {
                                self.vm_show_logs_tab = true;
                                self.console_cmd_output = format!(
                                    "$ {} ({})\n{}\n{}[exit {} in {} ms]",
                                    cmd,
                                    res.transport,
                                    res.stdout.trim_end(),
                                    res.stderr.trim_end(),
                                    res.exit_code,
                                    res.duration_ms
                                );
                            }
                            Err(e) => {
                                self.console_cmd_output = format!("Error: {}", e);
                                self.set_toast(e, true);
                            }
                        }
                    }
                }
                BgEvent::HubScriptFinished {
                    script_id,
                    script_name,
                    run,
                } => {
                    self.running_script_ids.remove(&script_id);
                    let ok = run.status == ScriptRunStatus::Passed;
                    if let Some(sc) = self.store.scripts.iter_mut().find(|s| s.id == script_id) {
                        sc.runs.insert(0, run);
                        self.persist();
                    }
                    self.set_toast(
                        if ok {
                            format!("“{}” passed.", script_name)
                        } else {
                            format!("“{}” failed.", script_name)
                        },
                        !ok,
                    );
                }
                BgEvent::ContainersListed { result } => {
                    self.containers_refresh_in_flight = false;
                    match result {
                        Ok(list) => {
                            self.containers = list;
                            self.containers_error = None;
                            // Clear stale selection if container was removed
                            let sel_valid = self
                                .selected_container_id
                                .as_deref()
                                .map(|id| self.containers.iter().any(|c| c.id == id))
                                .unwrap_or(false);
                            if !sel_valid {
                                self.selected_container_id =
                                    self.containers.first().map(|c| c.id.clone());
                                self.container_logs_text.clear();
                                self.container_log_lines.clear();
                                if let Some(cid) = self.selected_container_id.clone() {
                                    self.fetch_container_logs(ctx, cid);
                                }
                            }
                        }
                        Err(e) => {
                            self.containers_error = Some(e);
                        }
                    }
                }
                BgEvent::ContainerActionDone { op, result } => {
                    self.busy_status = None;
                    match result {
                        Ok(_) => {
                            self.set_toast(format!("Container {} succeeded.", op), false);
                            self.refresh_containers(ctx);
                        }
                        Err(e) => self.set_toast(e, true),
                    }
                }
                BgEvent::ContainerRunDone { image, result } => {
                    self.busy_status = None;
                    self.container_creating = None;
                    match result {
                        Ok(_) => {
                            self.container_create_error = None;
                            self.set_toast(format!("Started container from {}.", image), false);
                            self.show_container_gallery = false;
                            self.refresh_containers(ctx);
                        }
                        Err(e) => {
                            self.container_create_error = Some(e.clone());
                            self.set_toast(e, true);
                        }
                    }
                }
                BgEvent::ContainerLogsLoaded {
                    container_id,
                    result,
                } => {
                    self.container_logs_in_flight = false;
                    if self.selected_container_id.as_deref() == Some(container_id.as_str()) {
                        match result {
                            Ok(txt) => {
                                self.container_log_lines = parse_container_log_lines(&txt);
                                self.container_logs_text = txt;
                            }
                            Err(e) => {
                                let msg = format!("Error loading logs: {}", e);
                                self.container_log_lines =
                                    vec![(ContainerLogLevel::Error, msg.clone())];
                                self.container_logs_text = msg;
                            }
                        }
                    }
                }
                BgEvent::RemoteConnectDone { comp_id, result } => {
                    if let Some(comp) = self
                        .store
                        .remote_computers
                        .iter_mut()
                        .find(|c| c.id == comp_id)
                    {
                        match result {
                            Ok(info) => {
                                comp.state = RemoteConnectionState::Connected;
                                comp.host_info = Some(info.clone());
                                comp.last_connected = Some(Utc::now());
                                let cname = comp.name.clone();
                                self.persist();
                                self.set_toast(
                                    format!("Connected to \"{}\" ({}).", cname, info),
                                    false,
                                );
                            }
                            Err(e) => {
                                comp.state = RemoteConnectionState::Disconnected;
                                comp.host_info = None;
                                let cname = comp.name.clone();
                                self.set_toast(
                                    format!("Couldn't connect to \"{}\": {}", cname, e),
                                    true,
                                );
                            }
                        }
                    }
                }
                BgEvent::RemoteExecDone {
                    comp_id,
                    cmd,
                    result,
                } => {
                    self.busy_status = None;
                    match result {
                        Ok(res) => {
                            let body = format!(
                                "$ {} ({})\n{}\n{}[exit {} in {} ms]",
                                cmd,
                                res.transport,
                                res.stdout.trim_end(),
                                res.stderr.trim_end(),
                                res.exit_code,
                                res.duration_ms
                            );
                            self.remote_cmd_outputs.insert(comp_id, body);
                        }
                        Err(e) => {
                            self.remote_cmd_outputs
                                .insert(comp_id, format!("Error: {}", e));
                            self.set_toast(e, true);
                        }
                    }
                }
                BgEvent::IsoPicked { target, path } => {
                    if let Some(iso) = path {
                        match target {
                            IsoPickTarget::NewVm => {
                                self.new_vm.apply_iso(
                                    iso,
                                    self.caps.host_cpus,
                                    self.caps.host_ram_total_mb,
                                );
                            }
                            IsoPickTarget::VmSettings(vm_id) => {
                                if let Some(vm) = self.store.vms.iter_mut().find(|v| v.id == vm_id)
                                {
                                    vm.iso_path = iso;
                                    self.persist();
                                }
                            }
                            IsoPickTarget::BaseOs => {
                                let (name, guest) = backend::infer_vm_from_iso(&iso);
                                let sz = backend::disk_file_size(&iso).unwrap_or(0);
                                if !self.store.base_images.iter().any(|b| b.file_path == iso) {
                                    self.store.base_images.insert(
                                        0,
                                        crate::models::BaseOsItem {
                                            id: Uuid::new_v4().to_string(),
                                            name,
                                            guest,
                                            file_path: iso,
                                            size_bytes: sz,
                                            downloaded: true,
                                        },
                                    );
                                    self.persist();
                                    self.set_toast("Added ISO image to Base OS library.", false);
                                }
                            }
                        }
                    }
                }
                BgEvent::VmDiskCreated { vm_name, result } => {
                    self.busy_status = None;
                    match result {
                        Ok(_) => self.set_toast(format!("Created VM \"{}\".", vm_name), false),
                        Err(e) => self.set_toast(
                            format!("VM \"{}\" created (disk deferred: {})", vm_name, e),
                            true,
                        ),
                    }
                }
                BgEvent::LocalIsosDiscovered { isos } => {
                    self.local_isos_in_flight = false;
                    self.local_isos = isos;
                }
                BgEvent::CodingAgentsDetected { agents } => {
                    self.coding_agents_in_flight = false;
                    self.coding_agents = agents;
                }
            }
        }
    }

    fn refresh_local_isos_async(&mut self, ctx: &egui::Context) {
        if self.local_isos_in_flight {
            return;
        }
        self.local_isos_in_flight = true;
        let data_dir = self.caps.data_dir.clone();
        self.spawn_bg(ctx, move |tx| {
            let isos = backend::discover_local_isos(&data_dir);
            let _ = tx.send(BgEvent::LocalIsosDiscovered { isos });
        });
    }

    fn refresh_coding_agents_async(&mut self, ctx: &egui::Context) {
        if self.coding_agents_in_flight {
            return;
        }
        self.coding_agents_in_flight = true;
        let exe_path = self.caps.exe_path.clone();
        self.spawn_bg(ctx, move |tx| {
            let agents = agents::detect_coding_agents(&exe_path);
            let _ = tx.send(BgEvent::CodingAgentsDetected { agents });
        });
    }

    fn poll_external_changes(&mut self) {
        if self.last_library_poll.elapsed() >= Duration::from_millis(600) {
            self.last_library_poll = Instant::now();
            let current_mtime = backend::library_mtime(&self.caps.data_dir);
            if current_mtime.is_some() && current_mtime != self.last_library_mtime {
                // Preserve live transient remote states across external library reloads
                let live_remotes: HashMap<String, (RemoteConnectionState, Option<String>)> = self
                    .store
                    .remote_computers
                    .iter()
                    .map(|c| (c.id.clone(), (c.state, c.host_info.clone())))
                    .collect();
                self.store = backend::load_library(&self.caps);
                for comp in &mut self.store.remote_computers {
                    if let Some((st, info)) = live_remotes.get(&comp.id) {
                        comp.state = *st;
                        comp.host_info = info.clone();
                    }
                }
                self.last_library_mtime = current_mtime;
            }
        }
        if self.last_activity_poll.elapsed() >= Duration::from_millis(1200) {
            self.last_activity_poll = Instant::now();
            let stamp = backend::activity_file_stamp(&self.caps.data_dir);
            if stamp != self.last_activity_stamp {
                self.last_activity_stamp = stamp;
                self.recent_activity = backend::load_recent_activity(&self.caps.data_dir, 25);
            }
        }
    }

    fn refresh_containers(&mut self, ctx: &egui::Context) {
        if self.containers_refresh_in_flight {
            return;
        }
        self.last_containers_refresh = Instant::now();
        self.containers_refresh_in_flight = true;
        let caps = self.caps.clone();
        let pref = self.store.containers.engine;
        self.spawn_bg(ctx, move |tx| {
            let result = backend::list_containers(&caps, pref);
            let _ = tx.send(BgEvent::ContainersListed { result });
        });
    }

    fn fetch_container_logs(&mut self, ctx: &egui::Context, container_id: String) {
        if self.container_logs_in_flight {
            return;
        }
        self.container_logs_in_flight = true;
        self.last_container_logs_refresh = Instant::now();
        let caps = self.caps.clone();
        let pref = self.store.containers.engine;
        self.spawn_bg(ctx, move |tx| {
            let result = backend::container_logs(&caps, pref, &container_id);
            let _ = tx.send(BgEvent::ContainerLogsLoaded {
                container_id,
                result,
            });
        });
    }

    fn pick_iso_async(&self, ctx: &egui::Context, target: IsoPickTarget) {
        self.spawn_bg(ctx, move |tx| {
            let path = backend::pick_iso_file();
            let _ = tx.send(BgEvent::IsoPicked { target, path });
        });
    }

    fn start_vm(&mut self, ctx: &egui::Context, vm_id: &str, headless: bool) {
        let Some(vm) = self.store.vms.iter().find(|v| v.id == vm_id).cloned() else {
            return;
        };
        self.tracker.phases.insert(vm.id.clone(), VmPhase::Starting);
        self.busy_status = Some(format!("Starting {}…", vm.name));
        let caps = self.caps.clone();
        self.spawn_bg(ctx, move |tx| {
            let result = backend::start_vm_process(&caps, &vm, headless);
            let _ = tx.send(BgEvent::VmStarted {
                vm_id: vm.id,
                vm_name: vm.name,
                result,
            });
        });
    }

    fn stop_vm(&mut self, ctx: &egui::Context, vm_id: &str, force: bool) {
        self.tracker
            .phases
            .insert(vm_id.to_string(), VmPhase::Stopping);
        self.busy_status = Some("Stopping VM…".to_string());
        let caps = self.caps.clone();
        let id = vm_id.to_string();
        self.spawn_bg(ctx, move |tx| {
            let result = backend::stop_vm_process(&caps, &id, force);
            let _ = tx.send(BgEvent::VmStopped { vm_id: id, result });
        });
    }

    fn suspend_vm(&mut self, ctx: &egui::Context, vm_id: &str) {
        self.tracker
            .phases
            .insert(vm_id.to_string(), VmPhase::Saving);
        self.busy_status = Some("Suspending VM to disk…".to_string());
        let caps = self.caps.clone();
        let id = vm_id.to_string();
        self.spawn_bg(ctx, move |tx| {
            let result = backend::suspend_vm_process(&caps, &id);
            let _ = tx.send(BgEvent::VmSuspended { vm_id: id, result });
        });
    }

    fn pause_vm(&mut self, ctx: &egui::Context, vm_id: &str) {
        let caps = self.caps.clone();
        let id = vm_id.to_string();
        self.spawn_bg(ctx, move |tx| {
            let result = backend::pause_vm_process(&caps, &id);
            let _ = tx.send(BgEvent::VmPaused { vm_id: id, result });
        });
    }

    fn resume_vm(&mut self, ctx: &egui::Context, vm_id: &str) {
        let caps = self.caps.clone();
        let id = vm_id.to_string();
        self.spawn_bg(ctx, move |tx| {
            let result = backend::resume_vm_process(&caps, &id);
            let _ = tx.send(BgEvent::VmResumed { vm_id: id, result });
        });
    }

    fn reset_vm(&mut self, ctx: &egui::Context, vm_id: &str) {
        let caps = self.caps.clone();
        let id = vm_id.to_string();
        self.spawn_bg(ctx, move |tx| {
            let result = backend::reset_vm_process(&caps, &id);
            let _ = tx.send(BgEvent::VmReset { result });
        });
    }

    fn clone_vm(&mut self, ctx: &egui::Context, vm_id: &str) {
        let Some(orig) = self.store.vms.iter().find(|v| v.id == vm_id).cloned() else {
            return;
        };
        if self.tracker.phase(&orig.id).is_active() {
            self.set_toast(format!("Shut down \"{}\" to clone it.", orig.name), true);
            return;
        }
        let mut clone = orig.clone();
        clone.id = format!("vm-clone-{}", &Uuid::new_v4().to_string()[..6]);
        clone.name = format!("{} Clone", orig.name);
        clone.ssh_host_port = backend::next_free_ssh_port(&self.store.vms);
        clone.disk_path = Path::new(&clone.location)
            .join(format!("{}.qcow2", clone.id))
            .to_string_lossy()
            .to_string();
        clone.created_at = Utc::now();
        clone.last_started_at = None;
        for pf in &mut clone.port_forwards {
            if pf.guest_port == 22 {
                pf.host_port = clone.ssh_host_port;
            }
        }
        self.busy_status = Some(format!("Cloning {}…", orig.name));
        let caps = self.caps.clone();
        let orig_disk = orig.disk_path.clone();
        let orig_name = orig.name.clone();
        self.spawn_bg(ctx, move |tx| {
            let result = backend::clone_disk_image(&caps, &orig_disk, &clone.disk_path);
            let _ = tx.send(BgEvent::VmCloned {
                clone,
                orig_name,
                result,
            });
        });
    }

    fn delete_vm(&mut self, ctx: &egui::Context, vm_id: &str) {
        if let Some(pos) = self.store.vms.iter().position(|v| v.id == vm_id) {
            let removed = self.store.vms.remove(pos);
            if self.selected_vm_id.as_deref() == Some(vm_id) {
                self.selected_vm_id = self.store.vms.first().map(|v| v.id.clone());
            }
            if self.open_console_vm_id.as_deref() == Some(vm_id) {
                self.open_console_vm_id = None;
            }
            if self.vm_settings_target_id.as_deref() == Some(vm_id) {
                self.vm_settings_target_id = None;
            }
            self.persist();
            self.busy_status = Some(format!("Removing {}…", removed.name));
            let caps = self.caps.clone();
            self.spawn_bg(ctx, move |tx| {
                let result = backend::delete_vm_files(&caps, &removed);
                let _ = tx.send(BgEvent::VmDeleted { result });
            });
        }
    }

    fn take_snapshot(&mut self, ctx: &egui::Context, vm_id: &str, name: &str) {
        let Some(vm) = self.store.vms.iter().find(|v| v.id == vm_id).cloned() else {
            return;
        };
        let running = self.tracker.phase(&vm.id) == VmPhase::Running;
        if running && vm.gpu_acceleration && !vm.guest.is_windows() {
            self.set_toast(
                format!(
                    "Shut down \"{}\" to take a snapshot. With GPU acceleration, Linux can't save live state.",
                    vm.name
                ),
                true,
            );
            return;
        }
        self.busy_status = Some(format!("Saving snapshot \"{}\"…", name));
        let caps = self.caps.clone();
        let snap_name = name.to_string();
        self.spawn_bg(ctx, move |tx| {
            let result = backend::create_qcow2_snapshot(&caps, &vm, &snap_name);
            let _ = tx.send(BgEvent::VmSnapshotCreated {
                vm_id: vm.id,
                name: snap_name,
                running,
                result,
            });
        });
    }

    fn run_hub_script_async(&mut self, ctx: &egui::Context, idx: usize) {
        let Some(sc) = self.store.scripts.get(idx).cloned() else {
            return;
        };
        if self.running_script_ids.contains(&sc.id) {
            self.set_toast(format!("“{}” is already running.", sc.name), true);
            return;
        }

        let target_vm = if !sc.run_on_this_pc {
            let found = sc
                .target_vm_ids
                .first()
                .and_then(|id| self.store.vms.iter().find(|v| &v.id == id))
                .cloned();
            if found.is_none() {
                self.set_toast(
                    format!(
                        "Select a target VM for “{}” before running (refusing to fall back to This PC).",
                        sc.name
                    ),
                    true,
                );
                return;
            }
            found
        } else {
            None
        };

        self.running_script_ids.insert(sc.id.clone());
        self.selected_script_id = Some(sc.id.clone());
        self.hub_editing = false;
        let caps = self.caps.clone();
        let all_vms = self.store.vms.clone();
        self.spawn_bg(ctx, move |tx| {
            let run = match target_vm {
                Some(vm) if sc.clone_each_run => backend::run_hub_script_on_cloned_vm(
                    &caps,
                    &sc.body,
                    sc.language,
                    &vm,
                    &all_vms,
                    sc.timeout_seconds,
                ),
                Some(vm) => backend::run_hub_script(
                    &caps,
                    &sc.body,
                    sc.language,
                    HubScriptTarget::Vm(&vm),
                    sc.timeout_seconds,
                ),
                None => backend::run_hub_script(
                    &caps,
                    &sc.body,
                    sc.language,
                    HubScriptTarget::ThisPc,
                    sc.timeout_seconds,
                ),
            };
            let _ = tx.send(BgEvent::HubScriptFinished {
                script_id: sc.id,
                script_name: sc.name,
                run,
            });
        });
    }

    fn handle_shortcuts(&mut self, ctx: &egui::Context) {
        let mut switch_to_containers = false;
        ctx.input(|i| {
            if i.modifiers.ctrl || i.modifiers.command {
                if i.key_pressed(egui::Key::Num1) {
                    self.section = MainSection::Machines;
                } else if i.key_pressed(egui::Key::Num2) {
                    self.section = MainSection::Remote;
                } else if i.key_pressed(egui::Key::Num3) {
                    self.section = MainSection::Containers;
                    switch_to_containers = true;
                } else if i.key_pressed(egui::Key::Num4) {
                    self.section = MainSection::Hub;
                }
            }
        });
        if switch_to_containers {
            self.refresh_containers(ctx);
        }
    }

    fn handle_screenshot_mode(&mut self, ctx: &egui::Context) {
        let Some(target_path) = self.screenshot_path.clone() else {
            return;
        };

        let captured = ctx.input(|i| {
            for ev in &i.raw.events {
                if let egui::Event::Screenshot { image, .. } = ev {
                    return Some(image.clone());
                }
            }
            None
        });

        if let Some(color_img) = captured {
            let [w, h] = color_img.size;
            let mut rgba = Vec::with_capacity(w * h * 4);
            for px in &color_img.pixels {
                rgba.extend_from_slice(&px.to_array());
            }
            if let Some(parent) = target_path.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            if let Some(buf) = image::RgbaImage::from_raw(w as u32, h as u32, rgba) {
                let _ = buf.save(&target_path);
            }
            self.screenshot_done = true;
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            return;
        }

        self.frame_count = self.frame_count.saturating_add(1);
        ctx.request_repaint();

        if self.frame_count >= 120 && !self.screenshot_requested {
            self.screenshot_requested = true;
            ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(egui::UserData::default()));
        }
    }

    // ========================================================================
    // TOP LIBRARY HEADERBAR
    // ========================================================================
    fn draw_headerbar(&mut self, ctx: &egui::Context, p: Palette) {
        egui::TopBottomPanel::top("vmstudio_headerbar")
            .show_separator_line(false)
            .frame(
                egui::Frame::NONE
                    .fill(p.window_bg)
                    .inner_margin(Margin::symmetric(12, 8)),
            )
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    // Left pill capsule: 4 section toggle buttons
                    egui::Frame::NONE
                        .fill(Color32::TRANSPARENT)
                        .stroke(Stroke::new(1.0_f32, p.border))
                        .corner_radius(CornerRadius::same(20))
                        .inner_margin(Margin::symmetric(5, 4))
                        .show(ui, |ui| {
                            ui.spacing_mut().item_spacing.x = 4.0;
                            if theme::titlebar_round_button(
                                ui,
                                self.section == MainSection::Machines,
                                "Virtual Machines (Ctrl+1)",
                                p,
                                theme::draw_icon_vms,
                            )
                            .clicked()
                            {
                                self.section = MainSection::Machines;
                            }

                            theme::titlebar_separator(ui, p);

                            if theme::titlebar_round_button(
                                ui,
                                self.section == MainSection::Remote,
                                "Remote (Ctrl+2)",
                                p,
                                theme::draw_icon_remote,
                            )
                            .clicked()
                            {
                                self.section = MainSection::Remote;
                            }

                            if theme::titlebar_round_button(
                                ui,
                                self.section == MainSection::Containers,
                                "Containers (Ctrl+3)",
                                p,
                                theme::draw_icon_containers,
                            )
                            .clicked()
                            {
                                self.section = MainSection::Containers;
                                self.refresh_containers(ctx);
                            }

                            if theme::titlebar_round_button(
                                ui,
                                self.section == MainSection::Hub,
                                "Hub (Ctrl+4)",
                                p,
                                theme::draw_icon_hub,
                            )
                            .clicked()
                            {
                                self.section = MainSection::Hub;
                            }
                        });

                    ui.add_space(10.0);

                    let section_title = match self.section {
                        MainSection::Machines => "Virtual Machines",
                        MainSection::Remote => "Remote",
                        MainSection::Containers => "Containers",
                        MainSection::Hub => "Hub",
                    };
                    ui.label(
                        egui::RichText::new(section_title)
                            .size(14.5)
                            .strong()
                            .color(p.fg),
                    );
                    if self.section == MainSection::Containers {
                        theme::beta_badge(ui, p);
                    }

                    // Right-aligned controls
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        egui::Frame::NONE
                            .fill(Color32::TRANSPARENT)
                            .stroke(Stroke::new(1.0_f32, p.border))
                            .corner_radius(CornerRadius::same(20))
                            .inner_margin(Margin::symmetric(5, 4))
                            .show(ui, |ui| {
                                ui.spacing_mut().item_spacing.x = 4.0;

                                if matches!(
                                    self.section,
                                    MainSection::Containers | MainSection::Hub
                                ) {
                                    let is_open = match self.section {
                                        MainSection::Containers => self.containers_sidebar_open,
                                        MainSection::Hub => self.hub_sidebar_open,
                                        _ => false,
                                    };
                                    if theme::titlebar_round_button(
                                        ui,
                                        is_open,
                                        "Show Sidebar",
                                        p,
                                        theme::draw_icon_sidebar,
                                    )
                                    .clicked()
                                    {
                                        match self.section {
                                            MainSection::Containers => {
                                                self.containers_sidebar_open =
                                                    !self.containers_sidebar_open
                                            }
                                            MainSection::Hub => {
                                                self.hub_sidebar_open = !self.hub_sidebar_open
                                            }
                                            _ => {}
                                        }
                                    }
                                }

                                let add_tip = match self.section {
                                    MainSection::Machines => "New Virtual Machine",
                                    MainSection::Remote => "Add Computer…",
                                    MainSection::Containers => "New Container",
                                    MainSection::Hub => "New Script",
                                };
                                if theme::titlebar_round_button(
                                    ui,
                                    false,
                                    add_tip,
                                    p,
                                    theme::draw_icon_plus,
                                )
                                .clicked()
                                {
                                    match self.section {
                                        MainSection::Machines => {
                                            self.local_isos =
                                                backend::discover_local_isos(&self.caps.data_dir);
                                            self.new_vm = NewVmDraft::new(
                                                self.caps.host_cpus,
                                                self.caps.host_ram_total_mb,
                                            );
                                            self.show_new_vm = true;
                                        }
                                        MainSection::Remote => {
                                            self.new_computer = NewComputerDraft::default();
                                            self.show_add_computer = true;
                                        }
                                        MainSection::Containers => {
                                            self.show_container_gallery = true;
                                        }
                                        MainSection::Hub => {
                                            self.create_default_script();
                                        }
                                    }
                                }

                                if theme::titlebar_round_button(
                                    ui,
                                    self.show_app_settings,
                                    "Settings",
                                    p,
                                    theme::draw_icon_settings,
                                )
                                .clicked()
                                {
                                    self.coding_agents =
                                        agents::detect_coding_agents(&self.caps.exe_path);
                                    self.show_app_settings = true;
                                }
                            });

                        ui.add_space(6.0);

                        // AI Agents quick status pill
                        let added_count = self
                            .coding_agents
                            .iter()
                            .filter(|a| a.status == AgentInstallStatus::Added)
                            .count();
                        let mcp_label = if self.store.agents_can_manage_vms {
                            if added_count > 0 {
                                format!("MCP · {} agents", added_count)
                            } else {
                                "AI Agents Ready".to_string()
                            }
                        } else {
                            "AI Agents Off".to_string()
                        };
                        let mcp_dot = if self.store.agents_can_manage_vms {
                            p.green
                        } else {
                            p.fg_tertiary
                        };
                        let pill_resp = egui::Frame::NONE
                            .fill(Color32::TRANSPARENT)
                            .stroke(Stroke::new(1.0_f32, p.border))
                            .corner_radius(CornerRadius::same(18))
                            .inner_margin(Margin::symmetric(12, 4))
                            .show(ui, |ui| {
                                ui.set_min_height(28.0);
                                ui.horizontal_centered(|ui| {
                                    ui.spacing_mut().item_spacing.x = 6.0;
                                    let (drect, _) = ui.allocate_exact_size(
                                        Vec2::splat(8.0),
                                        egui::Sense::hover(),
                                    );
                                    ui.painter().circle_filled(drect.center(), 3.8, mcp_dot);
                                    ui.label(
                                        egui::RichText::new(mcp_label)
                                            .size(12.0)
                                            .color(p.fg_secondary),
                                    );
                                });
                            })
                            .response
                            .interact(egui::Sense::click())
                            .on_hover_text("Configure AI Agents & MCP server access");
                        if pill_resp.clicked() {
                            self.coding_agents = agents::detect_coding_agents(&self.caps.exe_path);
                            self.app_settings_pane = AppSettingsPane::AiAgents;
                            self.show_app_settings = true;
                        }
                    });
                });
            });
    }

    fn create_default_script(&mut self) {
        let script = HubScript {
            id: format!("script-{}", &Uuid::new_v4().to_string()[..6]),
            name: "New Script".to_string(),
            language: ScriptLanguage::Shell,
            color: HubColor::Blue,
            body: "#!/usr/bin/env bash\n".to_string(),
            run_on_this_pc: true,
            target_vm_ids: vec![],
            clone_each_run: false,
            timeout_seconds: 120,
            runs: vec![],
        };
        self.selected_script_id = Some(script.id.clone());
        self.hub_sidebar_open = true;
        self.hub_editing = true;
        self.store.scripts.push(script);
        self.persist();
    }

    // ========================================================================
    // BOTTOM STATUS BAR
    // ========================================================================
    fn draw_footer(&mut self, ctx: &egui::Context, p: Palette) {
        egui::TopBottomPanel::bottom("vmstudio_footer")
            .show_separator_line(false)
            .frame(
                egui::Frame::NONE
                    .fill(p.window_bg)
                    .stroke(Stroke::new(1.0_f32, p.separator))
                    .inner_margin(Margin::symmetric(16, 6)),
            )
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    let kvm_color = if self.caps.kvm_available {
                        p.green
                    } else {
                        p.orange
                    };
                    let (r, _) = ui.allocate_exact_size(Vec2::splat(8.0), egui::Sense::hover());
                    ui.painter().circle_filled(r.center(), 3.5, kvm_color);
                    let kvm_text = if self.caps.kvm_available {
                        format!(
                            "KVM Ready · {} CPUs · {:.1}/{:.1} GB RAM free",
                            self.caps.host_cpus,
                            self.caps.host_ram_avail_mb as f64 / 1024.0,
                            self.caps.host_ram_total_mb as f64 / 1024.0
                        )
                    } else {
                        "QEMU software emulation (KVM unavailable)".to_string()
                    };
                    ui.label(egui::RichText::new(kvm_text).size(11.5).color(p.fg_secondary));

                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let running = self
                            .store
                            .vms
                            .iter()
                            .filter(|v| self.tracker.phase(&v.id) == VmPhase::Running)
                            .count();
                        let summary = format!(
                            "{} {} · {} running",
                            self.store.vms.len(),
                            if self.store.vms.len() == 1 { "VM" } else { "VMs" },
                            running
                        );
                        ui.label(egui::RichText::new(summary).size(11.5).color(p.fg_secondary));

                        if let Some(busy) = &self.busy_status {
                            ui.add_space(12.0);
                            ui.label(egui::RichText::new(busy).size(11.5).color(p.accent));
                        } else if let Some((msg, is_err, since)) = &self.toast {
                            if since.elapsed() < Duration::from_secs(6) {
                                ui.add_space(12.0);
                                let col = if *is_err { p.red } else { p.green };
                                ui.label(egui::RichText::new(msg).size(11.5).color(col));
                            }
                        }
                    });
                });
            });
    }

    // ========================================================================
    // SECTION 1: VIRTUAL MACHINES
    // ========================================================================
    fn draw_machines_section(&mut self, ctx: &egui::Context, ui: &mut Ui, p: Palette) {
        if let Some(open_id) = self.open_console_vm_id.clone() {
            self.draw_vm_window_view(ctx, ui, p, &open_id);
            return;
        }

        egui::ScrollArea::vertical()
            .id_salt("machines_list_scroll")
            .show(ui, |ui| {
                centered_column(ui, 820.0, |ui| {
                    if self.store.vms.is_empty() {
                        ui.vertical_centered(|ui| {
                            ui.add_space(26.0);
                            let (rect, _) =
                                ui.allocate_exact_size(Vec2::splat(48.0), egui::Sense::hover());
                            ui.painter().rect_stroke(
                                rect,
                                CornerRadius::same(12),
                                Stroke::new(2.0_f32, p.fg_tertiary),
                                StrokeKind::Inside,
                            );
                            ui.painter().text(
                                rect.center(),
                                egui::Align2::CENTER_CENTER,
                                "VM",
                                egui::FontId::proportional(18.0),
                                p.fg_tertiary,
                            );
                            ui.add_space(10.0);
                            ui.label(
                                egui::RichText::new("No Virtual Machines")
                                    .size(16.0)
                                    .strong()
                                    .color(p.fg),
                            );
                            ui.add_space(4.0);
                            ui.label(
                                egui::RichText::new(
                                    "Create a Linux or Windows virtual machine from any ISO image, or let a connected AI coding agent create one via MCP.",
                                )
                                .size(13.0)
                                .color(p.fg_secondary),
                            );
                            ui.add_space(12.0);
                            if ui
                                .add(
                                    egui::Button::new(
                                        egui::RichText::new("+ New Virtual Machine")
                                            .color(Color32::WHITE),
                                    )
                                    .fill(p.accent),
                                )
                                .clicked()
                            {
                                self.local_isos = backend::discover_local_isos(&self.caps.data_dir);
                                self.new_vm = NewVmDraft::new(
                                    self.caps.host_cpus,
                                    self.caps.host_ram_total_mb,
                                );
                                self.show_new_vm = true;
                            }
                        });

                        if !self.local_isos.is_empty() {
                            ui.add_space(22.0);
                            ui.label(
                                egui::RichText::new("QUICK START FROM DETECTED ISO IMAGES")
                                    .size(11.0)
                                    .strong()
                                    .color(p.fg_secondary),
                            );
                            ui.add_space(6.0);
                            let mut pick_iso: Option<String> = None;
                            egui::Frame::NONE
                                .fill(p.card_bg)
                                .stroke(Stroke::new(1.0_f32, p.border))
                                .corner_radius(CornerRadius::same(12))
                                .inner_margin(Margin::same(12))
                                .show(ui, |ui| {
                                    ui.set_width(ui.available_width());
                                    for (i, iso) in self.local_isos.iter().take(4).enumerate() {
                                        if i > 0 {
                                            ui.separator();
                                        }
                                        ui.horizontal(|ui| {
                                            ui.vertical(|ui| {
                                                ui.label(
                                                    egui::RichText::new(&iso.name)
                                                        .size(13.5)
                                                        .strong()
                                                        .color(p.fg),
                                                );
                                                ui.label(
                                                    egui::RichText::new(format!(
                                                        "{} · {}",
                                                        backend::format_bytes(iso.size_bytes),
                                                        iso.path
                                                    ))
                                                    .monospace()
                                                    .size(10.5)
                                                    .color(p.fg_secondary),
                                                );
                                            });
                                            ui.with_layout(
                                                egui::Layout::right_to_left(egui::Align::Center),
                                                |ui| {
                                                    if ui.button("Create VM").clicked() {
                                                        pick_iso = Some(iso.path.clone());
                                                    }
                                                },
                                            );
                                        });
                                    }
                                });
                            if let Some(iso_path) = pick_iso {
                                self.new_vm = NewVmDraft::new(
                                    self.caps.host_cpus,
                                    self.caps.host_ram_total_mb,
                                );
                                self.new_vm.apply_iso(
                                    iso_path,
                                    self.caps.host_cpus,
                                    self.caps.host_ram_total_mb,
                                );
                                self.show_new_vm = true;
                            }
                        }

                        self.draw_agents_summary_card(ui, p, false);
                        return;
                    }

                    // Boxed-list of Virtual Machines
                    let vm_ids: Vec<String> = self.store.vms.iter().map(|v| v.id.clone()).collect();
                    let mut action_start: Option<(String, bool)> = None;
                    let mut action_stop: Option<(String, bool)> = None;
                    let mut action_pause: Option<String> = None;
                    let mut action_resume: Option<String> = None;
                    let mut action_reset: Option<String> = None;
                    let mut action_suspend: Option<String> = None;
                    let mut action_open: Option<String> = None;
                    let mut action_settings: Option<(String, VmSettingsPane)> = None;
                    let mut action_snapshot: Option<String> = None;
                    let mut action_clone: Option<String> = None;
                    let mut action_delete: Option<String> = None;
                    let mut action_toggle_agent: Option<String> = None;

                    egui::Frame::NONE
                        .fill(p.card_bg)
                        .stroke(Stroke::new(1.0_f32, p.border))
                        .corner_radius(CornerRadius::same(12))
                        .show(ui, |ui| {
                            for (idx, vm_id) in vm_ids.iter().enumerate() {
                                if idx > 0 {
                                    let (sep_rect, _) = ui.allocate_exact_size(
                                        Vec2::new(ui.available_width(), 1.0),
                                        egui::Sense::hover(),
                                    );
                                    ui.painter().line_segment(
                                        [
                                            Pos2::new(sep_rect.left() + 14.0, sep_rect.center().y),
                                            Pos2::new(sep_rect.right() - 14.0, sep_rect.center().y),
                                        ],
                                        Stroke::new(1.0_f32, p.separator),
                                    );
                                }

                                let Some(vm) =
                                    self.store.vms.iter().find(|v| &v.id == vm_id).cloned()
                                else {
                                    continue;
                                };
                                let phase = self.tracker.phase(&vm.id);
                                let selected =
                                    self.selected_vm_id.as_deref() == Some(vm.id.as_str());

                                let row_bg = if selected {
                                    Color32::from_rgba_unmultiplied(
                                        p.accent.r(),
                                        p.accent.g(),
                                        p.accent.b(),
                                        28,
                                    )
                                } else {
                                    Color32::TRANSPARENT
                                };

                                let row_corners = CornerRadius {
                                    nw: if idx == 0 { 11 } else { 0 },
                                    ne: if idx == 0 { 11 } else { 0 },
                                    sw: if idx + 1 == vm_ids.len() { 11 } else { 0 },
                                    se: if idx + 1 == vm_ids.len() { 11 } else { 0 },
                                };

                                ui.push_id(&vm.id, |ui| {
                                    egui::Frame::NONE
                                        .fill(row_bg)
                                        .corner_radius(row_corners)
                                        .inner_margin(Margin::symmetric(14, 12))
                                        .show(ui, |ui| {
                                            ui.horizontal(|ui| {
                                                ui.spacing_mut().item_spacing.x = 12.0;

                                                // Clickable VM info area (does NOT cover action buttons)
                                                let info_resp = ui
                                                    .horizontal(|ui| {
                                                        ui.spacing_mut().item_spacing.x = 12.0;
                                                        theme::draw_vm_symbol(
                                                            ui, vm.guest, phase, p.card_bg,
                                                        );

                                                        ui.vertical(|ui| {
                                                            ui.spacing_mut().item_spacing.y = 2.0;
                                                            ui.horizontal(|ui| {
                                                                ui.label(
                                                                    egui::RichText::new(&vm.name)
                                                                        .size(14.5)
                                                                        .strong()
                                                                        .color(p.fg),
                                                                );
                                                                if vm.agent_control_enabled {
                                                                    let badge_fg = if self.store.dark_mode {
                                                                        Color32::from_rgb(0xe8, 0xc8, 0xff)
                                                                    } else {
                                                                        Color32::from_rgb(0x6b, 0x21, 0xa8)
                                                                    };
                                                                    let badge_bg = if self.store.dark_mode {
                                                                        Color32::from_rgba_unmultiplied(
                                                                            0xaf, 0x52, 0xde, 68,
                                                                        )
                                                                    } else {
                                                                        Color32::from_rgba_unmultiplied(
                                                                            0x93, 0x33, 0xea, 28,
                                                                        )
                                                                    };
                                                                    theme::pill_badge(
                                                                        ui,
                                                                        "Agent Control",
                                                                        badge_fg,
                                                                        badge_bg,
                                                                    );
                                                                }
                                                            });
                                                            ui.label(
                                                                egui::RichText::new(
                                                                    vm.summary_detail(phase),
                                                                )
                                                                .size(12.0)
                                                                .color(p.fg_secondary),
                                                            );
                                                        });
                                                    })
                                                    .response
                                                    .interact(egui::Sense::click());

                                                if info_resp.clicked() {
                                                    self.selected_vm_id = Some(vm.id.clone());
                                                }
                                                if info_resp.double_clicked() {
                                                    self.selected_vm_id = Some(vm.id.clone());
                                                    action_open = Some(vm.id.clone());
                                                }

                                                ui.with_layout(
                                                    egui::Layout::right_to_left(
                                                        egui::Align::Center,
                                                    ),
                                                    |ui| {
                                                        ui.spacing_mut().item_spacing.x = 6.0;

                                                        let popup_id = ui.make_persistent_id((
                                                            "vm_row_menu",
                                                            &vm.id,
                                                        ));
                                                        let menu_btn = ui
                                                            .button(
                                                                egui::RichText::new("•••")
                                                                    .size(13.0),
                                                            )
                                                            .on_hover_text("More actions");
                                                        if menu_btn.clicked() {
                                                            ui.memory_mut(|m| {
                                                                m.toggle_popup(popup_id)
                                                            });
                                                        }

                                                        egui::popup_below_widget(
                                                            ui,
                                                            popup_id,
                                                            &menu_btn,
                                                            egui::PopupCloseBehavior::CloseOnClickOutside,
                                                            |ui| {
                                                                ui.set_min_width(175.0);
                                                                if ui
                                                                    .add_enabled(
                                                                        !phase.is_active(),
                                                                        egui::Button::new("Start")
                                                                            .frame(false)
                                                                            .min_size(Vec2::new(
                                                                                165.0, 24.0,
                                                                            )),
                                                                    )
                                                                    .clicked()
                                                                {
                                                                    action_start = Some((
                                                                        vm.id.clone(),
                                                                        false,
                                                                    ));
                                                                    ui.memory_mut(|m| {
                                                                        m.close_popup()
                                                                    });
                                                                }
                                                                if !phase.is_active()
                                                                    && ui
                                                                        .add(
                                                                            egui::Button::new(
                                                                                "Start in Background",
                                                                            )
                                                                            .frame(false)
                                                                            .min_size(Vec2::new(
                                                                                165.0, 24.0,
                                                                            )),
                                                                        )
                                                                        .clicked()
                                                                {
                                                                    action_start = Some((
                                                                        vm.id.clone(),
                                                                        true,
                                                                    ));
                                                                    ui.memory_mut(|m| {
                                                                        m.close_popup()
                                                                    });
                                                                }
                                                                if ui
                                                                    .add_enabled(
                                                                        phase.is_active(),
                                                                        egui::Button::new("Stop")
                                                                            .frame(false)
                                                                            .min_size(Vec2::new(
                                                                                165.0, 24.0,
                                                                            )),
                                                                    )
                                                                    .clicked()
                                                                {
                                                                    action_stop = Some((
                                                                        vm.id.clone(),
                                                                        false,
                                                                    ));
                                                                    ui.memory_mut(|m| {
                                                                        m.close_popup()
                                                                    });
                                                                }
                                                                if phase.is_active() {
                                                                    if ui
                                                                        .add(
                                                                            egui::Button::new(
                                                                                "Force Stop",
                                                                            )
                                                                            .frame(false)
                                                                            .min_size(Vec2::new(
                                                                                165.0, 24.0,
                                                                            )),
                                                                        )
                                                                        .clicked()
                                                                    {
                                                                        action_stop = Some((
                                                                            vm.id.clone(),
                                                                            true,
                                                                        ));
                                                                        ui.memory_mut(|m| {
                                                                            m.close_popup()
                                                                        });
                                                                    }
                                                                    ui.separator();
                                                                    if ui
                                                                        .add(
                                                                            egui::Button::new(
                                                                                "Open Window",
                                                                            )
                                                                            .frame(false)
                                                                            .min_size(Vec2::new(
                                                                                165.0, 24.0,
                                                                            )),
                                                                        )
                                                                        .clicked()
                                                                    {
                                                                        action_open =
                                                                            Some(vm.id.clone());
                                                                        ui.memory_mut(|m| {
                                                                            m.close_popup()
                                                                        });
                                                                    }
                                                                    if phase == VmPhase::Paused {
                                                                        if ui
                                                                            .add(
                                                                                egui::Button::new(
                                                                                    "Resume",
                                                                                )
                                                                                .frame(false)
                                                                                .min_size(Vec2::new(
                                                                                    165.0, 24.0,
                                                                                )),
                                                                            )
                                                                            .clicked()
                                                                        {
                                                                            action_resume = Some(
                                                                                vm.id.clone(),
                                                                            );
                                                                            ui.memory_mut(|m| {
                                                                                m.close_popup()
                                                                            });
                                                                        }
                                                                    } else if ui
                                                                        .add(
                                                                            egui::Button::new(
                                                                                "Pause",
                                                                            )
                                                                            .frame(false)
                                                                            .min_size(Vec2::new(
                                                                                165.0, 24.0,
                                                                            )),
                                                                        )
                                                                        .clicked()
                                                                    {
                                                                        action_pause =
                                                                            Some(vm.id.clone());
                                                                        ui.memory_mut(|m| {
                                                                            m.close_popup()
                                                                        });
                                                                    }
                                                                    if ui
                                                                        .add(
                                                                            egui::Button::new(
                                                                                "Suspend",
                                                                            )
                                                                            .frame(false)
                                                                            .min_size(Vec2::new(
                                                                                165.0, 24.0,
                                                                            )),
                                                                        )
                                                                        .clicked()
                                                                    {
                                                                        action_suspend =
                                                                            Some(vm.id.clone());
                                                                        ui.memory_mut(|m| {
                                                                            m.close_popup()
                                                                        });
                                                                    }
                                                                    if ui
                                                                        .add(
                                                                            egui::Button::new(
                                                                                "Restart",
                                                                            )
                                                                            .frame(false)
                                                                            .min_size(Vec2::new(
                                                                                165.0, 24.0,
                                                                            )),
                                                                        )
                                                                        .clicked()
                                                                    {
                                                                        action_reset =
                                                                            Some(vm.id.clone());
                                                                        ui.memory_mut(|m| {
                                                                            m.close_popup()
                                                                        });
                                                                    }
                                                                }
                                                                ui.separator();
                                                                if ui
                                                                    .add(
                                                                        egui::Button::new(
                                                                            "Settings…",
                                                                        )
                                                                        .frame(false)
                                                                        .min_size(Vec2::new(
                                                                            165.0, 24.0,
                                                                        )),
                                                                    )
                                                                    .clicked()
                                                                {
                                                                    action_settings = Some((
                                                                        vm.id.clone(),
                                                                        VmSettingsPane::General,
                                                                    ));
                                                                    ui.memory_mut(|m| {
                                                                        m.close_popup()
                                                                    });
                                                                }
                                                                if ui
                                                                    .add(
                                                                        egui::Button::new(
                                                                            "Manage Snapshots…",
                                                                        )
                                                                        .frame(false)
                                                                        .min_size(Vec2::new(
                                                                            165.0, 24.0,
                                                                        )),
                                                                    )
                                                                    .clicked()
                                                                {
                                                                    action_settings = Some((
                                                                        vm.id.clone(),
                                                                        VmSettingsPane::Snapshots,
                                                                    ));
                                                                    ui.memory_mut(|m| {
                                                                        m.close_popup()
                                                                    });
                                                                }
                                                                if ui
                                                                    .add(
                                                                        egui::Button::new(
                                                                            "Take Snapshot…",
                                                                        )
                                                                        .frame(false)
                                                                        .min_size(Vec2::new(
                                                                            165.0, 24.0,
                                                                        )),
                                                                    )
                                                                    .clicked()
                                                                {
                                                                    action_snapshot =
                                                                        Some(vm.id.clone());
                                                                    ui.memory_mut(|m| {
                                                                        m.close_popup()
                                                                    });
                                                                }
                                                                let ac_label = if vm
                                                                    .agent_control_enabled
                                                                {
                                                                    "Disable Agent Control"
                                                                } else {
                                                                    "Allow Agent Control"
                                                                };
                                                                if ui
                                                                    .add(
                                                                        egui::Button::new(ac_label)
                                                                            .frame(false)
                                                                            .min_size(Vec2::new(
                                                                                165.0, 24.0,
                                                                            )),
                                                                    )
                                                                    .clicked()
                                                                {
                                                                    action_toggle_agent =
                                                                        Some(vm.id.clone());
                                                                    ui.memory_mut(|m| {
                                                                        m.close_popup()
                                                                    });
                                                                }
                                                                if ui
                                                                    .add(
                                                                        egui::Button::new("Clone")
                                                                            .frame(false)
                                                                            .min_size(Vec2::new(
                                                                                165.0, 24.0,
                                                                            )),
                                                                    )
                                                                    .clicked()
                                                                {
                                                                    action_clone =
                                                                        Some(vm.id.clone());
                                                                    ui.memory_mut(|m| {
                                                                        m.close_popup()
                                                                    });
                                                                }
                                                                ui.separator();
                                                                if ui
                                                                    .add(
                                                                        egui::Button::new(
                                                                            egui::RichText::new(
                                                                                "Delete",
                                                                            )
                                                                            .color(p.red),
                                                                        )
                                                                        .frame(false)
                                                                        .min_size(Vec2::new(
                                                                            165.0, 24.0,
                                                                        )),
                                                                    )
                                                                    .clicked()
                                                                {
                                                                    action_delete =
                                                                        Some(vm.id.clone());
                                                                    ui.memory_mut(|m| {
                                                                        m.close_popup()
                                                                    });
                                                                }
                                                            },
                                                        );

                                                        if ui.button("Settings").clicked() {
                                                            action_settings = Some((
                                                                vm.id.clone(),
                                                                VmSettingsPane::General,
                                                            ));
                                                        }

                                                        if phase.is_active() {
                                                            if ui.button("Stop").clicked() {
                                                                action_stop =
                                                                    Some((vm.id.clone(), false));
                                                            }
                                                            if ui
                                                                .add(
                                                                    egui::Button::new(
                                                                        egui::RichText::new("Open")
                                                                            .color(Color32::WHITE),
                                                                    )
                                                                    .fill(p.accent),
                                                                )
                                                                .clicked()
                                                            {
                                                                action_open = Some(vm.id.clone());
                                                            }
                                                        } else if ui.button("Start").clicked() {
                                                            action_start =
                                                                Some((vm.id.clone(), false));
                                                        }
                                                    },
                                                );
                                            });
                                        });
                                });
                            }
                        });

                    if let Some((id, headless)) = action_start {
                        self.start_vm(ctx, &id, headless);
                    }
                    if let Some((id, force)) = action_stop {
                        self.stop_vm(ctx, &id, force);
                    }
                    if let Some(id) = action_pause {
                        self.pause_vm(ctx, &id);
                    }
                    if let Some(id) = action_resume {
                        self.resume_vm(ctx, &id);
                    }
                    if let Some(id) = action_suspend {
                        self.suspend_vm(ctx, &id);
                    }
                    if let Some(id) = action_reset {
                        self.reset_vm(ctx, &id);
                    }
                    if let Some(id) = action_open {
                        self.open_vm_console(id);
                    }
                    if let Some((id, pane)) = action_settings {
                        self.vm_settings_target_id = Some(id);
                        self.vm_settings_pane = pane;
                    }
                    if let Some(id) = action_snapshot {
                        let count = self
                            .store
                            .vms
                            .iter()
                            .find(|v| v.id == id)
                            .map(|v| v.snapshots.len() + 1)
                            .unwrap_or(1);
                        self.snapshot_name_input = format!("Snapshot {}", count);
                        self.snapshot_modal_error = None;
                        self.snapshot_modal_vm_id = Some(id);
                    }
                    if let Some(id) = action_clone {
                        self.clone_vm(ctx, &id);
                    }
                    if let Some(id) = action_delete {
                        self.delete_vm(ctx, &id);
                    }
                    if let Some(id) = action_toggle_agent {
                        if let Some(vm) = self.store.vms.iter_mut().find(|v| v.id == id) {
                            vm.agent_control_enabled = !vm.agent_control_enabled;
                            let state = if vm.agent_control_enabled { "on" } else { "off" };
                            let name = vm.name.clone();
                            self.persist();
                            self.set_toast(
                                format!("Agent control {} for \"{}\".", state, name),
                                false,
                            );
                        }
                    }

                    self.draw_agents_summary_card(ui, p, true);
                });
            });
    }

    fn draw_agents_summary_card(&mut self, ui: &mut Ui, p: Palette, show_cmd: bool) {
        ui.add_space(18.0);
        ui.label(
            egui::RichText::new("AI AGENTS & MCP ACCESS")
                .size(11.0)
                .strong()
                .color(p.fg_secondary),
        );
        ui.add_space(6.0);

        egui::Frame::NONE
            .fill(p.card_bg)
            .stroke(Stroke::new(1.0_f32, p.border))
            .corner_radius(CornerRadius::same(12))
            .inner_margin(Margin::same(14))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                let detected = self
                    .coding_agents
                    .iter()
                    .filter(|a| a.status != AgentInstallStatus::NotFound)
                    .count();
                let connected = self
                    .coding_agents
                    .iter()
                    .filter(|a| a.status == AgentInstallStatus::Added)
                    .count();
                let controllable = self
                    .store
                    .vms
                    .iter()
                    .filter(|v| v.agent_control_enabled)
                    .count();

                ui.horizontal(|ui| {
                    theme::draw_pane_icon(ui, PaneTint::Purple, "AI", 28.0);
                    ui.add_space(4.0);
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 2.0;
                        ui.label(
                            egui::RichText::new(if self.store.agents_can_manage_vms {
                                "Coding agents on this PC can use your VMs"
                            } else {
                                "Coding agent VM access is currently off"
                            })
                            .size(13.5)
                            .strong()
                            .color(p.fg),
                        );
                        let sub = if self.store.vms.is_empty() {
                            format!(
                                "{} coding agents detected ({} added) · MCP stdio & CLI ready",
                                detected, connected
                            )
                        } else {
                            format!(
                                "{} of {} VMs allow agent control · {} coding agents detected ({} added)",
                                controllable,
                                self.store.vms.len(),
                                detected,
                                connected
                            )
                        };
                        ui.label(egui::RichText::new(sub).size(12.0).color(p.fg_secondary));
                    });
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui
                            .add(
                                egui::Button::new(
                                    egui::RichText::new("Configure AI Agents…")
                                        .color(Color32::WHITE),
                                )
                                .fill(p.accent),
                            )
                            .clicked()
                        {
                            self.coding_agents = agents::detect_coding_agents(&self.caps.exe_path);
                            self.app_settings_pane = AppSettingsPane::AiAgents;
                            self.show_app_settings = true;
                        }
                    });
                });

                if show_cmd {
                    ui.add_space(10.0);
                    let mcp_cmd = format!("{} mcp", self.caps.exe_path.display());
                    egui::Frame::NONE
                        .fill(p.view_bg)
                        .stroke(Stroke::new(1.0_f32, p.border))
                        .corner_radius(CornerRadius::same(6))
                        .inner_margin(Margin::same(10))
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.label(
                                    egui::RichText::new("MCP Server:")
                                        .size(11.5)
                                        .strong()
                                        .color(p.fg_secondary),
                                );
                                ui.label(
                                    egui::RichText::new(&mcp_cmd)
                                        .monospace()
                                        .size(11.5)
                                        .color(p.fg),
                                );
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        if ui.small_button("Copy").clicked() {
                                            ui.ctx().copy_text(mcp_cmd.clone());
                                            self.set_toast("Copied MCP server command.", false);
                                        }
                                    },
                                );
                            });
                        });
                }
            });
    }

    // ========================================================================
    // VM WINDOW VIEW (Interactive Live Framebuffer + Logs + Exec)
    // ========================================================================
    fn draw_vm_window_view(
        &mut self,
        ctx: &egui::Context,
        ui: &mut Ui,
        p: Palette,
        vm_id: &str,
    ) {
        let Some(vm) = self.store.vms.iter().find(|v| v.id == vm_id).cloned() else {
            self.open_console_vm_id = None;
            return;
        };
        let phase = self.tracker.phase(&vm.id);

        egui::Frame::NONE
            .inner_margin(Margin::same(14))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    if ui.button("← Back").clicked() {
                        self.open_console_vm_id = None;
                    }
                    ui.add_space(6.0);
                    theme::draw_vm_symbol(ui, vm.guest, phase, p.window_bg);
                    ui.vertical(|ui| {
                        ui.label(
                            egui::RichText::new(&vm.name)
                                .size(15.0)
                                .strong()
                                .color(p.fg),
                        );
                        ui.label(
                            egui::RichText::new(vm.summary_detail(phase))
                                .size(11.5)
                                .color(p.fg_secondary),
                        );
                    });

                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.button("Settings…").clicked() {
                            self.vm_settings_target_id = Some(vm.id.clone());
                            self.vm_settings_pane = VmSettingsPane::General;
                        }
                        if ui.button("Take Snapshot…").clicked() {
                            self.snapshot_name_input =
                                format!("Snapshot {}", vm.snapshots.len() + 1);
                            self.snapshot_modal_error = None;
                            self.snapshot_modal_vm_id = Some(vm.id.clone());
                        }
                        if phase.is_active() {
                            if ui.button("Shut Down").clicked() {
                                self.stop_vm(ctx, &vm.id, false);
                            }
                            if ui.button("Suspend").clicked() {
                                self.suspend_vm(ctx, &vm.id);
                            }
                            if phase == VmPhase::Paused {
                                if ui.button("Resume").clicked() {
                                    self.resume_vm(ctx, &vm.id);
                                }
                            } else if ui.button("Pause").clicked() {
                                self.pause_vm(ctx, &vm.id);
                            }
                        } else if ui
                            .add(
                                egui::Button::new(
                                    egui::RichText::new("Start VM").color(Color32::WHITE),
                                )
                                .fill(p.green),
                            )
                            .clicked()
                        {
                            self.start_vm(ctx, &vm.id, false);
                        }
                    });
                });

                ui.add_space(10.0);

                let screen_h = (ui.available_height() - 120.0).max(220.0);
                egui::Frame::NONE
                    .fill(Color32::from_rgba_unmultiplied(0, 0, 0, 210))
                    .stroke(Stroke::new(1.0_f32, p.border))
                    .corner_radius(CornerRadius::same(10))
                    .inner_margin(Margin::same(14))
                    .show(ui, |ui| {
                        ui.set_min_height(screen_h);
                        ui.set_width(ui.available_width());

                        if !phase.is_active() || phase == VmPhase::Paused {
                            ui.vertical_centered(|ui| {
                                ui.add_space(screen_h * 0.28);
                                ui.label(
                                    egui::RichText::new(&vm.name)
                                        .size(34.0)
                                        .color(Color32::WHITE),
                                );
                                ui.add_space(8.0);
                                ui.label(
                                    egui::RichText::new(phase.label().to_uppercase())
                                        .monospace()
                                        .size(14.5)
                                        .color(Color32::from_rgb(190, 190, 198)),
                                );
                                ui.add_space(18.0);
                                ui.horizontal(|ui| {
                                    ui.add_space((ui.available_width() - 250.0).max(0.0) * 0.5);
                                    if phase == VmPhase::Paused {
                                        if ui.button("Resume VM").clicked() {
                                            self.resume_vm(ctx, &vm.id);
                                        }
                                    } else {
                                        if ui
                                            .add(
                                                egui::Button::new(
                                                    egui::RichText::new("Start VM")
                                                        .color(Color32::WHITE),
                                                )
                                                .fill(p.accent),
                                            )
                                            .clicked()
                                        {
                                            self.start_vm(ctx, &vm.id, false);
                                        }
                                        if ui.button("Start Headless (Agent Mode)").clicked() {
                                            self.start_vm(ctx, &vm.id, true);
                                        }
                                    }
                                });
                            });
                        } else {
                            // Non-blocking background framebuffer capture (hash-deduplicated)
                            let meta = self.tracker.meta(&vm.id).cloned();
                            if !self.vm_show_logs_tab
                                && !self.screen_capture_in_flight
                                && self.last_screen_refresh.elapsed() >= Duration::from_millis(650)
                            {
                                self.last_screen_refresh = Instant::now();
                                self.screen_capture_in_flight = true;
                                let caps = self.caps.clone();
                                let cap_id = vm.id.clone();
                                let prev_hash = self.vm_screen_hash;
                                self.spawn_bg(ctx, move |tx| {
                                    let result = backend::capture_vm_screenshot_rgba_if_changed(
                                        &caps, &cap_id, prev_hash,
                                    );
                                    let _ = tx.send(BgEvent::VmScreenCaptured {
                                        vm_id: cap_id,
                                        result,
                                    });
                                });
                            }

                            ui.horizontal(|ui| {
                                if ui
                                    .selectable_label(!self.vm_show_logs_tab, "Live Screen")
                                    .clicked()
                                {
                                    self.vm_show_logs_tab = false;
                                }
                                if ui
                                    .selectable_label(self.vm_show_logs_tab, "Serial & QEMU Log")
                                    .clicked()
                                {
                                    self.vm_show_logs_tab = true;
                                }
                                if let Some(m) = &meta {
                                    ui.add_space(8.0);
                                    ui.label(
                                        egui::RichText::new(format!(
                                            "PID {} · SSH :{} · Click screen to interact",
                                            m.pid, m.ssh_port
                                        ))
                                        .monospace()
                                        .size(11.0)
                                        .color(Color32::from_rgb(170, 180, 192)),
                                    );
                                }
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        if ui.small_button("Save PNG").clicked() {
                                            let out = backend::runtime_dir(&self.caps.data_dir)
                                                .join(format!("{}-shot.png", vm.id));
                                            let caps = self.caps.clone();
                                            let shot_id = vm.id.clone();
                                            self.spawn_bg(ctx, move |tx| {
                                                let result = backend::capture_vm_screenshot(
                                                    &caps, &shot_id, &out,
                                                )
                                                .map(|(w, h)| (w, h, out));
                                                let _ = tx.send(BgEvent::VmScreenshotSaved {
                                                    result,
                                                });
                                            });
                                        }
                                    },
                                );
                            });
                            ui.separator();

                            if !self.vm_show_logs_tab {
                                if let Some(tex) = &self.vm_screen_texture {
                                    let avail_w = ui.available_width();
                                    let avail_h = (screen_h - 48.0).max(160.0);
                                    let aspect = if self.vm_screen_size[1] > 0 {
                                        self.vm_screen_size[0] as f32
                                            / self.vm_screen_size[1] as f32
                                    } else {
                                        16.0 / 9.0
                                    };
                                    let mut draw_w = avail_w;
                                    let mut draw_h = draw_w / aspect;
                                    if draw_h > avail_h {
                                        draw_h = avail_h;
                                        draw_w = draw_h * aspect;
                                    }
                                    let mut clicked_pos: Option<(i64, i64, &'static str)> = None;
                                    ui.vertical_centered(|ui| {
                                        let resp = ui.add(
                                            egui::Image::new((tex.id(), Vec2::new(draw_w, draw_h)))
                                                .sense(egui::Sense::click()),
                                        );
                                        if resp.clicked() || resp.secondary_clicked() {
                                            if let Some(pos) = resp.interact_pointer_pos() {
                                                let rel_x = ((pos.x - resp.rect.left())
                                                    / resp.rect.width().max(1.0))
                                                .clamp(0.0, 1.0);
                                                let rel_y = ((pos.y - resp.rect.top())
                                                    / resp.rect.height().max(1.0))
                                                .clamp(0.0, 1.0);
                                                let px =
                                                    (rel_x * self.vm_screen_size[0] as f32) as i64;
                                                let py =
                                                    (rel_y * self.vm_screen_size[1] as f32) as i64;
                                                let btn = if resp.secondary_clicked() {
                                                    "right"
                                                } else {
                                                    "left"
                                                };
                                                clicked_pos = Some((px, py, btn));
                                            }
                                        }
                                    });
                                    if let Some((px, py, btn)) = clicked_pos {
                                        let caps = self.caps.clone();
                                        let mid = vm.id.clone();
                                        let [sw, sh] = self.vm_screen_size;
                                        self.spawn_bg(ctx, move |tx| {
                                            let result = backend::send_vm_mouse_pixels(
                                                &caps,
                                                &mid,
                                                (px, py),
                                                (sw, sh),
                                                Some(btn),
                                                true,
                                            );
                                            let _ = tx.send(BgEvent::VmMouseSent { result });
                                        });
                                    }
                                } else {
                                    ui.vertical_centered(|ui| {
                                        ui.add_space(screen_h * 0.3);
                                        ui.label(
                                            egui::RichText::new("Connecting to QEMU framebuffer…")
                                                .monospace()
                                                .size(13.0)
                                                .color(Color32::from_rgb(175, 182, 194)),
                                        );
                                    });
                                }
                            } else {
                                egui::ScrollArea::vertical()
                                    .id_salt("vm_console_log_scroll")
                                    .max_height(screen_h - 46.0)
                                    .show(ui, |ui| {
                                        let serial_tail = self.tracker.console_tail(&vm.id);
                                        if !serial_tail.is_empty() {
                                            ui.label(
                                                egui::RichText::new(serial_tail)
                                                    .monospace()
                                                    .size(11.5)
                                                    .color(Color32::from_rgb(220, 232, 240)),
                                            );
                                            ui.separator();
                                        }
                                        let lines = self
                                            .tracker
                                            .logs
                                            .get(&vm.id)
                                            .cloned()
                                            .unwrap_or_default();
                                        for l in lines {
                                            ui.label(
                                                egui::RichText::new(l)
                                                    .monospace()
                                                    .size(11.0)
                                                    .color(Color32::from_rgb(160, 170, 184)),
                                            );
                                        }
                                        if !self.console_cmd_output.is_empty() {
                                            ui.add_space(8.0);
                                            ui.label(
                                                egui::RichText::new(&self.console_cmd_output)
                                                    .monospace()
                                                    .size(11.5)
                                                    .color(p.green),
                                            );
                                        }
                                    });
                            }
                        }
                    });

                ui.add_space(8.0);

                // Interactive Controls: Type Keys (QMP) + Agent Exec (QGA/SSH)
                egui::Frame::NONE
                    .fill(p.card_bg)
                    .stroke(Stroke::new(1.0_f32, p.border))
                    .corner_radius(CornerRadius::same(10))
                    .inner_margin(Margin::same(10))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.label(
                                egui::RichText::new("Type Keys:")
                                    .size(12.0)
                                    .strong()
                                    .color(p.fg_secondary),
                            );
                            let type_resp = ui.add(
                                theme::text_input(&mut self.console_type_input)
                                    .hint_text("Type directly into VM keyboard + Enter")
                                    .desired_width(240.0)
                                    .font(egui::TextStyle::Monospace),
                            );
                            let type_submit = ui.button("Send + Enter").clicked()
                                || (type_resp.lost_focus()
                                    && ui.input(|i| i.key_pressed(egui::Key::Enter)));
                            if type_submit {
                                let txt = std::mem::take(&mut self.console_type_input);
                                let caps = self.caps.clone();
                                let tid = vm.id.clone();
                                self.spawn_bg(ctx, move |tx| {
                                    let result = backend::send_vm_text(&caps, &tid, &txt, true);
                                    let _ = tx.send(BgEvent::VmKeysSent { result });
                                });
                            }
                            ui.separator();
                            ui.label(
                                egui::RichText::new("Exec:")
                                    .size(12.0)
                                    .strong()
                                    .color(p.fg_secondary),
                            );
                            let exec_resp = ui.add(
                                theme::text_input(&mut self.console_cmd_input)
                                    .hint_text("Enter command to run in VM…")
                                    .desired_width((ui.available_width() - 70.0).max(120.0))
                                    .font(egui::TextStyle::Monospace),
                            );
                            let exec_submit = ui.button("Run").clicked()
                                || (exec_resp.lost_focus()
                                    && ui.input(|i| i.key_pressed(egui::Key::Enter)));
                            if exec_submit && !self.console_cmd_input.trim().is_empty() {
                                let cmd = self.console_cmd_input.clone();
                                let caps = self.caps.clone();
                                let vm_clone = vm.clone();
                                self.busy_status = Some("Running command in VM…".to_string());
                                self.spawn_bg(ctx, move |tx| {
                                    let result = backend::exec_in_vm(&caps, &vm_clone, &cmd, 15);
                                    let _ = tx.send(BgEvent::VmExecFinished {
                                        vm_id: vm_clone.id,
                                        cmd,
                                        result,
                                    });
                                });
                            }
                        });
                    });
            });
    }

    // ========================================================================
    // SECTION 2: REMOTE COMPUTERS (Real SSH / Tailscale / Cloudflare Tunnel)
    // ========================================================================
    fn draw_remote_section(&mut self, ctx: &egui::Context, ui: &mut Ui, p: Palette) {
        egui::ScrollArea::vertical()
            .id_salt("remote_computers_scroll")
            .show(ui, |ui| {
                centered_column(ui, 820.0, |ui| {
                    if self.store.remote_computers.is_empty() {
                        self.draw_empty_state(
                            ui,
                            p,
                            EmptyStateSpec {
                                glyph: "R",
                                title: "No Computers",
                                message: "Add a Mac or Linux computer over SSH, Tailscale, or a Cloudflare Tunnel to probe status and run commands directly.",
                                cta: "Add Computer…",
                            },
                            |this| {
                                this.new_computer = NewComputerDraft::default();
                                this.show_add_computer = true;
                            },
                        );
                        return;
                    }

                    let mut remove_idx: Option<usize> = None;
                    let mut connect_idx: Option<usize> = None;
                    let mut disconnect_idx: Option<usize> = None;
                    let mut run_cmd: Option<(RemoteComputer, String)> = None;

                    egui::Frame::NONE
                        .fill(p.card_bg)
                        .stroke(Stroke::new(1.0_f32, p.border))
                        .corner_radius(CornerRadius::same(12))
                        .show(ui, |ui| {
                            for (i, comp) in self.store.remote_computers.iter().enumerate() {
                                if i > 0 {
                                    ui.separator();
                                }
                                egui::Frame::NONE
                                    .inner_margin(Margin::symmetric(14, 12))
                                    .show(ui, |ui| {
                                        ui.horizontal(|ui| {
                                            let (rect, _) = ui.allocate_exact_size(
                                                Vec2::splat(30.0),
                                                egui::Sense::hover(),
                                            );
                                            ui.painter().rect_filled(
                                                rect,
                                                CornerRadius::same(7),
                                                p.capsule_fill,
                                            );
                                            theme::draw_icon_remote(ui.painter(), rect, p.fg);
                                            let dot_c = match comp.state {
                                                RemoteConnectionState::Connected => p.green,
                                                RemoteConnectionState::Connecting => p.orange,
                                                RemoteConnectionState::Disconnected => p.fg_tertiary,
                                            };
                                            let dc = Pos2::new(rect.right() - 2.0, rect.bottom() - 2.0);
                                            ui.painter().circle_filled(dc, 5.5, p.card_bg);
                                            ui.painter().circle_filled(dc, 4.0, dot_c);

                                            ui.vertical(|ui| {
                                                ui.horizontal(|ui| {
                                                    ui.label(
                                                        egui::RichText::new(&comp.name)
                                                            .size(14.0)
                                                            .strong()
                                                            .color(p.fg),
                                                    );
                                                    if let Some(info) = &comp.host_info {
                                                        theme::pill_badge(
                                                            ui,
                                                            info,
                                                            p.green,
                                                            Color32::from_rgba_unmultiplied(
                                                                52, 199, 89, 32,
                                                            ),
                                                        );
                                                    }
                                                });
                                                ui.label(
                                                    egui::RichText::new(format!(
                                                        "{}@{}:{} · {}",
                                                        comp.username,
                                                        comp.address,
                                                        comp.port,
                                                        comp.transport.label()
                                                    ))
                                                    .size(12.0)
                                                    .color(p.fg_secondary),
                                                );
                                            });

                                            ui.with_layout(
                                                egui::Layout::right_to_left(egui::Align::Center),
                                                |ui| {
                                                    if ui.button("Remove").clicked() {
                                                        remove_idx = Some(i);
                                                    }
                                                    match comp.state {
                                                        RemoteConnectionState::Connected => {
                                                            if ui.button("Disconnect").clicked() {
                                                                disconnect_idx = Some(i);
                                                            }
                                                        }
                                                        RemoteConnectionState::Connecting => {
                                                            ui.add_enabled(
                                                                false,
                                                                egui::Button::new("Connecting…"),
                                                            );
                                                        }
                                                        RemoteConnectionState::Disconnected => {
                                                            if ui.button("Connect").clicked() {
                                                                connect_idx = Some(i);
                                                            }
                                                        }
                                                    }
                                                },
                                            );
                                        });

                                        // Real SSH command runner when connected
                                        if comp.state == RemoteConnectionState::Connected {
                                            ui.add_space(8.0);
                                            let cmd_buf = self
                                                .remote_cmd_inputs
                                                .entry(comp.id.clone())
                                                .or_default();
                                            ui.horizontal(|ui| {
                                                let resp = ui.add(
                                                    theme::text_input(cmd_buf)
                                                        .hint_text("SSH command to run…")
                                                        .desired_width(
                                                            (ui.available_width() - 68.0)
                                                                .max(160.0),
                                                        )
                                                        .font(egui::TextStyle::Monospace),
                                                );
                                                let submit = ui.button("Run").clicked()
                                                    || (resp.lost_focus()
                                                        && ui.input(|k| {
                                                            k.key_pressed(egui::Key::Enter)
                                                        }));
                                                if submit && !cmd_buf.trim().is_empty() {
                                                    run_cmd =
                                                        Some((comp.clone(), cmd_buf.clone()));
                                                }
                                            });
                                            if let Some(out) = self.remote_cmd_outputs.get(&comp.id)
                                            {
                                                ui.add_space(6.0);
                                                egui::Frame::NONE
                                                    .fill(p.view_bg)
                                                    .corner_radius(CornerRadius::same(6))
                                                    .inner_margin(Margin::same(8))
                                                    .show(ui, |ui| {
                                                        ui.set_width(ui.available_width());
                                                        ui.label(
                                                            egui::RichText::new(out)
                                                                .monospace()
                                                                .size(11.0)
                                                                .color(p.fg_secondary),
                                                        );
                                                    });
                                            }
                                        }
                                    });
                            }
                        });

                    if let Some(i) = connect_idx {
                        if let Some(c) = self.store.remote_computers.get_mut(i) {
                            c.state = RemoteConnectionState::Connecting;
                            let comp = c.clone();
                            let caps = self.caps.clone();
                            self.spawn_bg(ctx, move |tx| {
                                let result = backend::connect_remote_computer(&caps, &comp);
                                let _ = tx.send(BgEvent::RemoteConnectDone {
                                    comp_id: comp.id,
                                    result,
                                });
                            });
                        }
                    }
                    if let Some(i) = disconnect_idx {
                        if let Some(c) = self.store.remote_computers.get_mut(i) {
                            c.state = RemoteConnectionState::Disconnected;
                            c.host_info = None;
                            self.remote_cmd_outputs.remove(&c.id);
                        }
                    }
                    if let Some((comp, cmd)) = run_cmd {
                        self.busy_status = Some(format!("Running SSH command on {}…", comp.name));
                        let caps = self.caps.clone();
                        self.spawn_bg(ctx, move |tx| {
                            let result = backend::exec_remote_computer(&caps, &comp, &cmd, 30);
                            let _ = tx.send(BgEvent::RemoteExecDone {
                                comp_id: comp.id,
                                cmd,
                                result,
                            });
                        });
                    }
                    if let Some(i) = remove_idx {
                        let removed = self.store.remote_computers.remove(i);
                        self.remote_cmd_inputs.remove(&removed.id);
                        self.remote_cmd_outputs.remove(&removed.id);
                        self.persist();
                    }
                });
            });
    }

    // ========================================================================
    // SECTION 3: CONTAINERS
    // ========================================================================
    fn draw_containers_section(&mut self, ctx: &egui::Context, ui: &mut Ui, p: Palette) {
        if self.last_containers_refresh.elapsed() >= Duration::from_secs(5) {
            self.refresh_containers(ctx);
        }

        if !self.store.containers.enabled {
            self.draw_empty_state(
                ui,
                p,
                EmptyStateSpec {
                    glyph: "C",
                    title: "Containers are off",
                    message: "Turn them on to run Linux containers with docker or podman and see them here.",
                    cta: "Turn On Containers",
                },
                |this| {
                    this.store.containers.enabled = true;
                    this.persist();
                },
            );
            return;
        }

        let avail_h = ui.available_height();
        let sidebar_w = if self.containers_sidebar_open {
            (ui.available_width() * 0.36).clamp(320.0, 440.0)
        } else {
            0.0
        };
        let main_w = (ui.available_width() - sidebar_w).max(320.0);

        // Always-on real-time background log polling for the selected running container
        let selected_container_live = self
            .selected_container_id
            .as_deref()
            .and_then(|id| self.containers.iter().find(|c| c.id == id))
            .map(|c| c.running && !c.paused)
            .unwrap_or(false);
        if self.containers_sidebar_open
            && selected_container_live
            && !self.container_logs_in_flight
            && self.last_container_logs_refresh.elapsed() >= Duration::from_millis(1200)
        {
            if let Some(sel_id) = self.selected_container_id.clone() {
                self.fetch_container_logs(ctx, sel_id);
            }
        }

        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = 0.0;
            ui.allocate_ui_with_layout(
                Vec2::new(main_w, avail_h),
                egui::Layout::top_down(egui::Align::Min),
                |ui| {
                    egui::Frame::NONE
                        .inner_margin(Margin::same(16))
                        .show(ui, |ui| {
                            ui.spacing_mut().item_spacing = Vec2::new(8.0, 8.0);
                            ui.set_width((main_w - 32.0).max(260.0));
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 8.0;
                                let active_engine = backend::container_engine_bin_for(
                                    &self.caps,
                                    self.store.containers.engine,
                                )
                                .map(|(n, _)| n);

                                let mut switch_engine: Option<ContainerEnginePreference> = None;
                                ui.label(
                                    egui::RichText::new("Engine:")
                                        .size(12.5)
                                        .color(p.fg_secondary),
                                );
                                if self.caps.docker_path.is_some() {
                                    let is_docker = active_engine == Some("docker");
                                    if ui
                                        .selectable_label(is_docker, "Docker")
                                        .clicked()
                                        && !is_docker
                                    {
                                        switch_engine = Some(ContainerEnginePreference::Docker);
                                    }
                                }
                                if self.caps.podman_path.is_some() {
                                    let is_podman = active_engine == Some("podman");
                                    if ui
                                        .selectable_label(is_podman, "Podman")
                                        .clicked()
                                        && !is_podman
                                    {
                                        switch_engine = Some(ContainerEnginePreference::Podman);
                                    }
                                }
                                if active_engine.is_none() {
                                    ui.label(
                                        egui::RichText::new("No docker/podman found")
                                            .size(12.5)
                                            .color(p.orange),
                                    );
                                } else {
                                    ui.label(
                                        egui::RichText::new(format!(
                                            "· Limit: {} CPU, {} GB RAM",
                                            self.store.containers.cpu_limit,
                                            self.store.containers.memory_limit_gb
                                        ))
                                        .size(12.0)
                                        .color(p.fg_secondary),
                                    );
                                }

                                if let Some(new_pref) = switch_engine {
                                    self.store.containers.engine = new_pref;
                                    self.persist();
                                    self.containers.clear();
                                    self.selected_container_id = None;
                                    self.container_logs_text.clear();
                                    self.container_log_lines.clear();
                                    self.containers_error = None;
                                    self.containers_refresh_in_flight = false;
                                    self.refresh_containers(ctx);
                                }

                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        ui.spacing_mut().item_spacing.x = 8.0;
                                        if ui
                                            .add(
                                                egui::Button::new(
                                                    egui::RichText::new("+ New Container")
                                                        .color(Color32::WHITE),
                                                )
                                                .fill(p.accent)
                                                .min_size(Vec2::new(118.0, 30.0)),
                                            )
                                            .clicked()
                                        {
                                            self.show_container_gallery = true;
                                        }
                                        if ui
                                            .add(
                                                egui::Button::new("Refresh")
                                                    .min_size(Vec2::new(76.0, 30.0)),
                                            )
                                            .clicked()
                                        {
                                            self.refresh_containers(ctx);
                                        }
                                    },
                                );
                            });
                            ui.add_space(12.0);

                            if let Some(err) = &self.containers_error {
                                egui::Frame::NONE
                                    .fill(p.card_bg)
                                    .stroke(Stroke::new(1.0_f32, p.border))
                                    .corner_radius(CornerRadius::same(10))
                                    .inner_margin(Margin::same(12))
                                    .show(ui, |ui| {
                                        ui.label(
                                            egui::RichText::new(err)
                                                .size(12.5)
                                                .color(p.orange),
                                        );
                                    });
                                return;
                            }

                            if self.containers.is_empty() {
                                self.draw_empty_state(
                                    ui,
                                    p,
                                    EmptyStateSpec {
                                        glyph: "C",
                                        title: "No containers yet",
                                        message: "Create one from the gallery or pull any custom image, or run one with docker/podman.",
                                        cta: "Open Gallery…",
                                    },
                                    |this| this.show_container_gallery = true,
                                );
                                return;
                            }

                            let mut act: Option<(&'static str, String)> = None;
                            let mut load_logs_for: Option<String> = None;
                            let running_list: Vec<ContainerItem> =
                                self.containers.iter().filter(|c| c.running).cloned().collect();
                            let stopped_list: Vec<ContainerItem> = self
                                .containers
                                .iter()
                                .filter(|c| !c.running)
                                .cloned()
                                .collect();

                            egui::ScrollArea::vertical()
                                .id_salt("containers_list_scroll")
                                .auto_shrink([false, false])
                                .show(ui, |ui| {
                                    for (heading, items) in
                                        [("Running", running_list), ("Stopped", stopped_list)]
                                    {
                                        if items.is_empty() {
                                            continue;
                                        }
                                        ui.label(
                                            egui::RichText::new(heading)
                                                .size(12.0)
                                                .strong()
                                                .color(p.fg_secondary),
                                        );
                                        ui.add_space(6.0);
                                        for c in items {
                                            let selected = self.selected_container_id.as_deref()
                                                == Some(c.id.as_str());
                                            let fill = if selected { p.card_hover } else { p.card_bg };
                                            let dot_color = if c.paused {
                                                p.orange
                                            } else if c.running {
                                                p.green
                                            } else {
                                                p.fg_tertiary
                                            };

                                            ui.push_id(&c.id, |ui| {
                                                egui::Frame::NONE
                                                    .fill(fill)
                                                    .stroke(Stroke::new(
                                                        1.0_f32,
                                                        if selected { p.accent } else { p.border },
                                                    ))
                                                    .corner_radius(CornerRadius::same(10))
                                                    .inner_margin(Margin::symmetric(14, 12))
                                                    .show(ui, |ui| {
                                                        ui.set_width(ui.available_width());
                                                        ui.horizontal(|ui| {
                                                            ui.spacing_mut().item_spacing.x = 10.0;

                                                            // Clickable left info area (does NOT intercept button clicks)
                                                            let info_resp = ui
                                                                .horizontal(|ui| {
                                                                    ui.spacing_mut().item_spacing.x = 10.0;
                                                                    let (dr, _) = ui.allocate_exact_size(
                                                                        Vec2::splat(12.0),
                                                                        egui::Sense::hover(),
                                                                    );
                                                                    ui.painter().circle_filled(
                                                                        dr.center(),
                                                                        4.5,
                                                                        dot_color,
                                                                    );
                                                                    ui.vertical(|ui| {
                                                                        ui.spacing_mut().item_spacing.y = 3.0;
                                                                        ui.horizontal(|ui| {
                                                                            ui.spacing_mut().item_spacing.x = 6.0;
                                                                            ui.label(
                                                                                egui::RichText::new(&c.name)
                                                                                    .size(14.0)
                                                                                    .strong()
                                                                                    .color(p.fg),
                                                                            );
                                                                            if c.paused {
                                                                                theme::pill_badge(
                                                                                    ui,
                                                                                    "Paused",
                                                                                    p.orange,
                                                                                    Color32::from_rgba_unmultiplied(
                                                                                        255, 149, 0, 36,
                                                                                    ),
                                                                                );
                                                                            }
                                                                            if let Some(proj) = &c.project {
                                                                                theme::pill_badge(
                                                                                    ui,
                                                                                    proj,
                                                                                    p.fg_secondary,
                                                                                    p.capsule_fill,
                                                                                );
                                                                            }
                                                                        });
                                                                        ui.label(
                                                                            egui::RichText::new(format!(
                                                                                "{} · {}",
                                                                                c.image, c.status
                                                                            ))
                                                                            .size(12.0)
                                                                            .color(p.fg_secondary),
                                                                        );
                                                                    });
                                                                })
                                                                .response
                                                                .interact(egui::Sense::click());

                                                            if info_resp.clicked() {
                                                                self.selected_container_id =
                                                                    Some(c.id.clone());
                                                                load_logs_for = Some(c.id.clone());
                                                            }

                                                            // Right-aligned full-size action buttons
                                                            ui.with_layout(
                                                                egui::Layout::right_to_left(
                                                                    egui::Align::Center,
                                                                ),
                                                                |ui| {
                                                                    ui.spacing_mut().item_spacing.x = 8.0;
                                                                    let btn_sz = Vec2::new(74.0, 30.0);

                                                                    if ui
                                                                        .add(
                                                                            egui::Button::new(
                                                                                egui::RichText::new(
                                                                                    "Remove",
                                                                                )
                                                                                .color(p.red),
                                                                            )
                                                                            .min_size(btn_sz),
                                                                        )
                                                                        .clicked()
                                                                    {
                                                                        act = Some((
                                                                            "rm",
                                                                            c.id.clone(),
                                                                        ));
                                                                    }

                                                                    if c.running {
                                                                        if ui
                                                                            .add(
                                                                                egui::Button::new(
                                                                                    "Stop",
                                                                                )
                                                                                .min_size(btn_sz),
                                                                            )
                                                                            .clicked()
                                                                        {
                                                                            act = Some((
                                                                                "stop",
                                                                                c.id.clone(),
                                                                            ));
                                                                        }
                                                                        if c.paused {
                                                                            if ui
                                                                                .add(
                                                                                    egui::Button::new(
                                                                                        egui::RichText::new(
                                                                                            "Unpause",
                                                                                        )
                                                                                        .color(Color32::WHITE),
                                                                                    )
                                                                                    .fill(p.orange)
                                                                                    .min_size(btn_sz),
                                                                                )
                                                                                .clicked()
                                                                            {
                                                                                act = Some((
                                                                                    "unpause",
                                                                                    c.id.clone(),
                                                                                ));
                                                                            }
                                                                        } else if ui
                                                                            .add(
                                                                                egui::Button::new(
                                                                                    "Pause",
                                                                                )
                                                                                .min_size(btn_sz),
                                                                            )
                                                                            .clicked()
                                                                        {
                                                                            act = Some((
                                                                                "pause",
                                                                                c.id.clone(),
                                                                            ));
                                                                        }
                                                                    } else if ui
                                                                        .add(
                                                                            egui::Button::new(
                                                                                egui::RichText::new(
                                                                                    "Start",
                                                                                )
                                                                                .color(Color32::WHITE),
                                                                            )
                                                                            .fill(p.accent)
                                                                            .min_size(btn_sz),
                                                                        )
                                                                        .clicked()
                                                                    {
                                                                        act = Some((
                                                                            "start",
                                                                            c.id.clone(),
                                                                        ));
                                                                    }
                                                                },
                                                            );
                                                        });
                                                    });
                                            });
                                            ui.add_space(8.0);
                                        }
                                        ui.add_space(10.0);
                                    }
                                });

                            if let Some(cid) = load_logs_for {
                                self.fetch_container_logs(ctx, cid);
                            }
                            if let Some((op, id)) = act {
                                self.busy_status = Some(format!("Running container {}…", op));
                                let caps = self.caps.clone();
                                let pref = self.store.containers.engine;
                                self.spawn_bg(ctx, move |tx| {
                                    let result = backend::container_action(&caps, pref, op, &id);
                                    let _ = tx.send(BgEvent::ContainerActionDone {
                                        op: op.to_string(),
                                        result,
                                    });
                                });
                            }
                        });
                },
            );

            if self.containers_sidebar_open {
                let mut reload_logs_for: Option<String> = None;
                let mut copy_logs = false;
                ui.allocate_ui_with_layout(
                    Vec2::new(sidebar_w, avail_h),
                    egui::Layout::top_down(egui::Align::Min),
                    |ui| {
                        egui::Frame::NONE
                            .fill(p.sidebar_bg)
                            .stroke(Stroke::new(1.0_f32, p.separator))
                            .inner_margin(Margin::same(16))
                            .show(ui, |ui| {
                                ui.spacing_mut().item_spacing = Vec2::new(8.0, 8.0);
                                let inner_w = (sidebar_w - 32.0).max(220.0);
                                ui.set_width(inner_w);
                                ui.set_min_height((avail_h - 32.0).max(160.0));
                                if let Some(sel_id) = self.selected_container_id.clone() {
                                    if let Some(c) =
                                        self.containers.iter().find(|x| x.id == sel_id).cloned()
                                    {
                                        let (st_label, st_color) = if c.paused {
                                            ("Paused", p.orange)
                                        } else if c.running {
                                            ("Running", p.green)
                                        } else {
                                            ("Stopped", p.fg_tertiary)
                                        };

                                        // Container metadata header card
                                        egui::Frame::NONE
                                            .fill(p.card_bg)
                                            .stroke(Stroke::new(1.0_f32, p.border))
                                            .corner_radius(CornerRadius::same(10))
                                            .inner_margin(Margin::same(12))
                                            .show(ui, |ui| {
                                                ui.set_width(ui.available_width());
                                                ui.horizontal(|ui| {
                                                    let (dr, _) = ui.allocate_exact_size(
                                                        Vec2::splat(10.0),
                                                        egui::Sense::hover(),
                                                    );
                                                    ui.painter().circle_filled(
                                                        dr.center(),
                                                        4.2,
                                                        st_color,
                                                    );
                                                    ui.label(
                                                        egui::RichText::new(&c.name)
                                                            .size(15.0)
                                                            .strong()
                                                            .color(p.fg),
                                                    );
                                                    ui.with_layout(
                                                        egui::Layout::right_to_left(
                                                            egui::Align::Center,
                                                        ),
                                                        |ui| {
                                                            theme::pill_badge(
                                                                ui,
                                                                st_label,
                                                                st_color,
                                                                Color32::from_rgba_unmultiplied(
                                                                    st_color.r(),
                                                                    st_color.g(),
                                                                    st_color.b(),
                                                                    32,
                                                                ),
                                                            );
                                                            theme::pill_badge(
                                                                ui,
                                                                &c.engine,
                                                                p.fg_secondary,
                                                                p.capsule_fill,
                                                            );
                                                        },
                                                    );
                                                });
                                                ui.add_space(4.0);
                                                ui.label(
                                                    egui::RichText::new(&c.image)
                                                        .monospace()
                                                        .size(11.5)
                                                        .color(p.fg_secondary),
                                                );
                                                if !c.ports.is_empty() {
                                                    ui.label(
                                                        egui::RichText::new(format!(
                                                            "Ports: {}",
                                                            c.ports
                                                        ))
                                                        .size(11.5)
                                                        .color(p.fg_secondary),
                                                    );
                                                }
                                            });

                                        ui.add_space(4.0);

                                        // Live Logs toolbar
                                        ui.horizontal(|ui| {
                                            ui.spacing_mut().item_spacing.x = 6.0;
                                            let (lr, _) = ui.allocate_exact_size(
                                                Vec2::splat(8.0),
                                                egui::Sense::hover(),
                                            );
                                            ui.painter().circle_filled(
                                                lr.center(),
                                                3.5,
                                                if c.running { p.green } else { p.fg_tertiary },
                                            );
                                            ui.label(
                                                egui::RichText::new("LIVE LOGS")
                                                    .size(11.5)
                                                    .strong()
                                                    .color(p.fg_secondary),
                                            );

                                            ui.with_layout(
                                                egui::Layout::right_to_left(egui::Align::Center),
                                                |ui| {
                                                    ui.spacing_mut().item_spacing.x = 6.0;
                                                    if ui
                                                        .add(
                                                            egui::Button::new("Reload")
                                                                .min_size(Vec2::new(62.0, 26.0)),
                                                        )
                                                        .clicked()
                                                    {
                                                        reload_logs_for = Some(c.id.clone());
                                                    }
                                                    if ui
                                                        .add(
                                                            egui::Button::new("Copy")
                                                                .min_size(Vec2::new(54.0, 26.0)),
                                                        )
                                                        .clicked()
                                                    {
                                                        copy_logs = true;
                                                    }
                                                },
                                            );
                                        });

                                        // Terminal-style color-coded live log viewer
                                        egui::Frame::NONE
                                            .fill(p.view_bg)
                                            .stroke(Stroke::new(1.0_f32, p.border))
                                            .corner_radius(CornerRadius::same(10))
                                            .inner_margin(Margin::same(10))
                                            .show(ui, |ui| {
                                                ui.set_width(ui.available_width());
                                                ui.set_min_height(
                                                    (ui.available_height() - 4.0).max(160.0),
                                                );
                                                egui::ScrollArea::vertical()
                                                    .id_salt("containers_log_scroll")
                                                    .stick_to_bottom(true)
                                                    .auto_shrink([false, false])
                                                    .show_rows(
                                                        ui,
                                                        16.0,
                                                        self.container_log_lines.len().max(1),
                                                        |ui, row_range| {
                                                            ui.spacing_mut().item_spacing.y = 2.0;
                                                            if self.container_log_lines.is_empty() {
                                                                ui.label(
                                                                    egui::RichText::new(
                                                                        "No log output yet.",
                                                                    )
                                                                    .monospace()
                                                                    .size(11.5)
                                                                    .color(p.fg_tertiary),
                                                                );
                                                            } else {
                                                                for idx in row_range {
                                                                    if let Some((level, line)) =
                                                                        self.container_log_lines
                                                                            .get(idx)
                                                                    {
                                                                        let col = match level {
                                                                            ContainerLogLevel::Error => {
                                                                                p.red
                                                                            }
                                                                            ContainerLogLevel::Warn => {
                                                                                p.orange
                                                                            }
                                                                            ContainerLogLevel::Normal => {
                                                                                p.fg
                                                                            }
                                                                        };
                                                                        ui.label(
                                                                            egui::RichText::new(line)
                                                                                .monospace()
                                                                                .size(11.5)
                                                                                .color(col),
                                                                        );
                                                                    }
                                                                }
                                                            }
                                                        },
                                                    );
                                            });
                                    }
                                } else {
                                    ui.vertical_centered(|ui| {
                                        ui.add_space(80.0);
                                        ui.label(
                                            egui::RichText::new("No Container Selected")
                                                .size(14.5)
                                                .strong()
                                                .color(p.fg_secondary),
                                        );
                                        ui.label(
                                            egui::RichText::new(
                                                "Click a container on the left to inspect its live logs.",
                                            )
                                            .size(12.0)
                                            .color(p.fg_tertiary),
                                        );
                                    });
                                }
                            });
                    },
                );
                if copy_logs {
                    ctx.copy_text(self.container_logs_text.clone());
                    self.set_toast("Copied container logs.", false);
                }
                if let Some(cid) = reload_logs_for {
                    self.container_logs_in_flight = false;
                    self.fetch_container_logs(ctx, cid);
                }
            }
        });
    }

    // ========================================================================
    // SECTION 4: HUB
    // ========================================================================
    fn draw_hub_section(&mut self, ctx: &egui::Context, ui: &mut Ui, p: Palette) {
        if self.store.scripts.is_empty() {
            self.draw_empty_state(
                ui,
                p,
                EmptyStateSpec {
                    glyph: ">_",
                    title: "No Scripts",
                    message: "Create a Shell or PowerShell script that runs on this PC or inside any virtual machine.",
                    cta: "New Script",
                },
                |this| this.create_default_script(),
            );
            return;
        }

        let avail = ui.available_size();
        let left_w = if self.hub_sidebar_open {
            (avail.x * 0.39).clamp(320.0, 410.0)
        } else {
            avail.x
        };
        let right_w = (avail.x - left_w).max(0.0);

        let mut run_script_idx: Option<usize> = None;
        let mut duplicate_script_idx: Option<usize> = None;
        let mut delete_script_idx: Option<usize> = None;
        let mut create_new_script = false;

        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = 0.0;

            // LEFT PANE
            ui.allocate_ui_with_layout(
                Vec2::new(left_w, avail.y),
                egui::Layout::top_down(egui::Align::Min),
                |ui| {
                    let inner_w = if self.hub_sidebar_open {
                        (left_w - 28.0).max(240.0)
                    } else {
                        (left_w - 32.0).clamp(240.0, 820.0)
                    };
                    let side_pad = if self.hub_sidebar_open {
                        14.0
                    } else {
                        ((left_w - inner_w) * 0.5).max(16.0)
                    };

                    ui.add_space(12.0);
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 0.0;
                        ui.add_space(side_pad);
                        ui.allocate_ui_with_layout(
                            Vec2::new(inner_w, (avail.y - 28.0).max(120.0)),
                            egui::Layout::top_down(egui::Align::Min),
                            |ui| {
                                ui.set_width(inner_w);
                                ui.horizontal(|ui| {
                                    ui.label(
                                        egui::RichText::new("SCRIPTS")
                                            .size(11.0)
                                            .strong()
                                            .color(p.fg_secondary),
                                    );
                                    ui.with_layout(
                                        egui::Layout::right_to_left(egui::Align::Center),
                                        |ui| {
                                            if ui.small_button("+ New").clicked() {
                                                create_new_script = true;
                                            }
                                        },
                                    );
                                });
                                ui.add_space(8.0);

                                egui::ScrollArea::vertical()
                                    .id_salt("hub_scripts_scroll")
                                    .auto_shrink([false, false])
                                    .show(ui, |ui| {
                                        egui::Frame::NONE
                                            .fill(p.card_bg)
                                            .stroke(Stroke::new(1.0_f32, p.border))
                                            .corner_radius(CornerRadius::same(12))
                                            .show(ui, |ui| {
                                                ui.set_width(inner_w);
                                                let total = self.store.scripts.len();
                                                for idx in 0..total {
                                                    let sc = &self.store.scripts[idx];
                                                    if idx > 0 {
                                                        let (sr, _) = ui.allocate_exact_size(
                                                            Vec2::new(ui.available_width(), 1.0),
                                                            egui::Sense::hover(),
                                                        );
                                                        ui.painter().line_segment(
                                                            [
                                                                Pos2::new(
                                                                    sr.left() + 12.0,
                                                                    sr.center().y,
                                                                ),
                                                                Pos2::new(
                                                                    sr.right() - 12.0,
                                                                    sr.center().y,
                                                                ),
                                                            ],
                                                            Stroke::new(1.0_f32, p.separator),
                                                        );
                                                    }

                                                    let selected = self.selected_script_id.as_deref()
                                                        == Some(sc.id.as_str());
                                                    let is_running =
                                                        self.running_script_ids.contains(&sc.id);
                                                    let accent = theme::hub_color_rgb(sc.color);
                                                    let fill = theme::hub_row_fill(sc.color, selected);
                                                    let corners = CornerRadius {
                                                        nw: if idx == 0 { 11 } else { 0 },
                                                        ne: if idx == 0 { 11 } else { 0 },
                                                        sw: if idx + 1 == total { 11 } else { 0 },
                                                        se: if idx + 1 == total { 11 } else { 0 },
                                                    };

                                                    let target_short = if sc.run_on_this_pc {
                                                        "This PC".to_string()
                                                    } else if let Some(tid) = sc.target_vm_ids.first()
                                                    {
                                                        self.store
                                                            .vms
                                                            .iter()
                                                            .find(|v| &v.id == tid)
                                                            .map(|v| v.name.clone())
                                                            .unwrap_or_else(|| "Missing VM".into())
                                                    } else {
                                                        "No target".to_string()
                                                    };

                                                    let last_badge = if is_running {
                                                        Some(("Running…", p.orange))
                                                    } else {
                                                        sc.runs.first().map(|r| {
                                                            if r.status == ScriptRunStatus::Passed {
                                                                ("Passed", p.green)
                                                            } else {
                                                                ("Failed", p.red)
                                                            }
                                                        })
                                                    };

                                                    let sc_id = sc.id.clone();
                                                    let row_frame = ui
                                                        .push_id(&sc_id, |ui| {
                                                            egui::Frame::NONE
                                                                .fill(fill)
                                                                .corner_radius(corners)
                                                                .inner_margin(Margin::symmetric(12, 10))
                                                                .show(ui, |ui| {
                                                                    ui.set_width(ui.available_width());
                                                                    ui.horizontal(|ui| {
                                                                        ui.spacing_mut().item_spacing.x =
                                                                            10.0;

                                                                        let info_resp = ui
                                                                            .horizontal(|ui| {
                                                                                ui.spacing_mut().item_spacing.x = 10.0;
                                                                                let (ir, _) = ui.allocate_exact_size(
                                                                                    Vec2::splat(28.0),
                                                                                    egui::Sense::hover(),
                                                                                );
                                                                                let icon_bg =
                                                                                    Color32::from_rgba_unmultiplied(
                                                                                        accent.r(),
                                                                                        accent.g(),
                                                                                        accent.b(),
                                                                                        215,
                                                                                    );
                                                                                ui.painter().rect_filled(
                                                                                    ir,
                                                                                    CornerRadius::same(7),
                                                                                    icon_bg,
                                                                                );
                                                                                theme::draw_icon_hub(
                                                                                    ui.painter(),
                                                                                    ir,
                                                                                    Color32::WHITE,
                                                                                );

                                                                                ui.vertical(|ui| {
                                                                                    ui.spacing_mut().item_spacing.y =
                                                                                        2.0;
                                                                                    ui.label(
                                                                                        egui::RichText::new(&sc.name)
                                                                                            .size(13.5)
                                                                                            .strong()
                                                                                            .color(p.fg),
                                                                                    );
                                                                                    ui.horizontal(|ui| {
                                                                                        ui.spacing_mut()
                                                                                            .item_spacing
                                                                                            .x = 5.0;
                                                                                        ui.label(
                                                                                            egui::RichText::new(
                                                                                                format!(
                                                                                                    "{} · {}",
                                                                                                    sc.language
                                                                                                        .label(),
                                                                                                    target_short
                                                                                                ),
                                                                                            )
                                                                                            .size(11.5)
                                                                                            .color(p.fg_secondary),
                                                                                        );
                                                                                        if let Some((lbl, col)) =
                                                                                            last_badge
                                                                                        {
                                                                                            ui.label(
                                                                                                egui::RichText::new(
                                                                                                    format!(
                                                                                                        "· {}",
                                                                                                        lbl
                                                                                                    ),
                                                                                                )
                                                                                                .size(11.0)
                                                                                                .color(col),
                                                                                            );
                                                                                        }
                                                                                    });
                                                                                });
                                                                            })
                                                                            .response
                                                                            .interact(egui::Sense::click());

                                                                        if info_resp.clicked()
                                                                            && self.selected_script_id.as_deref()
                                                                                != Some(sc_id.as_str())
                                                                        {
                                                                            self.selected_script_id =
                                                                                Some(sc_id.clone());
                                                                            self.hub_editing = false;
                                                                        }
                                                                        if info_resp.double_clicked() {
                                                                            self.selected_script_id =
                                                                                Some(sc_id.clone());
                                                                            self.hub_sidebar_open = true;
                                                                            self.hub_editing = true;
                                                                        }

                                                                        ui.with_layout(
                                                                            egui::Layout::right_to_left(
                                                                                egui::Align::Center,
                                                                            ),
                                                                            |ui| {
                                                                                ui.spacing_mut()
                                                                                    .item_spacing
                                                                                    .x = 4.0;
                                                                                let popup_id = ui.make_persistent_id((
                                                                                    "hub_row_menu",
                                                                                    &sc_id,
                                                                                ));
                                                                                let menu_btn = ui
                                                                                    .button(
                                                                                        egui::RichText::new(
                                                                                            "•••",
                                                                                        )
                                                                                        .size(12.0),
                                                                                    )
                                                                                    .on_hover_text("More actions");
                                                                                if menu_btn.clicked() {
                                                                                    ui.memory_mut(|m| {
                                                                                        m.toggle_popup(popup_id)
                                                                                    });
                                                                                }
                                                                                egui::popup_below_widget(
                                                                                    ui,
                                                                                    popup_id,
                                                                                    &menu_btn,
                                                                                    egui::PopupCloseBehavior::CloseOnClickOutside,
                                                                                    |ui| {
                                                                                        ui.set_min_width(140.0);
                                                                                        if ui
                                                                                            .add(
                                                                                                egui::Button::new("Run Now")
                                                                                                    .frame(false)
                                                                                                    .min_size(Vec2::new(130.0, 24.0)),
                                                                                            )
                                                                                            .clicked()
                                                                                        {
                                                                                            run_script_idx =
                                                                                                Some(idx);
                                                                                            ui.memory_mut(|m| m.close_popup());
                                                                                        }
                                                                                        if ui
                                                                                            .add(
                                                                                                egui::Button::new(
                                                                                                    "Edit Script",
                                                                                                )
                                                                                                .frame(false)
                                                                                                .min_size(Vec2::new(130.0, 24.0)),
                                                                                            )
                                                                                            .clicked()
                                                                                        {
                                                                                            self.selected_script_id =
                                                                                                Some(sc_id.clone());
                                                                                            self.hub_sidebar_open =
                                                                                                true;
                                                                                            self.hub_editing =
                                                                                                true;
                                                                                            ui.memory_mut(|m| m.close_popup());
                                                                                        }
                                                                                        if ui
                                                                                            .add(
                                                                                                egui::Button::new(
                                                                                                    "Duplicate",
                                                                                                )
                                                                                                .frame(false)
                                                                                                .min_size(Vec2::new(130.0, 24.0)),
                                                                                            )
                                                                                            .clicked()
                                                                                        {
                                                                                            duplicate_script_idx =
                                                                                                Some(idx);
                                                                                            ui.memory_mut(|m| m.close_popup());
                                                                                        }
                                                                                        ui.separator();
                                                                                        if ui
                                                                                            .add(
                                                                                                egui::Button::new(
                                                                                                    egui::RichText::new(
                                                                                                        "Delete",
                                                                                                    )
                                                                                                    .color(p.red),
                                                                                                )
                                                                                                .frame(false)
                                                                                                .min_size(Vec2::new(130.0, 24.0)),
                                                                                            )
                                                                                            .clicked()
                                                                                        {
                                                                                            delete_script_idx =
                                                                                                Some(idx);
                                                                                            ui.memory_mut(|m| m.close_popup());
                                                                                        }
                                                                                    },
                                                                                );
                                                                                if ui
                                                                                    .add_enabled(
                                                                                        !is_running,
                                                                                        egui::Button::new(
                                                                                            "Run",
                                                                                        )
                                                                                        .small(),
                                                                                    )
                                                                                    .clicked()
                                                                                {
                                                                                    run_script_idx =
                                                                                        Some(idx);
                                                                                }
                                                                            },
                                                                        );
                                                                    });
                                                                })
                                                        })
                                                        .inner;

                                                    if selected {
                                                        let r = row_frame.response.rect;
                                                        let bar = egui::Rect::from_min_max(
                                                            Pos2::new(r.left() + 1.0, r.top() + 8.0),
                                                            Pos2::new(
                                                                r.left() + 4.0,
                                                                r.bottom() - 8.0,
                                                            ),
                                                        );
                                                        ui.painter().rect_filled(
                                                            bar,
                                                            CornerRadius::same(2),
                                                            accent,
                                                        );
                                                    }
                                                }
                                            });
                                    });
                            },
                        );
                    });
                },
            );

            // RIGHT PANE: Script Inspector & Editor + Run History
            if self.hub_sidebar_open && right_w > 180.0 {
                ui.allocate_ui_with_layout(
                    Vec2::new(right_w, avail.y),
                    egui::Layout::top_down(egui::Align::Min),
                    |ui| {
                        egui::Frame::NONE
                            .fill(p.sidebar_bg)
                            .stroke(Stroke::new(1.0_f32, p.separator))
                            .inner_margin(Margin::same(18))
                            .show(ui, |ui| {
                                let content_w = (right_w - 36.0).max(240.0);
                                ui.set_width(content_w);
                                ui.set_min_height((avail.y - 36.0).max(200.0));

                                let Some(sidx) = self.selected_script_id.as_deref().and_then(|id| {
                                    self.store.scripts.iter().position(|s| s.id == id)
                                }) else {
                                    ui.vertical_centered(|ui| {
                                        ui.add_space(90.0);
                                        ui.label(
                                            egui::RichText::new("No Script Selected")
                                                .size(15.0)
                                                .strong()
                                                .color(p.fg_secondary),
                                        );
                                        ui.label(
                                            egui::RichText::new(
                                                "Choose a script on the left to inspect, edit, or view its runs.",
                                            )
                                            .size(12.5)
                                            .color(p.fg_tertiary),
                                        );
                                    });
                                    return;
                                };

                                let vms_snapshot: Vec<(String, String)> = self
                                    .store
                                    .vms
                                    .iter()
                                    .map(|v| (v.id.clone(), v.name.clone()))
                                    .collect();
                                let mut changed = false;

                                {
                                    let sc = &self.store.scripts[sidx];
                                    let is_running = self.running_script_ids.contains(&sc.id);
                                    let accent = theme::hub_color_rgb(sc.color);
                                    let target_label = if sc.run_on_this_pc {
                                        "Runs on This PC".to_string()
                                    } else if let Some(tid) = sc.target_vm_ids.first() {
                                        let vn = vms_snapshot
                                            .iter()
                                            .find(|(id, _)| id == tid)
                                            .map(|(_, n)| n.as_str())
                                            .unwrap_or("Missing VM");
                                        if sc.clone_each_run {
                                            format!("Runs on {} (ephemeral clone)", vn)
                                        } else {
                                            format!("Runs on {}", vn)
                                        }
                                    } else {
                                        "Target not selected".to_string()
                                    };

                                    ui.horizontal(|ui| {
                                        ui.spacing_mut().item_spacing.x = 12.0;
                                        let (ir, _) = ui.allocate_exact_size(
                                            Vec2::splat(36.0),
                                            egui::Sense::hover(),
                                        );
                                        ui.painter().rect_filled(
                                            ir,
                                            CornerRadius::same(9),
                                            Color32::from_rgba_unmultiplied(
                                                accent.r(),
                                                accent.g(),
                                                accent.b(),
                                                220,
                                            ),
                                        );
                                        theme::draw_icon_hub(ui.painter(), ir, Color32::WHITE);

                                        ui.vertical(|ui| {
                                            ui.spacing_mut().item_spacing.y = 2.0;
                                            ui.label(
                                                egui::RichText::new(&sc.name)
                                                    .size(16.0)
                                                    .strong()
                                                    .color(p.fg),
                                            );
                                            ui.label(
                                                egui::RichText::new(format!(
                                                    "{} · {} · {}s timeout",
                                                    sc.language.label(),
                                                    target_label,
                                                    sc.timeout_seconds
                                                ))
                                                .size(12.0)
                                                .color(p.fg_secondary),
                                            );
                                        });

                                        ui.with_layout(
                                            egui::Layout::right_to_left(egui::Align::Center),
                                            |ui| {
                                                ui.spacing_mut().item_spacing.x = 6.0;
                                                if ui
                                                    .add_enabled(
                                                        !is_running,
                                                        egui::Button::new(
                                                            egui::RichText::new(if is_running {
                                                                "Running…"
                                                            } else {
                                                                "Run Now"
                                                            })
                                                            .color(Color32::WHITE),
                                                        )
                                                        .fill(p.accent),
                                                    )
                                                    .clicked()
                                                {
                                                    run_script_idx = Some(sidx);
                                                }
                                                let edit_lbl = if self.hub_editing {
                                                    "Done"
                                                } else {
                                                    "Edit"
                                                };
                                                if ui.button(edit_lbl).clicked() {
                                                    self.hub_editing = !self.hub_editing;
                                                }
                                            },
                                        );
                                    });
                                }

                                ui.add_space(12.0);
                                ui.separator();
                                ui.add_space(12.0);

                                egui::ScrollArea::vertical()
                                    .id_salt("hub_inspector_scroll")
                                    .auto_shrink([false, false])
                                    .show(ui, |ui| {
                                        ui.set_width((content_w - 8.0).max(220.0));

                                        if self.hub_editing {
                                            let sc = &mut self.store.scripts[sidx];
                                            egui::Frame::NONE
                                                .fill(p.card_bg)
                                                .stroke(Stroke::new(1.0_f32, p.border))
                                                .corner_radius(CornerRadius::same(10))
                                                .inner_margin(Margin::same(14))
                                                .show(ui, |ui| {
                                                    ui.set_width(ui.available_width());
                                                    ui.horizontal(|ui| {
                                                        ui.label("Name");
                                                        ui.with_layout(
                                                            egui::Layout::right_to_left(
                                                                egui::Align::Center,
                                                            ),
                                                            |ui| {
                                                                if ui
                                                                    .add(
                                                                        theme::text_input(
                                                                            &mut sc.name,
                                                                        )
                                                                        .desired_width(320.0),
                                                                    )
                                                                    .changed()
                                                                {
                                                                    changed = true;
                                                                }
                                                            },
                                                        );
                                                    });
                                                    ui.separator();
                                                    ui.horizontal(|ui| {
                                                        ui.label("Language");
                                                        ui.with_layout(
                                                            egui::Layout::right_to_left(
                                                                egui::Align::Center,
                                                            ),
                                                            |ui| {
                                                                if ui
                                                                    .selectable_label(
                                                                        sc.language
                                                                            == ScriptLanguage::PowerShell,
                                                                        "PowerShell",
                                                                    )
                                                                    .clicked()
                                                                {
                                                                    sc.language =
                                                                        ScriptLanguage::PowerShell;
                                                                    changed = true;
                                                                }
                                                                if ui
                                                                    .selectable_label(
                                                                        sc.language
                                                                            == ScriptLanguage::Shell,
                                                                        "Shell (bash)",
                                                                    )
                                                                    .clicked()
                                                                {
                                                                    sc.language =
                                                                        ScriptLanguage::Shell;
                                                                    changed = true;
                                                                }
                                                            },
                                                        );
                                                    });
                                                    ui.separator();
                                                    ui.horizontal(|ui| {
                                                        ui.label("Color");
                                                        ui.with_layout(
                                                            egui::Layout::right_to_left(
                                                                egui::Align::Center,
                                                            ),
                                                            |ui| {
                                                                ui.spacing_mut().item_spacing.x =
                                                                    3.0;
                                                                for &c in
                                                                    HubColor::all().iter().rev()
                                                                {
                                                                    let (rect, resp) =
                                                                        ui.allocate_exact_size(
                                                                            Vec2::splat(18.0),
                                                                            egui::Sense::click(),
                                                                        );
                                                                    let col =
                                                                        theme::hub_color_rgb(c);
                                                                    ui.painter().circle_filled(
                                                                        rect.center(),
                                                                        6.5,
                                                                        col,
                                                                    );
                                                                    if sc.color == c {
                                                                        ui.painter().circle_stroke(
                                                                            rect.center(),
                                                                            8.5,
                                                                            Stroke::new(
                                                                                1.5_f32, p.fg,
                                                                            ),
                                                                        );
                                                                    }
                                                                    if resp
                                                                        .on_hover_text(c.name())
                                                                        .clicked()
                                                                    {
                                                                        sc.color = c;
                                                                        changed = true;
                                                                    }
                                                                }
                                                            },
                                                        );
                                                    });
                                                    ui.separator();
                                                    ui.horizontal(|ui| {
                                                        ui.label("Timeout (seconds)");
                                                        ui.with_layout(
                                                            egui::Layout::right_to_left(
                                                                egui::Align::Center,
                                                            ),
                                                            |ui| {
                                                                changed |= ui
                                                                    .add(
                                                                        egui::DragValue::new(
                                                                            &mut sc.timeout_seconds,
                                                                        )
                                                                        .range(5..=600)
                                                                        .speed(5),
                                                                    )
                                                                    .changed();
                                                            },
                                                        );
                                                    });
                                                    ui.separator();
                                                    ui.horizontal(|ui| {
                                                        ui.label("Runs On");
                                                        ui.with_layout(
                                                            egui::Layout::right_to_left(
                                                                egui::Align::Center,
                                                            ),
                                                            |ui| {
                                                                if !sc.run_on_this_pc {
                                                                    let cur_id = sc
                                                                        .target_vm_ids
                                                                        .first()
                                                                        .cloned()
                                                                        .unwrap_or_default();
                                                                    let cur_label = vms_snapshot
                                                                        .iter()
                                                                        .find(|(id, _)| {
                                                                            id == &cur_id
                                                                        })
                                                                        .map(|(_, n)| n.as_str())
                                                                        .unwrap_or("Select VM…");
                                                                    egui::ComboBox::from_id_salt(
                                                                        "hub_target_vm",
                                                                    )
                                                                    .selected_text(cur_label)
                                                                    .show_ui(ui, |ui| {
                                                                        for (vid, vname) in
                                                                            &vms_snapshot
                                                                        {
                                                                            if ui
                                                                                .selectable_label(
                                                                                    cur_id == *vid,
                                                                                    vname,
                                                                                )
                                                                                .clicked()
                                                                            {
                                                                                sc.target_vm_ids =
                                                                                    vec![
                                                                                        vid.clone()
                                                                                    ];
                                                                                changed = true;
                                                                            }
                                                                        }
                                                                    });
                                                                }
                                                                if ui
                                                                    .checkbox(
                                                                        &mut sc.run_on_this_pc,
                                                                        "This PC",
                                                                    )
                                                                    .changed()
                                                                {
                                                                    changed = true;
                                                                }
                                                            },
                                                        );
                                                    });
                                                    if !sc.run_on_this_pc
                                                        && ui
                                                            .checkbox(
                                                                &mut sc.clone_each_run,
                                                                "Clone a new VM each run (deleted after run)",
                                                            )
                                                            .changed()
                                                    {
                                                        changed = true;
                                                    }
                                                });

                                            ui.add_space(12.0);
                                            ui.label(
                                                egui::RichText::new("SCRIPT")
                                                    .size(11.0)
                                                    .strong()
                                                    .color(p.fg_secondary),
                                            );
                                            ui.add_space(6.0);
                                            egui::Frame::NONE
                                                .fill(p.view_bg)
                                                .stroke(Stroke::new(1.0_f32, p.border))
                                                .corner_radius(CornerRadius::same(10))
                                                .inner_margin(Margin::same(10))
                                                .show(ui, |ui| {
                                                    ui.set_width(ui.available_width());
                                                    if ui
                                                        .add(
                                                            egui::TextEdit::multiline(&mut sc.body)
                                                                .frame(false)
                                                                .font(egui::TextStyle::Monospace)
                                                                .desired_rows(11)
                                                                .desired_width(f32::INFINITY),
                                                        )
                                                        .changed()
                                                    {
                                                        changed = true;
                                                    }
                                                });

                                            ui.add_space(12.0);
                                            ui.horizontal(|ui| {
                                                if ui.button("Duplicate").clicked() {
                                                    duplicate_script_idx = Some(sidx);
                                                }
                                                ui.with_layout(
                                                    egui::Layout::right_to_left(
                                                        egui::Align::Center,
                                                    ),
                                                    |ui| {
                                                        if ui
                                                            .button(
                                                                egui::RichText::new(
                                                                    "Delete Script",
                                                                )
                                                                .color(p.red),
                                                            )
                                                            .clicked()
                                                        {
                                                            delete_script_idx = Some(sidx);
                                                        }
                                                    },
                                                );
                                            });
                                        } else {
                                            let sc = self.store.scripts[sidx].clone();

                                            ui.horizontal(|ui| {
                                                ui.label(
                                                    egui::RichText::new("SCRIPT")
                                                        .size(11.0)
                                                        .strong()
                                                        .color(p.fg_secondary),
                                                );
                                                ui.with_layout(
                                                    egui::Layout::right_to_left(
                                                        egui::Align::Center,
                                                    ),
                                                    |ui| {
                                                        if ui.small_button("Copy").clicked() {
                                                            ui.ctx().copy_text(sc.body.clone());
                                                            self.set_toast(
                                                                "Copied script.",
                                                                false,
                                                            );
                                                        }
                                                    },
                                                );
                                            });
                                            ui.add_space(6.0);

                                            egui::Frame::NONE
                                                .fill(p.view_bg)
                                                .stroke(Stroke::new(1.0_f32, p.border))
                                                .corner_radius(CornerRadius::same(10))
                                                .inner_margin(Margin::symmetric(12, 10))
                                                .show(ui, |ui| {
                                                    ui.set_width(ui.available_width());
                                                    ui.spacing_mut().item_spacing.y = 3.0;
                                                    for (ln, line) in sc.body.lines().enumerate() {
                                                        ui.horizontal(|ui| {
                                                            ui.spacing_mut().item_spacing.x = 12.0;
                                                            ui.label(
                                                                egui::RichText::new(format!(
                                                                    "{:>2}",
                                                                    ln + 1
                                                                ))
                                                                .monospace()
                                                                .size(11.5)
                                                                .color(p.fg_tertiary),
                                                            );
                                                            let line_col = if line
                                                                .trim_start()
                                                                .starts_with('#')
                                                            {
                                                                p.fg_secondary
                                                            } else {
                                                                p.fg
                                                            };
                                                            ui.label(
                                                                egui::RichText::new(line)
                                                                    .monospace()
                                                                    .size(12.0)
                                                                    .color(line_col),
                                                            );
                                                        });
                                                    }
                                                });

                                            ui.add_space(14.0);
                                            ui.label(
                                                egui::RichText::new(format!(
                                                    "HISTORY ({})",
                                                    sc.runs.len()
                                                ))
                                                .size(11.0)
                                                .strong()
                                                .color(p.fg_secondary),
                                            );
                                            ui.add_space(6.0);

                                            if sc.runs.is_empty() {
                                                egui::Frame::NONE
                                                    .fill(p.card_bg)
                                                    .stroke(Stroke::new(1.0_f32, p.border))
                                                    .corner_radius(CornerRadius::same(10))
                                                    .inner_margin(Margin::same(14))
                                                    .show(ui, |ui| {
                                                        ui.set_width(ui.available_width());
                                                        ui.label(
                                                            egui::RichText::new(
                                                                "No runs yet. Click Run Now above to execute this script and capture its output.",
                                                            )
                                                            .size(12.0)
                                                            .color(p.fg_secondary),
                                                        );
                                                    });
                                            } else {
                                                for run in &sc.runs {
                                                    let (status_lbl, status_col) = match run.status
                                                    {
                                                        ScriptRunStatus::Passed => {
                                                            ("Passed", p.green)
                                                        }
                                                        ScriptRunStatus::Failed => {
                                                            ("Failed", p.red)
                                                        }
                                                        ScriptRunStatus::Running => {
                                                            ("Running", p.orange)
                                                        }
                                                        ScriptRunStatus::Stopped => {
                                                            ("Stopped", p.fg_secondary)
                                                        }
                                                    };
                                                    egui::Frame::NONE
                                                        .fill(p.card_bg)
                                                        .stroke(Stroke::new(1.0_f32, p.border))
                                                        .corner_radius(CornerRadius::same(10))
                                                        .inner_margin(Margin::same(12))
                                                        .show(ui, |ui| {
                                                            ui.set_width(ui.available_width());
                                                            ui.horizontal(|ui| {
                                                                ui.spacing_mut().item_spacing.x =
                                                                    6.0;
                                                                let (dr, _) =
                                                                    ui.allocate_exact_size(
                                                                        Vec2::splat(8.0),
                                                                        egui::Sense::hover(),
                                                                    );
                                                                ui.painter().circle_filled(
                                                                    dr.center(),
                                                                    3.5,
                                                                    status_col,
                                                                );
                                                                ui.label(
                                                                    egui::RichText::new(status_lbl)
                                                                        .size(12.5)
                                                                        .strong()
                                                                        .color(status_col),
                                                                );
                                                                ui.label(
                                                                    egui::RichText::new(format!(
                                                                        "· {} · {} ms",
                                                                        run.target_label,
                                                                        run.duration_ms
                                                                    ))
                                                                    .size(11.5)
                                                                    .color(p.fg_secondary),
                                                                );
                                                                ui.with_layout(
                                                                    egui::Layout::right_to_left(
                                                                        egui::Align::Center,
                                                                    ),
                                                                    |ui| {
                                                                        ui.label(
                                                                            egui::RichText::new(
                                                                                run.started_at
                                                                                    .format(
                                                                                        "%H:%M:%S",
                                                                                    )
                                                                                    .to_string(),
                                                                            )
                                                                            .monospace()
                                                                            .size(11.0)
                                                                            .color(p.fg_tertiary),
                                                                        );
                                                                    },
                                                                );
                                                            });
                                                            ui.add_space(8.0);
                                                            egui::Frame::NONE
                                                                .fill(p.view_bg)
                                                                .corner_radius(CornerRadius::same(
                                                                    6,
                                                                ))
                                                                .inner_margin(Margin::symmetric(
                                                                    10, 8,
                                                                ))
                                                                .show(ui, |ui| {
                                                                    ui.set_width(
                                                                        ui.available_width(),
                                                                    );
                                                                    ui.label(
                                                                        egui::RichText::new(
                                                                            run.output
                                                                                .chars()
                                                                                .take(600)
                                                                                .collect::<String>(
                                                                                ),
                                                                        )
                                                                        .monospace()
                                                                        .size(11.5)
                                                                        .color(p.fg_secondary),
                                                                    );
                                                                });
                                                        });
                                                    ui.add_space(8.0);
                                                }
                                            }
                                        }
                                    });

                                if changed {
                                    self.persist();
                                }
                            });
                    },
                );
            }
        });

        if create_new_script {
            self.create_default_script();
        }
        if let Some(idx) = duplicate_script_idx {
            if let Some(mut copy) = self.store.scripts.get(idx).cloned() {
                copy.id = format!("script-{}", &Uuid::new_v4().to_string()[..6]);
                copy.name = format!("{} Copy", copy.name);
                copy.runs.clear();
                self.selected_script_id = Some(copy.id.clone());
                self.store.scripts.insert(idx + 1, copy);
                self.persist();
            }
        }
        if let Some(idx) = run_script_idx {
            self.run_hub_script_async(ctx, idx);
        }
        if let Some(idx) = delete_script_idx {
            self.store.scripts.remove(idx);
            self.selected_script_id = self.store.scripts.first().map(|s| s.id.clone());
            self.hub_editing = false;
            self.persist();
        }
    }

    // ========================================================================
    // EMPTY STATE
    // ========================================================================
    fn draw_empty_state(
        &mut self,
        ui: &mut Ui,
        p: Palette,
        spec: EmptyStateSpec<'_>,
        on_click: impl FnOnce(&mut Self),
    ) {
        ui.vertical_centered(|ui| {
            ui.add_space(76.0);
            let (rect, _) = ui.allocate_exact_size(Vec2::splat(52.0), egui::Sense::hover());
            ui.painter().rect_stroke(
                rect,
                CornerRadius::same(12),
                Stroke::new(2.0_f32, p.fg_tertiary),
                StrokeKind::Inside,
            );
            ui.painter().text(
                rect.center(),
                egui::Align2::CENTER_CENTER,
                spec.glyph,
                egui::FontId::proportional(20.0),
                p.fg_tertiary,
            );
            ui.add_space(12.0);
            ui.label(
                egui::RichText::new(spec.title)
                    .size(16.0)
                    .strong()
                    .color(p.fg_secondary),
            );
            ui.add_space(4.0);
            ui.add_sized(
                [420.0, 36.0],
                egui::Label::new(
                    egui::RichText::new(spec.message)
                        .size(13.5)
                        .color(p.fg_secondary),
                )
                .wrap(),
            );
            ui.add_space(14.0);
            if ui
                .add(
                    egui::Button::new(egui::RichText::new(spec.cta).color(Color32::WHITE))
                        .fill(p.accent),
                )
                .clicked()
            {
                on_click(self);
            }
        });
    }

    // ========================================================================
    // APP SETTINGS MODAL
    // ========================================================================
    fn draw_app_settings_modal(&mut self, ctx: &egui::Context, p: Palette) {
        if !self.show_app_settings {
            return;
        }
        let mut open = self.show_app_settings;
        egui::Window::new("Settings")
            .open(&mut open)
            .collapsible(false)
            .resizable(true)
            .default_size([820.0, 560.0])
            .min_size([640.0, 440.0])
            .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
            .show(ctx, |ui| {
                let avail = ui.available_size();
                let side_w = 212.0;
                let content_w = (avail.x - side_w - 12.0).max(320.0);
                ui.horizontal_top(|ui| {
                    ui.allocate_ui_with_layout(
                        Vec2::new(side_w, avail.y),
                        egui::Layout::top_down(egui::Align::Min),
                        |ui| {
                            let inner_w = (side_w - 16.0).max(160.0);
                            egui::Frame::NONE
                                .fill(p.sidebar_bg)
                                .stroke(Stroke::new(1.0_f32, p.separator))
                                .corner_radius(CornerRadius::same(10))
                                .inner_margin(Margin::same(8))
                                .show(ui, |ui| {
                                    ui.set_width(inner_w);
                                    ui.set_min_height((avail.y - 16.0).max(200.0));
                                    ui.spacing_mut().item_spacing.y = 4.0;
                                    let dark_mode = self.store.dark_mode;
                                    for &pane in AppSettingsPane::all() {
                                        let selected = self.app_settings_pane == pane;
                                        let resp = theme::draw_settings_nav_item(
                                            ui,
                                            inner_w,
                                            theme::SettingsNavItem {
                                                tint: pane.tint(),
                                                glyph: pane.glyph(),
                                                title: pane.title(),
                                                show_beta: pane == AppSettingsPane::Containers,
                                            },
                                            selected,
                                            dark_mode,
                                            p,
                                        );
                                        if resp.clicked() {
                                            self.app_settings_pane = pane;
                                            if pane == AppSettingsPane::AiAgents {
                                                self.refresh_coding_agents_async(ctx);
                                            } else if pane == AppSettingsPane::BaseOs {
                                                self.refresh_local_isos_async(ctx);
                                            } else if pane == AppSettingsPane::Logs {
                                                self.app_log_lines = backend::read_app_log_tail(
                                                    &self.caps.data_dir,
                                                    400,
                                                );
                                                self.app_log_stamp =
                                                    backend::app_log_stamp(&self.caps.data_dir);
                                            }
                                        }
                                    }
                                });
                        },
                    );

                    ui.add_space(10.0);

                    ui.allocate_ui_with_layout(
                        Vec2::new(content_w, avail.y),
                        egui::Layout::top_down(egui::Align::Min),
                        |ui| {
                            egui::ScrollArea::vertical()
                                .id_salt("app_settings_content_scroll")
                                .auto_shrink([false, false])
                                .show(ui, |ui| {
                                    ui.set_width((content_w - 12.0).max(260.0));
                                    match self.app_settings_pane {
                                        AppSettingsPane::VirtualMachines => {
                                            self.draw_settings_vms_pane(ui, p)
                                        }
                                        AppSettingsPane::Containers => {
                                            self.draw_settings_containers_pane(ui, p)
                                        }
                                        AppSettingsPane::Locations => {
                                            self.draw_settings_locations_pane(ui, p)
                                        }
                                        AppSettingsPane::BaseOs => {
                                            self.draw_settings_base_os_pane(ctx, ui, p)
                                        }
                                        AppSettingsPane::AiAgents => {
                                            self.draw_settings_agents_pane(ui, p)
                                        }
                                        AppSettingsPane::Logs => {
                                            self.draw_settings_logs_pane(ctx, ui, p)
                                        }
                                        AppSettingsPane::About => {
                                            self.draw_settings_about_pane(ui, p)
                                        }
                                    }
                                });
                        },
                    );
                });
            });
        self.show_app_settings = open;
    }

    fn draw_settings_vms_pane(&mut self, ui: &mut Ui, p: Palette) {
        ui.label(egui::RichText::new("Virtual Machines").size(16.0).strong());
        ui.add_space(8.0);
        egui::Frame::NONE
            .fill(p.card_bg)
            .stroke(Stroke::new(1.0_f32, p.border))
            .corner_radius(CornerRadius::same(10))
            .inner_margin(Margin::same(12))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(egui::RichText::new("Virtualization").strong());
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let status = if self.caps.kvm_available {
                            format!("Ready: KVM, up to {} processors", self.caps.host_cpus)
                        } else {
                            "KVM unavailable".into()
                        };
                        ui.label(egui::RichText::new(status).color(if self.caps.kvm_available {
                            p.green
                        } else {
                            p.orange
                        }));
                    });
                });
                ui.separator();
                ui.horizontal(|ui| {
                    ui.label("Host Memory");
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.label(
                            egui::RichText::new(format!(
                                "{:.1} GB available / {:.1} GB total",
                                self.caps.host_ram_avail_mb as f64 / 1024.0,
                                self.caps.host_ram_total_mb as f64 / 1024.0
                            ))
                            .color(p.fg_secondary),
                        );
                    });
                });
                ui.separator();
                ui.horizontal(|ui| {
                    ui.label("Appearance");
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let mut dark = self.store.dark_mode;
                        if ui.selectable_label(!dark, "Light").clicked() {
                            dark = false;
                        }
                        if ui.selectable_label(dark, "Dark").clicked() {
                            dark = true;
                        }
                        if dark != self.store.dark_mode {
                            self.store.dark_mode = dark;
                            self.persist();
                        }
                    });
                });
            });
        ui.add_space(6.0);
        ui.label(
            egui::RichText::new(
                "Windows and Linux VMs run on QEMU, accelerated by Linux KVM when available.",
            )
            .size(11.5)
            .color(p.fg_secondary),
        );
    }

    fn draw_settings_containers_pane(&mut self, ui: &mut Ui, p: Palette) {
        ui.horizontal(|ui| {
            ui.label(egui::RichText::new("Containers").size(16.0).strong());
            theme::beta_badge(ui, p);
        });
        ui.add_space(8.0);
        let mut changed = false;
        egui::Frame::NONE
            .fill(p.card_bg)
            .stroke(Stroke::new(1.0_f32, p.border))
            .corner_radius(CornerRadius::same(10))
            .inner_margin(Margin::same(12))
            .show(ui, |ui| {
                if ui
                    .checkbox(
                        &mut self.store.containers.enabled,
                        "Enable container management with docker / podman",
                    )
                    .changed()
                {
                    changed = true;
                }
                ui.separator();
                ui.horizontal(|ui| {
                    ui.label("Container engine");
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        for pref in [
                            ContainerEnginePreference::Podman,
                            ContainerEnginePreference::Docker,
                            ContainerEnginePreference::Auto,
                        ] {
                            let available = match pref {
                                ContainerEnginePreference::Auto => true,
                                ContainerEnginePreference::Docker => self.caps.docker_path.is_some(),
                                ContainerEnginePreference::Podman => self.caps.podman_path.is_some(),
                            };
                            if ui
                                .add_enabled(
                                    available,
                                    egui::Button::new(pref.label())
                                        .selected(self.store.containers.engine == pref),
                                )
                                .clicked()
                            {
                                self.store.containers.engine = pref;
                                self.last_containers_refresh =
                                    Instant::now() - Duration::from_secs(30);
                                changed = true;
                            }
                        }
                    });
                });
                ui.separator();
                ui.horizontal(|ui| {
                    ui.label("Default CPU limit");
                    if ui
                        .add(egui::Slider::new(
                            &mut self.store.containers.cpu_limit,
                            1..=self.caps.host_cpus.max(1),
                        ))
                        .changed()
                    {
                        changed = true;
                    }
                });
                ui.horizontal(|ui| {
                    ui.label("Default memory limit (GB)");
                    let max_gb = (self.caps.host_ram_total_mb / 1024).max(2) as u32;
                    if ui
                        .add(egui::Slider::new(
                            &mut self.store.containers.memory_limit_gb,
                            1..=max_gb,
                        ))
                        .changed()
                    {
                        changed = true;
                    }
                });
            });
        ui.add_space(6.0);
        ui.label(
            egui::RichText::new(
                "Applied via `--cpus` and `--memory` when launching new containers from the gallery or MCP.",
            )
            .size(11.5)
            .color(p.fg_secondary),
        );
        if changed {
            self.persist();
        }
    }

    fn draw_settings_locations_pane(&mut self, ui: &mut Ui, p: Palette) {
        ui.label(egui::RichText::new("Locations").size(16.0).strong());
        ui.add_space(8.0);
        let mut remove_idx: Option<usize> = None;
        egui::Frame::NONE
            .fill(p.card_bg)
            .stroke(Stroke::new(1.0_f32, p.border))
            .corner_radius(CornerRadius::same(10))
            .inner_margin(Margin::same(12))
            .show(ui, |ui| {
                for (i, loc) in self.store.locations.iter().enumerate() {
                    if i > 0 {
                        ui.separator();
                    }
                    ui.horizontal(|ui| {
                        ui.label(egui::RichText::new("■").color(p.indigo));
                        ui.label(egui::RichText::new(loc).monospace().size(12.0));
                        if self.store.locations.len() > 1 {
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                if ui.small_button("Remove").clicked() {
                                    remove_idx = Some(i);
                                }
                            });
                        }
                    });
                }
            });
        if let Some(i) = remove_idx {
            self.store.locations.remove(i);
            self.persist();
        }
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            ui.add(
                theme::text_input(&mut self.new_location_input)
                    .hint_text("/path/to/vm-folder")
                    .desired_width(340.0),
            );
            if ui.button("Add Location…").clicked() && !self.new_location_input.trim().is_empty() {
                self.store
                    .locations
                    .push(self.new_location_input.trim().to_string());
                self.new_location_input.clear();
                self.persist();
            }
        });
    }

    fn draw_settings_base_os_pane(&mut self, ctx: &egui::Context, ui: &mut Ui, p: Palette) {
        ui.horizontal(|ui| {
            ui.label(egui::RichText::new("Base OS & ISO Images").size(16.0).strong());
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui
                    .add(
                        egui::Button::new(
                            egui::RichText::new("Add ISO File…").color(Color32::WHITE),
                        )
                        .fill(p.accent),
                    )
                    .clicked()
                {
                    self.pick_iso_async(ctx, IsoPickTarget::BaseOs);
                }
                if ui.button("Rescan Downloads").clicked() {
                    self.refresh_local_isos_async(ctx);
                }
            });
        });
        ui.add_space(6.0);
        ui.label(
            egui::RichText::new(
                "Use any Linux (Ubuntu, Debian, Fedora, Arch, Alpine, Mint, Kali, etc.) or Windows ISO image on this PC to create and boot a virtual machine.",
            )
            .size(12.0)
            .color(p.fg_secondary),
        );
        ui.add_space(10.0);

        ui.label(
            egui::RichText::new("LOCAL ISO IMAGES DETECTED")
                .size(11.0)
                .strong()
                .color(p.fg_secondary),
        );
        ui.add_space(4.0);
        let mut launch_iso: Option<String> = None;
        egui::Frame::NONE
            .fill(p.card_bg)
            .stroke(Stroke::new(1.0_f32, p.border))
            .corner_radius(CornerRadius::same(10))
            .inner_margin(Margin::same(12))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                if self.local_isos.is_empty() {
                    ui.label(
                        egui::RichText::new(
                            "No .iso files found in ~/Downloads or ~/ISOs yet. Click “Add ISO File…” above to pick any ISO anywhere on disk.",
                        )
                        .size(12.0)
                        .color(p.fg_secondary),
                    );
                } else {
                    for (i, iso) in self.local_isos.iter().enumerate() {
                        if i > 0 {
                            ui.separator();
                        }
                        ui.horizontal(|ui| {
                            ui.vertical(|ui| {
                                ui.label(egui::RichText::new(&iso.name).size(13.0).strong());
                                ui.label(
                                    egui::RichText::new(format!(
                                        "{} · {}",
                                        backend::format_bytes(iso.size_bytes),
                                        iso.path
                                    ))
                                    .monospace()
                                    .size(10.5)
                                    .color(p.fg_secondary),
                                );
                            });
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                if ui.button("Create VM").clicked() {
                                    launch_iso = Some(iso.path.clone());
                                }
                            });
                        });
                    }
                }
            });

        let custom_isos: Vec<(usize, crate::models::BaseOsItem)> = self
            .store
            .base_images
            .iter()
            .enumerate()
            .filter(|(_, b)| !b.file_path.is_empty())
            .map(|(i, b)| (i, b.clone()))
            .collect();
        if !custom_isos.is_empty() {
            ui.add_space(12.0);
            ui.label(
                egui::RichText::new("ADDED ISO IMAGES")
                    .size(11.0)
                    .strong()
                    .color(p.fg_secondary),
            );
            ui.add_space(4.0);
            let mut rm_idx: Option<usize> = None;
            egui::Frame::NONE
                .fill(p.card_bg)
                .stroke(Stroke::new(1.0_f32, p.border))
                .corner_radius(CornerRadius::same(10))
                .inner_margin(Margin::same(12))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    for (row_i, (orig_idx, img)) in custom_isos.iter().enumerate() {
                        if row_i > 0 {
                            ui.separator();
                        }
                        ui.horizontal(|ui| {
                            ui.vertical(|ui| {
                                ui.label(egui::RichText::new(&img.name).strong());
                                ui.label(
                                    egui::RichText::new(format!(
                                        "{} · {}",
                                        backend::format_bytes(img.size_bytes),
                                        img.file_path
                                    ))
                                    .monospace()
                                    .size(10.5)
                                    .color(p.fg_secondary),
                                );
                            });
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                if ui.small_button("Remove").clicked() {
                                    rm_idx = Some(*orig_idx);
                                }
                                if ui.button("Create VM").clicked() {
                                    launch_iso = Some(img.file_path.clone());
                                }
                            });
                        });
                    }
                });
            if let Some(i) = rm_idx {
                self.store.base_images.remove(i);
                self.persist();
            }
        }

        if let Some(iso_path) = launch_iso {
            self.new_vm = NewVmDraft::new(self.caps.host_cpus, self.caps.host_ram_total_mb);
            self.new_vm
                .apply_iso(iso_path, self.caps.host_cpus, self.caps.host_ram_total_mb);
            self.show_app_settings = false;
            self.show_new_vm = true;
        }
    }

    fn draw_settings_agents_pane(&mut self, ui: &mut Ui, p: Palette) {
        ui.label(egui::RichText::new("AI Agents").size(16.0).strong());
        ui.add_space(8.0);

        let mut changed = false;
        egui::Frame::NONE
            .fill(p.card_bg)
            .stroke(Stroke::new(1.0_f32, p.border))
            .corner_radius(CornerRadius::same(10))
            .inner_margin(Margin::same(12))
            .show(ui, |ui| {
                if ui
                    .checkbox(
                        &mut self.store.agents_can_manage_vms,
                        "Let coding agents on this PC manage all VMs",
                    )
                    .changed()
                {
                    changed = true;
                }
            });
        ui.add_space(4.0);
        ui.label(
            egui::RichText::new(
                "Connected agents can create, start, stop, and delete VMs, and interact with VMs that allow agent control (screen, keyboard/mouse, snapshots, and command exec).",
            )
            .size(11.5)
            .color(p.fg_secondary),
        );

        ui.add_space(12.0);
        ui.horizontal(|ui| {
            ui.label(egui::RichText::new("Coding Agents").size(13.5).strong());
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.small_button("Rescan").clicked() {
                    self.coding_agents = agents::detect_coding_agents(&self.caps.exe_path);
                }
            });
        });
        ui.add_space(6.0);

        let mut install_idx: Option<usize> = None;
        let mut remove_idx: Option<usize> = None;

        egui::Frame::NONE
            .fill(p.card_bg)
            .stroke(Stroke::new(1.0_f32, p.border))
            .corner_radius(CornerRadius::same(10))
            .inner_margin(Margin::same(10))
            .show(ui, |ui| {
                let installed: Vec<(usize, &CodingAgentEntry)> = self
                    .coding_agents
                    .iter()
                    .enumerate()
                    .filter(|(_, ag)| ag.status != AgentInstallStatus::NotFound)
                    .collect();
                if installed.is_empty() {
                    ui.label(
                        egui::RichText::new(
                            "No supported coding agents are installed on this PC yet.",
                        )
                        .size(12.0)
                        .color(p.fg_secondary),
                    );
                }
                for (row_i, (i, ag)) in installed.into_iter().enumerate() {
                    if row_i > 0 {
                        ui.separator();
                    }
                    ui.horizontal(|ui| {
                        ui.vertical(|ui| {
                            ui.label(egui::RichText::new(ag.name).size(13.0).strong());
                            ui.label(
                                egui::RichText::new(ag.config_path.display().to_string())
                                    .monospace()
                                    .size(10.5)
                                    .color(p.fg_secondary),
                            );
                        });
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            match ag.status {
                                AgentInstallStatus::NotFound => {}
                                AgentInstallStatus::Available => {
                                    if ui
                                        .add(
                                            egui::Button::new(
                                                egui::RichText::new("Add").color(Color32::WHITE),
                                            )
                                            .fill(p.accent),
                                        )
                                        .clicked()
                                    {
                                        install_idx = Some(i);
                                    }
                                }
                                AgentInstallStatus::Added => {
                                    if ui.small_button("Remove").clicked() {
                                        remove_idx = Some(i);
                                    }
                                    ui.label(
                                        egui::RichText::new("Added")
                                            .size(12.0)
                                            .strong()
                                            .color(p.green),
                                    );
                                }
                                AgentInstallStatus::Outdated => {
                                    if ui.small_button("Remove").clicked() {
                                        remove_idx = Some(i);
                                    }
                                    if ui.small_button("Update").clicked() {
                                        install_idx = Some(i);
                                    }
                                    ui.label(
                                        egui::RichText::new("Outdated")
                                            .size(11.5)
                                            .color(p.orange),
                                    );
                                }
                            }
                        });
                    });
                }
            });

        if let Some(i) = install_idx {
            let ag = self.coding_agents[i].clone();
            match agents::install_coding_agent(&ag, &self.caps.exe_path) {
                Ok(()) => {
                    self.coding_agents = agents::detect_coding_agents(&self.caps.exe_path);
                    self.set_toast(
                        format!("Added MCP server to {}. Restart the agent to connect.", ag.name),
                        false,
                    );
                }
                Err(e) => self.set_toast(format!("Couldn't add to {}: {}", ag.name, e), true),
            }
        }
        if let Some(i) = remove_idx {
            let ag = self.coding_agents[i].clone();
            match agents::remove_coding_agent(&ag) {
                Ok(()) => {
                    self.coding_agents = agents::detect_coding_agents(&self.caps.exe_path);
                    self.set_toast(format!("Removed from {}.", ag.name), false);
                }
                Err(e) => self.set_toast(format!("Couldn't remove from {}: {}", ag.name, e), true),
            }
        }

        ui.add_space(12.0);
        egui::Frame::NONE
            .fill(p.card_bg)
            .stroke(Stroke::new(1.0_f32, p.border))
            .corner_radius(CornerRadius::same(10))
            .inner_margin(Margin::same(12))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(egui::RichText::new("Scripts on this PC").strong());
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        egui::ComboBox::from_id_salt("host_scripts_policy")
                            .selected_text(self.store.host_scripts_policy.label())
                            .show_ui(ui, |ui| {
                                for pol in [
                                    HostScriptsPolicy::Off,
                                    HostScriptsPolicy::AskInApp,
                                    HostScriptsPolicy::Allow,
                                ] {
                                    if ui
                                        .selectable_label(
                                            self.store.host_scripts_policy == pol,
                                            pol.label(),
                                        )
                                        .clicked()
                                    {
                                        self.store.host_scripts_policy = pol;
                                        changed = true;
                                    }
                                }
                            });
                    });
                });
            });

        if changed {
            self.persist();
        }

        ui.add_space(12.0);
        ui.label(egui::RichText::new("Recent Agent Activity").size(13.0).strong());
        ui.add_space(4.0);
        egui::Frame::NONE
            .fill(p.view_bg)
            .stroke(Stroke::new(1.0_f32, p.border))
            .corner_radius(CornerRadius::same(8))
            .inner_margin(Margin::same(10))
            .show(ui, |ui| {
                if self.recent_activity.is_empty() {
                    ui.label(
                        egui::RichText::new(
                            "No agent tool calls recorded yet. Add an agent above or run `vm-studio list` / `vm-studio mcp`.",
                        )
                        .size(11.5)
                        .color(p.fg_secondary),
                    );
                } else {
                    for ev in self.recent_activity.iter().take(8) {
                        ui.horizontal(|ui| {
                            ui.label(
                                egui::RichText::new(ev.timestamp.format("%H:%M:%S").to_string())
                                    .monospace()
                                    .size(11.0)
                                    .color(p.fg_tertiary),
                            );
                            ui.label(
                                egui::RichText::new(&ev.tool)
                                    .monospace()
                                    .size(11.0)
                                    .color(if ev.ok { p.green } else { p.red }),
                            );
                            ui.label(
                                egui::RichText::new(format!("({}) {}", ev.target, ev.summary))
                                    .size(11.5)
                                    .color(p.fg_secondary),
                            );
                        });
                    }
                }
            });
    }

    fn draw_settings_logs_pane(&mut self, ctx: &egui::Context, ui: &mut Ui, p: Palette) {
        if self.last_app_log_poll.elapsed() >= Duration::from_millis(750) {
            self.last_app_log_poll = Instant::now();
            let cur_stamp = backend::app_log_stamp(&self.caps.data_dir);
            if cur_stamp != self.app_log_stamp {
                self.app_log_stamp = cur_stamp;
                self.app_log_lines = backend::read_app_log_tail(&self.caps.data_dir, 400);
            }
        }

        ui.horizontal(|ui| {
            ui.label(egui::RichText::new("Application Logs").size(16.0).strong());
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button("Export Diagnostics").clicked() {
                    match backend::export_diagnostics_bundle(&self.caps, &self.store) {
                        Ok(path) => self.set_toast(
                            format!("Exported diagnostics to {}", path.display()),
                            false,
                        ),
                        Err(e) => self.set_toast(e, true),
                    }
                }
                if ui.button("Copy").clicked() {
                    ctx.copy_text(self.app_log_lines.join("\n"));
                    self.set_toast("Copied application logs to clipboard.", false);
                }
                if ui.button("Clear").clicked() {
                    match backend::clear_app_log(&self.caps.data_dir) {
                        Ok(()) => {
                            self.app_log_lines =
                                backend::read_app_log_tail(&self.caps.data_dir, 400);
                            self.app_log_stamp = backend::app_log_stamp(&self.caps.data_dir);
                        }
                        Err(e) => self.set_toast(e, true),
                    }
                }
                if ui.button("Refresh").clicked() {
                    self.app_log_lines = backend::read_app_log_tail(&self.caps.data_dir, 400);
                    self.app_log_stamp = backend::app_log_stamp(&self.caps.data_dir);
                }
            });
        });
        ui.add_space(4.0);
        let log_path = backend::app_log_path(&self.caps.data_dir);
        ui.label(
            egui::RichText::new(format!(
                "Log file: {}  ·  {} lines loaded",
                log_path.display(),
                self.app_log_lines.len()
            ))
            .monospace()
            .size(11.0)
            .color(p.fg_secondary),
        );
        ui.add_space(8.0);

        ui.horizontal(|ui| {
            for (filt, label) in [
                (AppLogFilter::All, "All"),
                (AppLogFilter::Errors, "Errors & Panics"),
                (AppLogFilter::Warnings, "Warnings"),
                (AppLogFilter::Info, "Info"),
            ] {
                if ui
                    .selectable_label(self.app_log_filter == filt, label)
                    .clicked()
                {
                    self.app_log_filter = filt;
                }
            }
        });
        ui.add_space(6.0);

        let filtered: Vec<&String> = self
            .app_log_lines
            .iter()
            .filter(|line| match self.app_log_filter {
                AppLogFilter::All => true,
                AppLogFilter::Errors => line.contains("[ERROR]") || line.contains("[PANIC]"),
                AppLogFilter::Warnings => line.contains("[WARN]"),
                AppLogFilter::Info => line.contains("[INFO]"),
            })
            .collect();

        egui::Frame::NONE
            .fill(p.view_bg)
            .stroke(Stroke::new(1.0_f32, p.border))
            .corner_radius(CornerRadius::same(10))
            .inner_margin(Margin::same(10))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.set_min_height(320.0);
                egui::ScrollArea::vertical()
                    .id_salt("app_logs_scroll")
                    .max_height(340.0)
                    .stick_to_bottom(true)
                    .auto_shrink([false, false])
                    .show_rows(ui, 16.0, filtered.len().max(1), |ui, row_range| {
                        ui.spacing_mut().item_spacing.y = 2.0;
                        if filtered.is_empty() {
                            ui.label(
                                egui::RichText::new("No matching log entries yet.")
                                    .monospace()
                                    .size(11.5)
                                    .color(p.fg_tertiary),
                            );
                        } else {
                            for idx in row_range {
                                if let Some(line) = filtered.get(idx) {
                                    let col = if line.contains("[ERROR]")
                                        || line.contains("[PANIC]")
                                    {
                                        p.red
                                    } else if line.contains("[WARN]") {
                                        p.orange
                                    } else {
                                        p.fg
                                    };
                                    ui.label(
                                        egui::RichText::new(*line)
                                            .monospace()
                                            .size(11.0)
                                            .color(col),
                                    );
                                }
                            }
                        }
                    });
            });
    }

    fn draw_settings_about_pane(&mut self, ui: &mut Ui, p: Palette) {
        ui.vertical_centered(|ui| {
            ui.add_space(16.0);
            theme::draw_pane_icon(ui, PaneTint::Blue, "VM", 52.0);
            ui.add_space(10.0);
            ui.label(egui::RichText::new("VM Studio").size(20.0).strong());
            ui.label(
                egui::RichText::new(format!("Version {}", env!("CARGO_PKG_VERSION")))
                    .size(12.5)
                    .color(p.fg_secondary),
            );
            ui.add_space(8.0);
            ui.label(
                egui::RichText::new(
                    "Desktop virtualization, containers, scripts, remote SSH computers, and MCP AI agent control powered by QEMU/KVM.",
                )
                .size(12.5)
                .color(p.fg_secondary),
            );
        });
    }

    // ========================================================================
    // VM SETTINGS MODAL
    // ========================================================================
    fn draw_vm_settings_modal(&mut self, ctx: &egui::Context, p: Palette) {
        let Some(target_id) = self.vm_settings_target_id.clone() else {
            return;
        };
        let Some(vm_idx) = self.store.vms.iter().position(|v| v.id == target_id) else {
            self.vm_settings_target_id = None;
            return;
        };

        let title = format!("{} — Settings", self.store.vms[vm_idx].name);
        let vm_active = self.tracker.phase(&target_id).is_active();
        let mut open = true;
        let mut changed = false;
        let mut open_global_agents = false;
        let mut ask_take_snap = false;
        let mut browse_iso = false;
        let mut resize_disk_to: Option<u32> = None;
        let mut revert_snap: Option<(String, String)> = None;
        let mut delete_snap: Option<(String, String, String)> = None;

        egui::Window::new(title)
            .id(egui::Id::new("vm_settings_window"))
            .open(&mut open)
            .collapsible(false)
            .resizable(true)
            .default_size([780.0, 520.0])
            .min_size([620.0, 420.0])
            .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
            .show(ctx, |ui| {
                let avail = ui.available_size();
                let side_w = 192.0;
                let content_w = (avail.x - side_w - 12.0).max(320.0);
                ui.horizontal_top(|ui| {
                    ui.allocate_ui_with_layout(
                        Vec2::new(side_w, avail.y),
                        egui::Layout::top_down(egui::Align::Min),
                        |ui| {
                            let inner_w = (side_w - 16.0).max(150.0);
                            egui::Frame::NONE
                                .fill(p.sidebar_bg)
                                .stroke(Stroke::new(1.0_f32, p.separator))
                                .corner_radius(CornerRadius::same(10))
                                .inner_margin(Margin::same(8))
                                .show(ui, |ui| {
                                    ui.set_width(inner_w);
                                    ui.set_min_height((avail.y - 16.0).max(200.0));
                                    ui.spacing_mut().item_spacing.y = 4.0;
                                    let dark_mode = self.store.dark_mode;
                                    for &pane in VmSettingsPane::all() {
                                        let selected = self.vm_settings_pane == pane;
                                        let resp = theme::draw_settings_nav_item(
                                            ui,
                                            inner_w,
                                            theme::SettingsNavItem {
                                                tint: pane.tint(),
                                                glyph: pane.glyph(),
                                                title: pane.title(),
                                                show_beta: false,
                                            },
                                            selected,
                                            dark_mode,
                                            p,
                                        );
                                        if resp.clicked() {
                                            self.vm_settings_pane = pane;
                                        }
                                    }
                                });
                        },
                    );

                    ui.add_space(10.0);

                    ui.allocate_ui_with_layout(
                        Vec2::new(content_w, avail.y),
                        egui::Layout::top_down(egui::Align::Min),
                        |ui| {
                            egui::ScrollArea::vertical()
                                .id_salt("vm_settings_content_scroll")
                                .auto_shrink([false, false])
                                .show(ui, |ui| {
                                    ui.set_width((content_w - 12.0).max(260.0));
                                    let vm = &mut self.store.vms[vm_idx];
                                    match self.vm_settings_pane {
                                        VmSettingsPane::General => {
                                            ui.label(
                                                egui::RichText::new("General").size(16.0).strong(),
                                            );
                                            ui.add_space(8.0);
                                            egui::Frame::NONE
                                                .fill(p.card_bg)
                                                .stroke(Stroke::new(1.0_f32, p.border))
                                                .corner_radius(CornerRadius::same(10))
                                                .inner_margin(Margin::same(12))
                                                .show(ui, |ui| {
                                                    ui.horizontal(|ui| {
                                                        ui.label("Name");
                                                        changed |= ui
                                                            .add(
                                                                theme::text_input(
                                                                    &mut vm.name,
                                                                )
                                                                .desired_width(280.0),
                                                            )
                                                            .changed();
                                                    });
                                                    ui.separator();
                                                    ui.horizontal(|ui| {
                                                        ui.label("SSH User");
                                                        changed |= ui
                                                            .add(
                                                                theme::text_input(
                                                                    &mut vm.account_user,
                                                                )
                                                                .desired_width(200.0),
                                                            )
                                                            .changed();
                                                    });
                                                    ui.horizontal(|ui| {
                                                        ui.label("ISO Image");
                                                        changed |= ui
                                                            .add(
                                                                theme::text_input(
                                                                    &mut vm.iso_path,
                                                                )
                                                                .hint_text(
                                                                    "Any Linux or Windows .iso file",
                                                                )
                                                                .desired_width(230.0),
                                                            )
                                                            .changed();
                                                        if ui.button("Browse…").clicked() {
                                                            browse_iso = true;
                                                        }
                                                        if !vm.iso_path.is_empty()
                                                            && ui.small_button("Eject").clicked()
                                                        {
                                                            vm.iso_path.clear();
                                                            changed = true;
                                                        }
                                                    });
                                                    ui.separator();
                                                    changed |= ui
                                                        .checkbox(
                                                            &mut vm.terminal_only,
                                                            "Terminal only (headless boot)",
                                                        )
                                                        .changed();
                                                });
                                        }
                                        VmSettingsPane::Hardware => {
                                            ui.label(
                                                egui::RichText::new("Hardware").size(16.0).strong(),
                                            );
                                            ui.add_space(8.0);
                                            egui::Frame::NONE
                                                .fill(p.card_bg)
                                                .stroke(Stroke::new(1.0_f32, p.border))
                                                .corner_radius(CornerRadius::same(10))
                                                .inner_margin(Margin::same(12))
                                                .show(ui, |ui| {
                                                    ui.horizontal(|ui| {
                                                        ui.label("CPU cores");
                                                        changed |= ui
                                                            .add(egui::Slider::new(
                                                                &mut vm.cpu_count,
                                                                1..=self.caps.host_cpus.max(1),
                                                            ))
                                                            .changed();
                                                    });
                                                    ui.horizontal(|ui| {
                                                        ui.label("Memory (MB)");
                                                        let max_ram = self
                                                            .caps
                                                            .host_ram_total_mb
                                                            .max(2048)
                                                            as u32;
                                                        changed |= ui
                                                            .add(
                                                                egui::Slider::new(
                                                                    &mut vm.memory_mb,
                                                                    512..=max_ram,
                                                                )
                                                                .step_by(256.0),
                                                            )
                                                            .changed();
                                                    });
                                                    ui.horizontal(|ui| {
                                                        ui.label("Disk limit (GB)");
                                                        changed |= ui
                                                            .add(egui::Slider::new(
                                                                &mut vm.disk_limit_gb,
                                                                4..=256,
                                                            ))
                                                            .changed();
                                                        if ui
                                                            .add_enabled(
                                                                !vm_active,
                                                                egui::Button::new("Apply Resize")
                                                                    .small(),
                                                            )
                                                            .on_hover_text(
                                                                "Grow the qcow2 disk image to this size (VM must be stopped)",
                                                            )
                                                            .clicked()
                                                        {
                                                            resize_disk_to = Some(vm.disk_limit_gb);
                                                        }
                                                    });
                                                    ui.separator();
                                                    changed |= ui
                                                        .checkbox(
                                                            &mut vm.gpu_acceleration,
                                                            "GPU acceleration (virgl)",
                                                        )
                                                        .changed();
                                                    changed |= ui
                                                        .checkbox(
                                                            &mut vm.nested_virtualization,
                                                            "Nested virtualization",
                                                        )
                                                        .changed();
                                                    changed |= ui
                                                        .checkbox(
                                                            &mut vm.speakers_enabled,
                                                            "Speakers",
                                                        )
                                                        .changed();
                                                    changed |= ui
                                                        .checkbox(
                                                            &mut vm.microphone_enabled,
                                                            "Microphone",
                                                        )
                                                        .changed();
                                                    ui.separator();
                                                    ui.horizontal(|ui| {
                                                        ui.label("Display");
                                                        if ui
                                                            .selectable_label(
                                                                vm.display_sizing
                                                                    == DisplaySizing::MatchWindow,
                                                                "Match the window",
                                                            )
                                                            .clicked()
                                                        {
                                                            vm.display_sizing =
                                                                DisplaySizing::MatchWindow;
                                                            changed = true;
                                                        }
                                                        if ui
                                                            .selectable_label(
                                                                vm.display_sizing
                                                                    == DisplaySizing::Fixed,
                                                                "Fixed",
                                                            )
                                                            .clicked()
                                                        {
                                                            vm.display_sizing =
                                                                DisplaySizing::Fixed;
                                                            changed = true;
                                                        }
                                                    });
                                                    if vm.display_sizing == DisplaySizing::Fixed {
                                                        ui.horizontal(|ui| {
                                                            ui.label(
                                                                "Resolution (640×480 – 7680×4320)",
                                                            );
                                                            changed |= ui
                                                                .add(
                                                                    egui::DragValue::new(
                                                                        &mut vm.display_width,
                                                                    )
                                                                    .range(640..=7680)
                                                                    .speed(8),
                                                                )
                                                                .changed();
                                                            ui.label("×");
                                                            changed |= ui
                                                                .add(
                                                                    egui::DragValue::new(
                                                                        &mut vm.display_height,
                                                                    )
                                                                    .range(480..=4320)
                                                                    .speed(8),
                                                                )
                                                                .changed();
                                                        });
                                                    }
                                                    ui.separator();
                                                    changed |= ui
                                                        .checkbox(
                                                            &mut vm.network_enabled,
                                                            "Network access",
                                                        )
                                                        .changed();
                                                    ui.label(
                                                        egui::RichText::new("Port Forwarding")
                                                            .size(12.0)
                                                            .strong()
                                                            .color(p.fg_secondary),
                                                    );
                                                    let mut rm_pf: Option<usize> = None;
                                                    for (pi, pf) in
                                                        vm.port_forwards.iter().enumerate()
                                                    {
                                                        ui.horizontal(|ui| {
                                                            ui.label(format!(
                                                                "{}: localhost:{} → VM:{}",
                                                                pf.label,
                                                                pf.host_port,
                                                                pf.guest_port
                                                            ));
                                                            if ui.small_button("Remove").clicked() {
                                                                rm_pf = Some(pi);
                                                            }
                                                        });
                                                    }
                                                    if let Some(pi) = rm_pf {
                                                        let removed = vm.port_forwards.remove(pi);
                                                        if removed.guest_port == 22
                                                            && removed.host_port == vm.ssh_host_port
                                                        {
                                                            vm.ssh_host_port = vm
                                                                .port_forwards
                                                                .iter()
                                                                .find(|f| f.guest_port == 22)
                                                                .map(|f| f.host_port)
                                                                .unwrap_or(0);
                                                        }
                                                        changed = true;
                                                    }
                                                    ui.horizontal(|ui| {
                                                        ui.add(
                                                            theme::text_input(
                                                                &mut self.new_pf_label,
                                                            )
                                                            .hint_text("Label")
                                                            .desired_width(100.0),
                                                        );
                                                        ui.add(
                                                            theme::text_input(
                                                                &mut self.new_pf_host,
                                                            )
                                                            .hint_text("Host port")
                                                            .desired_width(70.0),
                                                        );
                                                        ui.label("→");
                                                        ui.add(
                                                            theme::text_input(
                                                                &mut self.new_pf_guest,
                                                            )
                                                            .hint_text("VM port")
                                                            .desired_width(70.0),
                                                        );
                                                        if ui.small_button("Add Port").clicked() {
                                                            match (
                                                                self.new_pf_host.trim().parse::<u16>(),
                                                                self.new_pf_guest.trim().parse::<u16>(),
                                                            ) {
                                                                (Ok(hp), Ok(gp))
                                                                    if hp >= 1024 && gp > 0 =>
                                                                {
                                                                    if vm
                                                                        .port_forwards
                                                                        .iter()
                                                                        .any(|f| f.host_port == hp)
                                                                    {
                                                                        self.pf_error = Some(format!(
                                                                            "Host port {} is already forwarded on this VM.",
                                                                            hp
                                                                        ));
                                                                    } else {
                                                                        if gp == 22
                                                                            && vm.ssh_host_port == 0
                                                                        {
                                                                            vm.ssh_host_port = hp;
                                                                        }
                                                                        vm.port_forwards.push(
                                                                            PortForward {
                                                                                id: Uuid::new_v4()
                                                                                    .to_string(),
                                                                                label: if self
                                                                                    .new_pf_label
                                                                                    .trim()
                                                                                    .is_empty()
                                                                                {
                                                                                    format!(
                                                                                        "Port {}",
                                                                                        gp
                                                                                    )
                                                                                } else {
                                                                                    self.new_pf_label
                                                                                        .trim()
                                                                                        .to_string()
                                                                                },
                                                                                host_port: hp,
                                                                                guest_port: gp,
                                                                            },
                                                                        );
                                                                        self.new_pf_label.clear();
                                                                        self.pf_error = None;
                                                                        changed = true;
                                                                    }
                                                                }
                                                                _ => {
                                                                    self.pf_error = Some(
                                                                        "Enter host port 1024–65535 and VM port 1–65535."
                                                                            .into(),
                                                                    );
                                                                }
                                                            }
                                                        }
                                                    });
                                                    if let Some(err) = &self.pf_error {
                                                        ui.label(
                                                            egui::RichText::new(err)
                                                                .size(11.5)
                                                                .color(p.red),
                                                        );
                                                    }
                                                });
                                        }
                                        VmSettingsPane::Sharing => {
                                            ui.label(
                                                egui::RichText::new("Sharing").size(16.0).strong(),
                                            );
                                            ui.add_space(8.0);
                                            egui::Frame::NONE
                                                .fill(p.card_bg)
                                                .stroke(Stroke::new(1.0_f32, p.border))
                                                .corner_radius(CornerRadius::same(10))
                                                .inner_margin(Margin::same(12))
                                                .show(ui, |ui| {
                                                    ui.label(
                                                        egui::RichText::new("Shared Folders (9p)")
                                                            .strong(),
                                                    );
                                                    ui.label(
                                                        egui::RichText::new(
                                                            "Shared folders are exposed via virtio-9p (tags `vmstudio_0`, `vmstudio_1`, …) for mounting at /media/VMStudio inside Linux guests.",
                                                        )
                                                        .size(11.5)
                                                        .color(p.fg_secondary),
                                                    );
                                                    let mut rm_sf: Option<usize> = None;
                                                    for (si, sf) in
                                                        vm.shared_folders.iter().enumerate()
                                                    {
                                                        ui.horizontal(|ui| {
                                                            ui.label(format!(
                                                                "{} → {} ({})",
                                                                sf.name,
                                                                sf.host_path,
                                                                if sf.read_only {
                                                                    "Read Only"
                                                                } else {
                                                                    "Read & Write"
                                                                }
                                                            ));
                                                            if ui.small_button("Remove").clicked() {
                                                                rm_sf = Some(si);
                                                            }
                                                        });
                                                    }
                                                    if let Some(si) = rm_sf {
                                                        vm.shared_folders.remove(si);
                                                        changed = true;
                                                    }
                                                    ui.horizontal(|ui| {
                                                        ui.add(
                                                            theme::text_input(
                                                                &mut self.new_folder_name,
                                                            )
                                                            .hint_text("Name")
                                                            .desired_width(90.0),
                                                        );
                                                        ui.add(
                                                            theme::text_input(
                                                                &mut self.new_folder_path,
                                                            )
                                                            .hint_text("/host/folder")
                                                            .desired_width(180.0),
                                                        );
                                                        ui.checkbox(&mut self.new_folder_ro, "RO");
                                                        if ui.small_button("Add Folder…").clicked()
                                                            && !self
                                                                .new_folder_path
                                                                .trim()
                                                                .is_empty()
                                                        {
                                                            let nm = if self
                                                                .new_folder_name
                                                                .trim()
                                                                .is_empty()
                                                            {
                                                                "Shared".to_string()
                                                            } else {
                                                                self.new_folder_name
                                                                    .trim()
                                                                    .to_string()
                                                            };
                                                            vm.shared_folders.push(SharedFolder {
                                                                id: Uuid::new_v4().to_string(),
                                                                name: nm,
                                                                host_path: self
                                                                    .new_folder_path
                                                                    .trim()
                                                                    .to_string(),
                                                                read_only: self.new_folder_ro,
                                                            });
                                                            self.new_folder_name.clear();
                                                            self.new_folder_path.clear();
                                                            changed = true;
                                                        }
                                                    });
                                                });
                                        }
                                        VmSettingsPane::Snapshots => {
                                            ui.horizontal(|ui| {
                                                ui.label(
                                                    egui::RichText::new("Snapshots")
                                                        .size(16.0)
                                                        .strong(),
                                                );
                                                ui.with_layout(
                                                    egui::Layout::right_to_left(
                                                        egui::Align::Center,
                                                    ),
                                                    |ui| {
                                                        if ui.button("Take Snapshot…").clicked() {
                                                            ask_take_snap = true;
                                                        }
                                                    },
                                                );
                                            });
                                            ui.add_space(8.0);
                                            egui::Frame::NONE
                                                .fill(p.card_bg)
                                                .stroke(Stroke::new(1.0_f32, p.border))
                                                .corner_radius(CornerRadius::same(10))
                                                .inner_margin(Margin::same(12))
                                                .show(ui, |ui| {
                                                    if vm.snapshots.is_empty() {
                                                        ui.label(
                                                            egui::RichText::new(
                                                                "No snapshots yet.",
                                                            )
                                                            .color(p.fg_secondary),
                                                        );
                                                    } else {
                                                        for (si, snap) in
                                                            vm.snapshots.iter().enumerate()
                                                        {
                                                            if si > 0 {
                                                                ui.separator();
                                                            }
                                                            let tag = if snap.tag.is_empty() {
                                                                snap.name.clone()
                                                            } else {
                                                                snap.tag.clone()
                                                            };
                                                            ui.horizontal(|ui| {
                                                                ui.vertical(|ui| {
                                                                    ui.label(
                                                                        egui::RichText::new(
                                                                            &snap.name,
                                                                        )
                                                                        .strong(),
                                                                    );
                                                                    ui.label(
                                                                        egui::RichText::new(format!(
                                                                            "{} · {} · {}",
                                                                            snap.created_at.format(
                                                                                "%Y-%m-%d %H:%M"
                                                                            ),
                                                                            if snap.while_running {
                                                                                "Running"
                                                                            } else {
                                                                                "Shut down"
                                                                            },
                                                                            if snap.size_bytes == 0 {
                                                                                "Disk-only".into()
                                                                            } else {
                                                                                backend::format_bytes(
                                                                                    snap.size_bytes,
                                                                                )
                                                                            }
                                                                        ))
                                                                        .size(11.5)
                                                                        .color(p.fg_secondary),
                                                                    );
                                                                });
                                                                ui.with_layout(
                                                                    egui::Layout::right_to_left(
                                                                        egui::Align::Center,
                                                                    ),
                                                                    |ui| {
                                                                        if ui
                                                                            .small_button("Delete")
                                                                            .clicked()
                                                                        {
                                                                            delete_snap = Some((
                                                                                snap.id.clone(),
                                                                                snap.name.clone(),
                                                                                tag.clone(),
                                                                            ));
                                                                        }
                                                                        if ui
                                                                            .small_button("Revert")
                                                                            .clicked()
                                                                        {
                                                                            revert_snap = Some((
                                                                                snap.name.clone(),
                                                                                tag.clone(),
                                                                            ));
                                                                        }
                                                                    },
                                                                );
                                                            });
                                                        }
                                                    }
                                                });
                                        }
                                        VmSettingsPane::AiAgents => {
                                            ui.label(
                                                egui::RichText::new("AI Agents")
                                                    .size(16.0)
                                                    .strong(),
                                            );
                                            ui.add_space(8.0);
                                            egui::Frame::NONE
                                                .fill(p.card_bg)
                                                .stroke(Stroke::new(1.0_f32, p.border))
                                                .corner_radius(CornerRadius::same(10))
                                                .inner_margin(Margin::same(12))
                                                .show(ui, |ui| {
                                                    changed |= ui
                                                        .checkbox(
                                                            &mut vm.agent_control_enabled,
                                                            "Allow agent control of this VM",
                                                        )
                                                        .changed();
                                                    ui.separator();
                                                    ui.horizontal(|ui| {
                                                        ui.label(
                                                            egui::RichText::new(
                                                                "Coding agents on this PC can manage all VMs.",
                                                            )
                                                            .size(12.0)
                                                            .color(p.fg_secondary),
                                                        );
                                                        ui.with_layout(
                                                            egui::Layout::right_to_left(
                                                                egui::Align::Center,
                                                            ),
                                                            |ui| {
                                                                if ui
                                                                    .button(
                                                                        "Configure for All VMs…",
                                                                    )
                                                                    .clicked()
                                                                {
                                                                    open_global_agents = true;
                                                                }
                                                            },
                                                        );
                                                    });
                                                });
                                            ui.add_space(6.0);
                                            ui.label(
                                                egui::RichText::new(
                                                    "Connected agents can view this VM's screen, use keyboard and mouse, manage snapshots, and run commands inside it.",
                                                )
                                                .size(11.5)
                                                .color(p.fg_secondary),
                                            );
                                        }
                                    }
                                });
                        },
                    );
                });
            });

        if changed {
            self.persist();
        }
        if browse_iso {
            self.pick_iso_async(ctx, IsoPickTarget::VmSettings(target_id.clone()));
        }
        if let Some(new_gb) = resize_disk_to {
            let vm = self.store.vms[vm_idx].clone();
            let caps = self.caps.clone();
            self.busy_status = Some(format!("Resizing {} disk to {} GB…", vm.name, new_gb));
            self.spawn_bg(ctx, move |tx| {
                let result = backend::resize_disk_image(&caps, &vm, new_gb);
                let _ = tx.send(BgEvent::VmDiskResized {
                    vm_id: vm.id,
                    new_gb,
                    result,
                });
            });
        }
        if open_global_agents {
            self.app_settings_pane = AppSettingsPane::AiAgents;
            self.show_app_settings = true;
        }
        if ask_take_snap {
            let count = self.store.vms[vm_idx].snapshots.len() + 1;
            self.snapshot_name_input = format!("Snapshot {}", count);
            self.snapshot_modal_error = None;
            self.snapshot_modal_vm_id = Some(target_id.clone());
        }
        if let Some((sname, tag)) = revert_snap {
            let vm = self.store.vms[vm_idx].clone();
            let caps = self.caps.clone();
            self.busy_status = Some(format!("Reverting \"{}\"…", vm.name));
            self.spawn_bg(ctx, move |tx| {
                let result = backend::revert_qcow2_snapshot(&caps, &vm, &tag);
                let _ = tx.send(BgEvent::VmSnapshotReverted {
                    vm_name: vm.name,
                    snap_name: sname,
                    result,
                });
            });
        }
        if let Some((snap_id, sname, tag)) = delete_snap {
            let vm = self.store.vms[vm_idx].clone();
            let caps = self.caps.clone();
            self.busy_status = Some(format!("Deleting snapshot \"{}\"…", sname));
            self.spawn_bg(ctx, move |tx| {
                let result = backend::delete_qcow2_snapshot(&caps, &vm, &tag);
                let _ = tx.send(BgEvent::VmSnapshotDeleted {
                    vm_id: vm.id,
                    snap_id,
                    snap_name: sname,
                    result,
                });
            });
        }
        if !open {
            self.vm_settings_target_id = None;
            self.pf_error = None;
        }
    }

    // ========================================================================
    // NEW VIRTUAL MACHINE MODAL
    // ========================================================================
    fn draw_new_vm_modal(&mut self, ctx: &egui::Context, p: Palette) {
        if !self.show_new_vm {
            return;
        }
        let mut open = self.show_new_vm;
        let mut do_create = false;
        let mut cancel_clicked = false;
        let mut browse_iso = false;

        egui::Window::new("New Virtual Machine")
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .default_size([540.0, 540.0])
            .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
            .show(ctx, |ui| {
                egui::ScrollArea::vertical()
                    .id_salt("new_vm_modal_scroll")
                    .max_height(480.0)
                    .show(ui, |ui| {
                        egui::Frame::NONE
                            .fill(p.card_bg)
                            .stroke(Stroke::new(1.0_f32, p.border))
                            .corner_radius(CornerRadius::same(10))
                            .inner_margin(Margin::same(12))
                            .show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                ui.horizontal(|ui| {
                                    ui.label("System");
                                    ui.with_layout(
                                        egui::Layout::right_to_left(egui::Align::Center),
                                        |ui| {
                                            egui::ComboBox::from_id_salt("new_vm_os")
                                                .selected_text(self.new_vm.guest.label())
                                                .show_ui(ui, |ui| {
                                                    for &g in GuestOs::all() {
                                                        if ui
                                                            .selectable_label(
                                                                self.new_vm.guest == g,
                                                                g.label(),
                                                            )
                                                            .clicked()
                                                        {
                                                            self.new_vm.guest = g;
                                                            let (c, r, d) = g.default_hardware();
                                                            self.new_vm.cpu_count =
                                                                c.min(self.caps.host_cpus.max(1));
                                                            self.new_vm.memory_mb = r.min(
                                                                self.caps.host_ram_total_mb.max(1024)
                                                                    as u32,
                                                            );
                                                            self.new_vm.disk_limit_gb = d;
                                                            self.new_vm.gpu_acceleration =
                                                                !g.is_windows();
                                                            if self.new_vm.iso_path.is_empty() {
                                                                self.new_vm.name =
                                                                    g.label().to_string();
                                                            }
                                                        }
                                                    }
                                                });
                                        },
                                    );
                                });
                                ui.separator();
                                ui.horizontal(|ui| {
                                    ui.label("ISO Image");
                                    ui.with_layout(
                                        egui::Layout::right_to_left(egui::Align::Center),
                                        |ui| {
                                            if ui.button("Choose ISO…").clicked() {
                                                browse_iso = true;
                                            }
                                            ui.add(
                                                theme::text_input(
                                                    &mut self.new_vm.iso_path,
                                                )
                                                .hint_text("Any Linux or Windows .iso")
                                                .desired_width(250.0),
                                            );
                                        },
                                    );
                                });
                                let iso_trimmed = self.new_vm.iso_path.trim();
                                if !iso_trimmed.is_empty() {
                                    if self.new_vm.iso_size_cache.0 != iso_trimmed {
                                        self.new_vm.iso_size_cache = (
                                            iso_trimmed.to_string(),
                                            backend::disk_file_size(iso_trimmed),
                                        );
                                    }
                                    if let Some(sz) = self.new_vm.iso_size_cache.1 {
                                        ui.label(
                                            egui::RichText::new(format!(
                                                "ISO ready ({}) — VM will boot directly from this image.",
                                                backend::format_bytes(sz)
                                            ))
                                            .size(11.5)
                                            .color(p.green),
                                        );
                                    } else {
                                        ui.label(
                                            egui::RichText::new("ISO file not found at that path.")
                                                .size(11.5)
                                                .color(p.orange),
                                        );
                                    }
                                }
                                if !self.local_isos.is_empty() {
                                    ui.add_space(4.0);
                                    ui.horizontal_wrapped(|ui| {
                                        ui.label(
                                            egui::RichText::new("Detected:")
                                                .size(11.5)
                                                .color(p.fg_secondary),
                                        );
                                        let isos = self.local_isos.clone();
                                        for iso in isos.iter().take(4) {
                                            let selected = self.new_vm.iso_path == iso.path;
                                            let label = format!(
                                                "{} ({})",
                                                iso.name,
                                                backend::format_bytes(iso.size_bytes)
                                            );
                                            if ui.selectable_label(selected, label).clicked() {
                                                self.new_vm.apply_iso(
                                                    iso.path.clone(),
                                                    self.caps.host_cpus,
                                                    self.caps.host_ram_total_mb,
                                                );
                                            }
                                        }
                                    });
                                }
                                ui.separator();
                                ui.horizontal(|ui| {
                                    ui.label("Name");
                                    ui.with_layout(
                                        egui::Layout::right_to_left(egui::Align::Center),
                                        |ui| {
                                            if ui
                                                .add(
                                                    theme::text_input(
                                                        &mut self.new_vm.name,
                                                    )
                                                    .desired_width(280.0),
                                                )
                                                .changed()
                                            {
                                                self.new_vm.error = None;
                                            }
                                        },
                                    );
                                });
                                ui.horizontal(|ui| {
                                    ui.label("SSH User");
                                    ui.with_layout(
                                        egui::Layout::right_to_left(egui::Align::Center),
                                        |ui| {
                                            ui.add(
                                                theme::text_input(
                                                    &mut self.new_vm.account_user,
                                                )
                                                .hint_text("Used for SSH exec fallback")
                                                .desired_width(280.0),
                                            );
                                        },
                                    );
                                });
                            });

                        ui.add_space(10.0);
                        ui.label(
                            egui::RichText::new("Hardware")
                                .size(12.0)
                                .strong()
                                .color(p.fg_secondary),
                        );
                        egui::Frame::NONE
                            .fill(p.card_bg)
                            .stroke(Stroke::new(1.0_f32, p.border))
                            .corner_radius(CornerRadius::same(10))
                            .inner_margin(Margin::same(12))
                            .show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                ui.horizontal(|ui| {
                                    ui.label(format!("CPU cores (max {})", self.caps.host_cpus));
                                    ui.add(egui::Slider::new(
                                        &mut self.new_vm.cpu_count,
                                        1..=self.caps.host_cpus.max(1),
                                    ));
                                });
                                ui.horizontal(|ui| {
                                    ui.label("RAM (MB)");
                                    let max_ram = self.caps.host_ram_total_mb.max(2048) as u32;
                                    ui.add(
                                        egui::Slider::new(&mut self.new_vm.memory_mb, 512..=max_ram)
                                            .step_by(256.0),
                                    );
                                });
                                ui.horizontal(|ui| {
                                    ui.label("Disk limit (GB)");
                                    ui.add(egui::Slider::new(
                                        &mut self.new_vm.disk_limit_gb,
                                        4..=256,
                                    ));
                                });
                                ui.checkbox(&mut self.new_vm.gpu_acceleration, "GPU acceleration");
                                ui.checkbox(
                                    &mut self.new_vm.agent_control,
                                    "Allow AI agent control of this VM",
                                );
                            });

                        if let Some(err) = &self.new_vm.error {
                            ui.add_space(6.0);
                            ui.label(egui::RichText::new(err).size(12.0).color(p.red));
                        }
                    });

                ui.add_space(10.0);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui
                        .add(
                            egui::Button::new(egui::RichText::new("Create").color(Color32::WHITE))
                                .fill(p.accent),
                        )
                        .clicked()
                    {
                        do_create = true;
                    }
                    if ui.button("Cancel").clicked() {
                        cancel_clicked = true;
                    }
                });
            });

        if browse_iso {
            self.pick_iso_async(ctx, IsoPickTarget::NewVm);
        }
        if cancel_clicked {
            open = false;
        }
        if do_create {
            if self.new_vm.name.trim().is_empty() {
                self.new_vm.error = Some("Enter a name for the virtual machine.".into());
            } else {
                let name = self.new_vm.name.trim().to_string();
                let slug: String = name
                    .to_lowercase()
                    .chars()
                    .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
                    .collect();
                let id = format!(
                    "vm-{}-{}",
                    slug.trim_matches('-'),
                    &Uuid::new_v4().to_string()[..6]
                );
                let loc = self
                    .store
                    .locations
                    .first()
                    .cloned()
                    .unwrap_or_else(|| self.caps.data_dir.join("VMs").to_string_lossy().to_string());
                let disk_path = Path::new(&loc)
                    .join(format!("{}.qcow2", id))
                    .to_string_lossy()
                    .to_string();
                let ssh_port = backend::next_free_ssh_port(&self.store.vms);

                let vm = VmConfig {
                    id: id.clone(),
                    name: name.clone(),
                    guest: self.new_vm.guest,
                    location: loc,
                    disk_path,
                    iso_path: self.new_vm.iso_path.trim().to_string(),
                    cpu_count: self.new_vm.cpu_count,
                    memory_mb: self.new_vm.memory_mb,
                    disk_limit_gb: self.new_vm.disk_limit_gb,
                    gpu_acceleration: self.new_vm.gpu_acceleration,
                    nested_virtualization: false,
                    speakers_enabled: true,
                    microphone_enabled: false,
                    network_enabled: true,
                    terminal_only: self.new_vm.iso_path.trim().is_empty()
                        && (self.new_vm.guest == GuestOs::AlpineLinux
                            || self.new_vm.guest == GuestOs::UbuntuServer),
                    display_sizing: DisplaySizing::MatchWindow,
                    display_width: 1280,
                    display_height: 800,
                    account_user: if self.new_vm.account_user.trim().is_empty() {
                        "developer".to_string()
                    } else {
                        self.new_vm.account_user.trim().to_string()
                    },
                    ssh_host_port: ssh_port,
                    agent_control_enabled: self.new_vm.agent_control,
                    shared_folders: vec![],
                    port_forwards: vec![PortForward {
                        id: Uuid::new_v4().to_string(),
                        label: "SSH (Agent Exec)".to_string(),
                        host_port: ssh_port,
                        guest_port: 22,
                    }],
                    snapshots: vec![],
                    created_at: Utc::now(),
                    last_started_at: None,
                };

                let caps = self.caps.clone();
                let vm_for_disk = vm.clone();
                let vm_name = name.clone();
                self.busy_status = Some(format!("Creating disk for \"{}\"…", name));
                self.store.vms.push(vm);
                self.selected_vm_id = Some(id);
                self.persist();
                self.spawn_bg(ctx, move |tx| {
                    let result = backend::create_disk_image(&caps, &vm_for_disk);
                    let _ = tx.send(BgEvent::VmDiskCreated { vm_name, result });
                });
                open = false;
            }
        }
        self.show_new_vm = open;
    }

    // ========================================================================
    // AUXILIARY MODALS (Snapshot, Add Computer, Container Gallery)
    // ========================================================================
    fn draw_auxiliary_modals(&mut self, ctx: &egui::Context, p: Palette) {
        // Take Snapshot Modal
        if let Some(vm_id) = self.snapshot_modal_vm_id.clone() {
            let mut open = true;
            let mut do_snap = false;
            let mut cancel_snap = false;
            egui::Window::new("Take Snapshot")
                .open(&mut open)
                .collapsible(false)
                .resizable(false)
                .fixed_size([400.0, 175.0])
                .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
                .show(ctx, |ui| {
                    ui.label("Enter a name for the snapshot.");
                    ui.add_space(6.0);
                    if ui
                        .add(
                            theme::text_input(&mut self.snapshot_name_input)
                                .desired_width(f32::INFINITY),
                        )
                        .changed()
                    {
                        self.snapshot_modal_error = None;
                    }
                    if let Some(err) = &self.snapshot_modal_error {
                        ui.label(egui::RichText::new(err).size(11.5).color(p.red));
                    }
                    ui.add_space(12.0);
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui
                            .add(
                                egui::Button::new(
                                    egui::RichText::new("Take Snapshot").color(Color32::WHITE),
                                )
                                .fill(p.accent),
                            )
                            .clicked()
                        {
                            do_snap = true;
                        }
                        if ui.button("Cancel").clicked() {
                            cancel_snap = true;
                        }
                    });
                });
            if cancel_snap {
                open = false;
            }
            if do_snap {
                if self.snapshot_name_input.trim().is_empty() {
                    self.snapshot_modal_error = Some("Enter a snapshot name.".into());
                } else {
                    let name = self.snapshot_name_input.trim().to_string();
                    self.take_snapshot(ctx, &vm_id, &name);
                    open = false;
                }
            }
            if !open {
                self.snapshot_modal_vm_id = None;
                self.snapshot_modal_error = None;
            }
        }

        // Add Computer Modal
        if self.show_add_computer {
            let mut open = self.show_add_computer;
            let mut do_add = false;
            let mut cancel_add = false;
            egui::Window::new("Add Computer")
                .open(&mut open)
                .collapsible(false)
                .resizable(false)
                .default_size([480.0, 390.0])
                .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
                .show(ctx, |ui| {
                    ui.horizontal(|ui| {
                        ui.label("Connect through");
                        egui::ComboBox::from_id_salt("remote_transport")
                            .selected_text(self.new_computer.transport.label())
                            .show_ui(ui, |ui| {
                                for t in [
                                    RemoteTransport::DirectSsh,
                                    RemoteTransport::Tailscale,
                                    RemoteTransport::CloudflareTunnel,
                                ] {
                                    if ui
                                        .selectable_label(
                                            self.new_computer.transport == t,
                                            t.label(),
                                        )
                                        .clicked()
                                    {
                                        self.new_computer.transport = t;
                                    }
                                }
                            });
                    });
                    if self.new_computer.transport == RemoteTransport::CloudflareTunnel {
                        ui.label(
                            egui::RichText::new(
                                "Uses `cloudflared access ssh --hostname <address>` as SSH ProxyCommand.",
                            )
                            .size(11.0)
                            .color(p.fg_secondary),
                        );
                    }
                    ui.horizontal(|ui| {
                        ui.label("Name");
                        ui.add(
                            theme::text_input(&mut self.new_computer.name)
                                .hint_text("Studio Workstation")
                                .desired_width(270.0),
                        );
                    });
                    ui.horizontal(|ui| {
                        ui.label("Address");
                        if ui
                            .add(
                                theme::text_input(&mut self.new_computer.address)
                                    .hint_text("192.168.1.20 or ssh.example.com")
                                    .desired_width(270.0),
                            )
                            .changed()
                        {
                            self.new_computer.error = None;
                        }
                    });
                    ui.horizontal(|ui| {
                        ui.label("User name");
                        ui.add(
                            theme::text_input(&mut self.new_computer.username)
                                .desired_width(140.0),
                        );
                        ui.label("Port");
                        ui.add(
                            theme::text_input(&mut self.new_computer.port)
                                .desired_width(60.0),
                        );
                    });
                    ui.checkbox(&mut self.new_computer.use_ssh_key, "Sign in with SSH key");
                    if self.new_computer.use_ssh_key {
                        ui.horizontal(|ui| {
                            ui.label("Key path");
                            ui.add(
                                theme::text_input(&mut self.new_computer.key_path)
                                    .hint_text("Optional (defaults to ~/.ssh/id_*)")
                                    .desired_width(270.0),
                            );
                        });
                    }
                    if let Some(err) = &self.new_computer.error {
                        ui.label(egui::RichText::new(err).size(11.5).color(p.red));
                    }
                    ui.add_space(12.0);
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui
                            .add(
                                egui::Button::new(egui::RichText::new("Add").color(Color32::WHITE))
                                    .fill(p.accent),
                            )
                            .clicked()
                        {
                            do_add = true;
                        }
                        if ui.button("Cancel").clicked() {
                            cancel_add = true;
                        }
                    });
                });
            if cancel_add {
                open = false;
            }
            if do_add {
                let port_opt = self
                    .new_computer
                    .port
                    .trim()
                    .parse::<u16>()
                    .ok()
                    .filter(|&p| p > 0);
                if self.new_computer.address.trim().is_empty() {
                    self.new_computer.error = Some("Enter a hostname or IP address.".into());
                } else if let Some(port) = port_opt {
                    let comp = RemoteComputer {
                        id: Uuid::new_v4().to_string(),
                        name: if self.new_computer.name.trim().is_empty() {
                            self.new_computer.address.trim().to_string()
                        } else {
                            self.new_computer.name.trim().to_string()
                        },
                        address: self.new_computer.address.trim().to_string(),
                        port,
                        username: self.new_computer.username.trim().to_string(),
                        transport: self.new_computer.transport,
                        use_ssh_key: self.new_computer.use_ssh_key,
                        key_path: self.new_computer.key_path.trim().to_string(),
                        state: RemoteConnectionState::Disconnected,
                        host_info: None,
                        last_connected: None,
                    };
                    self.store.remote_computers.push(comp);
                    self.persist();
                    open = false;
                } else {
                    self.new_computer.error = Some("Enter a valid port (1–65535).".into());
                }
            }
            self.show_add_computer = open;
        }

        // New Container Gallery Modal
        if self.show_container_gallery {
            let mut open = self.show_container_gallery;
            let mut run_spec: Option<(String, Option<u16>, Option<u16>)> = None;
            let creating_now = self.container_creating.is_some();

            egui::Window::new("New Container")
                .open(&mut open)
                .collapsible(false)
                .resizable(true)
                .default_size([660.0, 500.0])
                .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
                .show(ctx, |ui| {
                    if let Some(creating_img) = &self.container_creating {
                        egui::Frame::NONE
                            .fill(p.accent_soft)
                            .stroke(Stroke::new(1.0_f32, p.accent))
                            .corner_radius(CornerRadius::same(8))
                            .inner_margin(Margin::symmetric(12, 8))
                            .show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                ui.horizontal(|ui| {
                                    ui.spinner();
                                    ui.label(
                                        egui::RichText::new(format!(
                                            "Pulling & starting {}… (you can keep using VM Studio)",
                                            creating_img
                                        ))
                                        .size(12.5)
                                        .color(p.fg),
                                    );
                                });
                            });
                        ui.add_space(8.0);
                    }
                    if let Some(err) = &self.container_create_error {
                        egui::Frame::NONE
                            .fill(Color32::from_rgba_unmultiplied(255, 69, 58, 28))
                            .stroke(Stroke::new(1.0_f32, p.red))
                            .corner_radius(CornerRadius::same(8))
                            .inner_margin(Margin::symmetric(12, 8))
                            .show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                ui.label(egui::RichText::new(err).size(12.0).color(p.red));
                            });
                        ui.add_space(8.0);
                    }

                    egui::Frame::NONE
                        .fill(p.capsule_fill)
                        .corner_radius(CornerRadius::same(18))
                        .inner_margin(Margin::symmetric(12, 6))
                        .show(ui, |ui| {
                            if ui
                                .add(
                                    theme::text_input(&mut self.gallery_search)
                                        .frame(false)
                                        .hint_text(
                                            "Search gallery or enter any image (e.g. alpine:latest, mongo:7)",
                                        )
                                        .desired_width(f32::INFINITY),
                                )
                                .changed()
                            {
                                self.container_create_error = None;
                            }
                        });
                    ui.add_space(8.0);

                    let raw_q = self.gallery_search.trim().to_string();
                    if !raw_q.is_empty() {
                        egui::Frame::NONE
                            .fill(p.card_bg)
                            .stroke(Stroke::new(1.0_f32, p.accent))
                            .corner_radius(CornerRadius::same(8))
                            .inner_margin(Margin::same(10))
                            .show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    ui.label(
                                        egui::RichText::new(format!("Custom image: {}", raw_q))
                                            .strong(),
                                    );
                                    ui.with_layout(
                                        egui::Layout::right_to_left(egui::Align::Center),
                                        |ui| {
                                            if ui
                                                .add_enabled(
                                                    !creating_now,
                                                    egui::Button::new(
                                                        egui::RichText::new("Pull & Run")
                                                            .color(Color32::WHITE),
                                                    )
                                                    .fill(p.accent)
                                                    .min_size(Vec2::new(92.0, 32.0)),
                                                )
                                                .clicked()
                                            {
                                                let hp =
                                                    self.gallery_host_port.trim().parse::<u16>().ok();
                                                let cp = self
                                                    .gallery_container_port
                                                    .trim()
                                                    .parse::<u16>()
                                                    .ok();
                                                run_spec = Some((raw_q.clone(), hp, cp));
                                            }
                                            ui.add(
                                                theme::text_input(
                                                    &mut self.gallery_container_port,
                                                )
                                                .hint_text("Container port")
                                                .desired_width(96.0),
                                            );
                                            ui.label(":");
                                            ui.add(
                                                theme::text_input(
                                                    &mut self.gallery_host_port,
                                                )
                                                .hint_text("Host port")
                                                .desired_width(80.0),
                                            );
                                        },
                                    );
                                });
                            });
                        ui.add_space(8.0);
                    }

                    let q = raw_q.to_lowercase();
                    egui::ScrollArea::vertical()
                        .id_salt("container_gallery_scroll")
                        .show(ui, |ui| {
                            for img in GALLERY_IMAGES {
                                if !q.is_empty()
                                    && !img.name.contains(&q)
                                    && !img.description.to_lowercase().contains(&q)
                                {
                                    continue;
                                }
                                egui::Frame::NONE
                                    .fill(p.card_bg)
                                    .stroke(Stroke::new(1.0_f32, p.border))
                                    .corner_radius(CornerRadius::same(8))
                                    .inner_margin(Margin::same(10))
                                    .show(ui, |ui| {
                                        ui.horizontal(|ui| {
                                            let col = Color32::from_rgb(
                                                img.tint[0],
                                                img.tint[1],
                                                img.tint[2],
                                            );
                                            let (rect, _) = ui.allocate_exact_size(
                                                Vec2::splat(34.0),
                                                egui::Sense::hover(),
                                            );
                                            ui.painter().rect_filled(
                                                rect,
                                                CornerRadius::same(6),
                                                col,
                                            );
                                            ui.painter().text(
                                                rect.center(),
                                                egui::Align2::CENTER_CENTER,
                                                img.glyph,
                                                egui::FontId::proportional(14.0),
                                                Color32::WHITE,
                                            );

                                            ui.vertical(|ui| {
                                                ui.horizontal(|ui| {
                                                    ui.label(
                                                        egui::RichText::new(format!(
                                                            "{}:{}",
                                                            img.name, img.tag
                                                        ))
                                                        .strong(),
                                                    );
                                                    theme::pill_badge(
                                                        ui,
                                                        img.publisher,
                                                        p.accent,
                                                        p.accent_soft,
                                                    );
                                                    for arch in img.archs {
                                                        theme::pill_badge(
                                                            ui,
                                                            arch,
                                                            p.fg_secondary,
                                                            p.capsule_fill,
                                                        );
                                                    }
                                                });
                                                ui.label(
                                                    egui::RichText::new(img.description)
                                                        .size(12.0)
                                                        .color(p.fg_secondary),
                                                );
                                            });

                                            ui.with_layout(
                                                egui::Layout::right_to_left(egui::Align::Center),
                                                |ui| {
                                                    if ui
                                                        .add_enabled(
                                                            !creating_now,
                                                            egui::Button::new(
                                                                egui::RichText::new("Create")
                                                                    .color(Color32::WHITE),
                                                            )
                                                            .fill(p.accent)
                                                            .min_size(Vec2::new(78.0, 30.0)),
                                                        )
                                                        .clicked()
                                                    {
                                                        let cp = if img.default_port > 0 {
                                                            Some(img.default_port)
                                                        } else {
                                                            None
                                                        };
                                                        let hp = cp.map(|port| {
                                                            if port < 1024 {
                                                                port + 8000
                                                            } else {
                                                                port
                                                            }
                                                        });
                                                        run_spec = Some((
                                                            format!("{}:{}", img.name, img.tag),
                                                            hp,
                                                            cp,
                                                        ));
                                                    }
                                                },
                                            );
                                        });
                                    });
                                ui.add_space(6.0);
                            }
                        });
                });

            if let Some((image_ref, hp, cp)) = run_spec {
                self.container_creating = Some(image_ref.clone());
                self.container_create_error = None;
                self.busy_status = Some(format!("Starting container {}…", image_ref));
                let caps = self.caps.clone();
                let pref = self.store.containers.engine;
                let cpu_lim = Some(self.store.containers.cpu_limit);
                let mem_lim = Some(self.store.containers.memory_limit_gb);
                self.spawn_bg(ctx, move |tx| {
                    let result = backend::container_run(
                        &caps, pref, &image_ref, None, hp, cp, cpu_lim, mem_lim,
                    );
                    let _ = tx.send(BgEvent::ContainerRunDone {
                        image: image_ref,
                        result,
                    });
                });
            }
            if !open {
                self.container_create_error = None;
            }
            self.show_container_gallery = open;
        }
    }
}

impl eframe::App for VmStudioApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.handle_screenshot_mode(ctx);
        if self.screenshot_done {
            return;
        }

        if !self.initial_bg_scans_triggered {
            self.initial_bg_scans_triggered = true;
            self.refresh_coding_agents_async(ctx);
            self.refresh_local_isos_async(ctx);
        }

        self.drain_bg_events(ctx);
        self.handle_shortcuts(ctx);
        self.poll_external_changes();
        self.tracker.sync(&self.store.vms);

        let p = if self.applied_dark_mode != Some(self.store.dark_mode) {
            let palette = theme::apply_theme(ctx, self.store.dark_mode);
            self.applied_dark_mode = Some(self.store.dark_mode);
            self.cached_palette = palette;
            palette
        } else {
            self.cached_palette
        };

        self.draw_headerbar(ctx, p);
        self.draw_footer(ctx, p);

        egui::CentralPanel::default()
            .frame(egui::Frame::NONE.fill(p.window_bg))
            .show(ctx, |ui| match self.section {
                MainSection::Machines => self.draw_machines_section(ctx, ui, p),
                MainSection::Remote => self.draw_remote_section(ctx, ui, p),
                MainSection::Containers => self.draw_containers_section(ctx, ui, p),
                MainSection::Hub => self.draw_hub_section(ctx, ui, p),
            });

        self.draw_app_settings_modal(ctx, p);
        self.draw_vm_settings_modal(ctx, p);
        self.draw_new_vm_modal(ctx, p);
        self.draw_auxiliary_modals(ctx, p);

        let viewing_live_container = self.section == MainSection::Containers
            && self.containers_sidebar_open
            && self
                .selected_container_id
                .as_deref()
                .and_then(|id| self.containers.iter().find(|c| c.id == id))
                .map(|c| c.running && !c.paused)
                .unwrap_or(false);

        if self
            .store
            .vms
            .iter()
            .any(|v| self.tracker.phase(&v.id).is_active())
            || self.busy_status.is_some()
            || !self.running_script_ids.is_empty()
            || viewing_live_container
        {
            ctx.request_repaint_after(Duration::from_millis(500));
        }
    }
}
