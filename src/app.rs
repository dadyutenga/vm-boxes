use crate::agents::{self, AgentInstallStatus, CodingAgentEntry};
use crate::backend::{self, VmRuntimeTracker};
use crate::models::{
    AgentActivityEvent, ContainerItem, DisplaySizing, GuestOs, HostCapabilities, HostScriptsPolicy,
    HubColor, HubScript, LibraryStore, MainSection, PortForward, RemoteComputer,
    RemoteConnectionState, RemoteTransport, ScriptLanguage, ScriptRunStatus, SharedFolder,
    VmConfig, VmPhase, VmSnapshot, GALLERY_IMAGES,
};
use crate::theme::{self, Palette, PaneTint};
use chrono::Utc;
use eframe::egui::{self, Color32, CornerRadius, Margin, Pos2, Stroke, StrokeKind, Ui, Vec2};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AppSettingsPane {
    VirtualMachines,
    Containers,
    Locations,
    BaseOs,
    AiAgents,
    RemoteControl,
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
            AppSettingsPane::RemoteControl,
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
            AppSettingsPane::RemoteControl => "Remote Control",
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
            AppSettingsPane::RemoteControl => PaneTint::Green,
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
            AppSettingsPane::RemoteControl => "R",
            AppSettingsPane::About => "i",
        }
    }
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

struct NewVmDraft {
    name: String,
    guest: GuestOs,
    iso_path: String,
    account_user: String,
    account_password: String,
    cpu_count: u32,
    memory_mb: u32,
    disk_limit_gb: u32,
    gpu_acceleration: bool,
    agent_control: bool,
}

impl NewVmDraft {
    fn new(host_cpus: u32, host_ram_mb: u64) -> Self {
        let guest = GuestOs::LinuxCustomIso;
        let (c, r, d) = guest.default_hardware();
        Self {
            name: "Linux VM".to_string(),
            guest,
            iso_path: String::new(),
            account_user: "developer".to_string(),
            account_password: String::new(),
            cpu_count: c.min(host_cpus.max(1)),
            memory_mb: r.min(host_ram_mb.max(1024) as u32),
            disk_limit_gb: d,
            gpu_acceleration: true,
            agent_control: true,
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
        }
    }
}

fn whoami_fallback() -> String {
    std::env::var("USER").unwrap_or_else(|_| "user".to_string())
}

pub struct VmStudioApp {
    caps: HostCapabilities,
    store: LibraryStore,
    last_library_mtime: Option<SystemTime>,
    last_library_poll: Instant,

    tracker: VmRuntimeTracker,
    section: MainSection,
    selected_vm_id: Option<String>,
    open_console_vm_id: Option<String>,
    console_cmd_input: String,
    console_cmd_output: String,
    console_type_input: String,
    vm_screen_texture: Option<egui::TextureHandle>,
    vm_screen_size: [u32; 2],
    last_screen_refresh: Instant,
    vm_show_logs_tab: bool,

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
    show_container_gallery: bool,
    gallery_search: String,
    gallery_custom_image: String,

    // Settings inline inputs
    new_location_input: String,
    new_folder_name: String,
    new_folder_path: String,
    new_folder_ro: bool,
    new_pf_label: String,
    new_pf_host: String,
    new_pf_guest: String,

    // Containers section
    containers_sidebar_open: bool,
    containers: Vec<ContainerItem>,
    containers_error: Option<String>,
    selected_container_id: Option<String>,
    container_logs_text: String,
    last_containers_refresh: Instant,

    // Hub section
    hub_sidebar_open: bool,
    hub_editing: bool,
    selected_script_id: Option<String>,

    // Agents state & discovered ISOs
    coding_agents: Vec<CodingAgentEntry>,
    recent_activity: Vec<AgentActivityEvent>,
    last_activity_poll: Instant,
    local_isos: Vec<backend::LocalIsoInfo>,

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
        let store = backend::load_library(&caps);
        let last_library_mtime = backend::library_mtime(&caps.data_dir);
        let selected_vm_id = store.vms.first().map(|v| v.id.clone());
        let selected_script_id = store.scripts.first().map(|s| s.id.clone());
        let coding_agents = agents::detect_coding_agents(&caps.exe_path);
        let recent_activity = backend::load_recent_activity(&caps.data_dir, 25);
        let local_isos = backend::discover_local_isos(&caps.data_dir);
        let mut tracker = VmRuntimeTracker::new(caps.data_dir.clone());
        tracker.sync(&store.vms);

        let new_vm = NewVmDraft::new(caps.host_cpus, caps.host_ram_total_mb);

        let (section, show_app_settings, app_settings_pane, vm_settings_target_id, show_new_vm) =
            match initial_view.as_deref() {
                Some("remote") => (MainSection::Remote, false, AppSettingsPane::AiAgents, None, false),
                Some("containers") => (MainSection::Containers, false, AppSettingsPane::AiAgents, None, false),
                Some("hub") => (MainSection::Hub, false, AppSettingsPane::AiAgents, None, false),
                Some("settings") => (MainSection::Machines, true, AppSettingsPane::AiAgents, None, false),
                Some("base-os") => (MainSection::Machines, true, AppSettingsPane::BaseOs, None, false),
                Some("new-vm") => (MainSection::Machines, false, AppSettingsPane::AiAgents, None, true),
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
            tracker,
            section,
            selected_vm_id,
            open_console_vm_id: None,
            console_cmd_input: "uname -a && uptime".to_string(),
            console_cmd_output: String::new(),
            console_type_input: String::new(),
            vm_screen_texture: None,
            vm_screen_size: [0, 0],
            last_screen_refresh: Instant::now() - Duration::from_secs(10),
            vm_show_logs_tab: false,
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
            show_container_gallery: false,
            gallery_search: String::new(),
            gallery_custom_image: String::new(),
            new_location_input: String::new(),
            new_folder_name: String::new(),
            new_folder_path: String::new(),
            new_folder_ro: false,
            new_pf_label: String::new(),
            new_pf_host: "8080".to_string(),
            new_pf_guest: "80".to_string(),
            containers_sidebar_open: true,
            containers: Vec::new(),
            containers_error: None,
            selected_container_id: None,
            container_logs_text: String::new(),
            last_containers_refresh: Instant::now() - Duration::from_secs(30),
            hub_sidebar_open: true,
            hub_editing: false,
            selected_script_id,
            coding_agents,
            recent_activity,
            last_activity_poll: Instant::now(),
            local_isos,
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
        self.toast = Some((msg.into(), is_error, Instant::now()));
    }

    fn poll_external_changes(&mut self) {
        // Reload library if an AI agent via MCP/CLI updated library.json
        if self.last_library_poll.elapsed() >= Duration::from_millis(600) {
            self.last_library_poll = Instant::now();
            let current_mtime = backend::library_mtime(&self.caps.data_dir);
            if current_mtime.is_some() && current_mtime != self.last_library_mtime {
                self.store = backend::load_library(&self.caps);
                self.last_library_mtime = current_mtime;
            }
        }
        if self.last_activity_poll.elapsed() >= Duration::from_millis(1200) {
            self.last_activity_poll = Instant::now();
            self.recent_activity = backend::load_recent_activity(&self.caps.data_dir, 25);
        }
    }

    fn refresh_containers(&mut self) {
        self.last_containers_refresh = Instant::now();
        match backend::list_containers(&self.caps) {
            Ok(list) => {
                self.containers = list;
                self.containers_error = None;
                if self.selected_container_id.is_none() {
                    self.selected_container_id = self.containers.first().map(|c| c.id.clone());
                }
            }
            Err(e) => {
                self.containers_error = Some(e);
            }
        }
    }

    fn next_free_ssh_port(&self) -> u16 {
        let mut port = 2222u16;
        while self.store.vms.iter().any(|v| v.ssh_host_port == port) {
            port = port.saturating_add(1);
        }
        port
    }

    fn start_vm(&mut self, vm_id: &str, headless: bool) {
        let Some(idx) = self.store.vms.iter().position(|v| v.id == vm_id) else {
            return;
        };
        let vm = self.store.vms[idx].clone();
        match backend::start_vm_process(&self.caps, &vm, headless) {
            Ok(meta) => {
                self.store.vms[idx].last_started_at = Some(Utc::now());
                self.tracker.phases.insert(vm.id.clone(), VmPhase::Running);
                self.persist();
                self.set_toast(
                    format!("Started \"{}\" (PID {}, QMP ready).", vm.name, meta.pid),
                    false,
                );
            }
            Err(e) => {
                self.set_toast(format!("Couldn't start \"{}\": {}", vm.name, e), true);
            }
        }
    }

    fn stop_vm(&mut self, vm_id: &str, force: bool) {
        match backend::stop_vm_process(&self.caps, vm_id, force) {
            Ok(msg) => {
                self.tracker.phases.insert(vm_id.to_string(), VmPhase::Stopped);
                self.set_toast(msg, false);
            }
            Err(e) => self.set_toast(e, true),
        }
    }

    fn clone_vm(&mut self, vm_id: &str) {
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
        clone.ssh_host_port = self.next_free_ssh_port();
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
        match backend::clone_disk_image(&self.caps, &orig.disk_path, &clone.disk_path) {
            Ok(_) => {
                self.selected_vm_id = Some(clone.id.clone());
                self.store.vms.push(clone.clone());
                self.persist();
                self.set_toast(format!("Cloned \"{}\".", clone.name), false);
            }
            Err(e) => self.set_toast(format!("Couldn't clone \"{}\": {}", orig.name, e), true),
        }
    }

    fn delete_vm(&mut self, vm_id: &str) {
        let _ = backend::stop_vm_process(&self.caps, vm_id, true);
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
            self.set_toast(format!("Moved \"{}\" to Trash.", removed.name), false);
        }
    }

    fn take_snapshot(&mut self, vm_id: &str, name: &str) {
        let Some(idx) = self.store.vms.iter().position(|v| v.id == vm_id) else {
            return;
        };
        let vm = self.store.vms[idx].clone();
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
        let real_qcow2 = backend::create_qcow2_snapshot(&self.caps, &vm, name).unwrap_or(false);
        let snap = VmSnapshot {
            id: Uuid::new_v4().to_string(),
            name: name.to_string(),
            created_at: Utc::now(),
            while_running: running,
            size_bytes: backend::disk_file_size(&vm.disk_path).unwrap_or(0) / 10,
            real_qcow2,
        };
        self.store.vms[idx].snapshots.insert(0, snap);
        self.persist();
        self.set_toast(format!("Snapshot \"{}\" saved.", name), false);
    }

    fn handle_shortcuts(&mut self, ctx: &egui::Context) {
        ctx.input(|i| {
            if i.modifiers.ctrl || i.modifiers.command {
                if i.key_pressed(egui::Key::Num1) {
                    self.section = MainSection::Machines;
                } else if i.key_pressed(egui::Key::Num2) {
                    self.section = MainSection::Remote;
                } else if i.key_pressed(egui::Key::Num3) {
                    self.section = MainSection::Containers;
                } else if i.key_pressed(egui::Key::Num4) {
                    self.section = MainSection::Hub;
                }
            }
        });
    }

    fn handle_screenshot_mode(&mut self, ctx: &egui::Context) {
        let Some(target_path) = self.screenshot_path.clone() else {
            return;
        };

        // Check if screenshot event arrived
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
    // TOP LIBRARY HEADERBAR (exact VMPal style.css capsule geometry)
    // ========================================================================
    fn draw_headerbar(&mut self, ctx: &egui::Context, p: Palette) {
        egui::TopBottomPanel::top("vmpal_headerbar")
            .show_separator_line(false)
            .frame(
                egui::Frame::NONE
                    .fill(p.window_bg)
                    .inner_margin(Margin::symmetric(12, 8)),
            )
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    // Left 38px pill capsule: 4 section toggle buttons + 1x16 separator
                    egui::Frame::NONE
                        .fill(Color32::TRANSPARENT)
                        .stroke(Stroke::new(1.0, p.border))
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
                                self.refresh_containers();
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

                    // Clean section heading right next to left capsule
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
                        // Right 38px pill capsule: Remote dot, Settings, +, Sidebar
                        egui::Frame::NONE
                            .fill(Color32::TRANSPARENT)
                            .stroke(Stroke::new(1.0, p.border))
                            .corner_radius(CornerRadius::same(20))
                            .inner_margin(Margin::symmetric(5, 4))
                            .show(ui, |ui| {
                                ui.spacing_mut().item_spacing.x = 4.0;

                                // Sidebar toggle (shown in Containers & Hub, just like VMPal)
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

                                // Context-sensitive + button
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
                                            self.local_isos = backend::discover_local_isos(&self.caps.data_dir);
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
                                            let script = HubScript {
                                                id: format!(
                                                    "script-{}",
                                                    &Uuid::new_v4().to_string()[..6]
                                                ),
                                                name: "Untitled Script".to_string(),
                                                language: ScriptLanguage::Shell,
                                                color: HubColor::Blue,
                                                body: "#!/usr/bin/env bash\necho \"Hello from Hub\"\n"
                                                    .to_string(),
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
                                    }
                                }

                                // Settings button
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

                                theme::titlebar_separator(ui, p);

                                // Remote Control dot button (9px dot: fg when off, #34c759 green when on)
                                let remote_on = self.store.remote_control.enabled;
                                let remote_tip = if remote_on {
                                    "Remote Control is on. Click to open Remote Control settings."
                                } else {
                                    "Remote Control is off. Click to open Remote Control settings."
                                };
                                let dot_color = if remote_on { p.green } else { p.fg_secondary };
                                if theme::titlebar_round_button(
                                    ui,
                                    false,
                                    remote_tip,
                                    p,
                                    |painter, rect, _| {
                                        painter.circle_filled(rect.center(), 4.5, dot_color);
                                    },
                                )
                                .clicked()
                                {
                                    self.app_settings_pane = AppSettingsPane::RemoteControl;
                                    self.show_app_settings = true;
                                }
                            });

                        ui.add_space(6.0);

                        // AI Agents quick status pill (click -> Settings -> AI Agents)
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

    // ========================================================================
    // BOTTOM SUBTLE STATUS BAR
    // ========================================================================
    fn draw_footer(&mut self, ctx: &egui::Context, p: Palette) {
        egui::TopBottomPanel::bottom("vmpal_footer")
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
                            "Ready: KVM, up to {} processors in a VM",
                            self.caps.host_cpus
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

                        if let Some((msg, is_err, since)) = &self.toast {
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
    // SECTION 1: VIRTUAL MACHINES (centered 820px Libadwaita boxed-list)
    // ========================================================================
    fn draw_machines_section(&mut self, ui: &mut Ui, p: Palette) {
        // If a VM window/console is open, show VMPal's VM Window view
        if let Some(open_id) = self.open_console_vm_id.clone() {
            self.draw_vm_window_view(ui, p, &open_id);
            return;
        }

        egui::ScrollArea::vertical()
            .id_salt("machines_list_scroll")
            .show(ui, |ui| {
            let avail_w = ui.available_width();
            let clamp_w = avail_w.min(820.0);
            let side_pad = ((avail_w - clamp_w) * 0.5).max(16.0);

            egui::Frame::NONE
                .inner_margin(Margin {
                    left: side_pad as i8,
                    right: side_pad as i8,
                    top: 12,
                    bottom: 24,
                })
                .show(ui, |ui| {
                    ui.set_width(clamp_w - 32.0_f32.min(side_pad * 2.0) + 32.0);
                    ui.set_max_width(820.0);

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

                        // Quick Start from real local ISOs detected on this PC (zero dummy data)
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
                                ui.horizontal(|ui| {
                                    theme::draw_pane_icon(ui, PaneTint::Purple, "AI", 28.0);
                                    ui.add_space(4.0);
                                    ui.vertical(|ui| {
                                        ui.label(
                                            egui::RichText::new(if self.store.agents_can_manage_vms {
                                                "Coding agents on this PC can create & use VMs"
                                            } else {
                                                "Coding agent VM access is currently off"
                                            })
                                            .size(13.5)
                                            .strong()
                                            .color(p.fg),
                                        );
                                        ui.label(
                                            egui::RichText::new(format!(
                                                "{} coding agents detected ({} added) · MCP stdio & CLI ready",
                                                detected, connected
                                            ))
                                            .size(12.0)
                                            .color(p.fg_secondary),
                                        );
                                    });
                                    ui.with_layout(
                                        egui::Layout::right_to_left(egui::Align::Center),
                                        |ui| {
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
                                                self.coding_agents = agents::detect_coding_agents(
                                                    &self.caps.exe_path,
                                                );
                                                self.app_settings_pane = AppSettingsPane::AiAgents;
                                                self.show_app_settings = true;
                                            }
                                        },
                                    );
                                });
                            });
                        return;
                    }

                    // VMPal boxed-list of Virtual Machines
                    let vm_ids: Vec<String> = self.store.vms.iter().map(|v| v.id.clone()).collect();
                    let mut action_start: Option<(String, bool)> = None;
                    let mut action_stop: Option<(String, bool)> = None;
                    let mut action_pause: Option<String> = None;
                    let mut action_resume: Option<String> = None;
                    let mut action_reset: Option<String> = None;
                    let mut action_open: Option<String> = None;
                    let mut action_settings: Option<(String, VmSettingsPane)> = None;
                    let mut action_snapshot: Option<String> = None;
                    let mut action_clone: Option<String> = None;
                    let mut action_delete: Option<String> = None;
                    let mut action_toggle_agent: Option<String> = None;

                    egui::Frame::NONE
                        .fill(p.card_bg)
                        .stroke(Stroke::new(1.0, p.border))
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
                                        Stroke::new(1.0, p.separator),
                                    );
                                }

                                let Some(vm) = self.store.vms.iter().find(|v| &v.id == vm_id).cloned()
                                else {
                                    continue;
                                };
                                let phase = self.tracker.phase(&vm.id);
                                let selected = self.selected_vm_id.as_deref() == Some(vm.id.as_str());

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

                                let row_frame = egui::Frame::NONE
                                    .fill(row_bg)
                                    .corner_radius(row_corners)
                                    .inner_margin(Margin::symmetric(14, 12))
                                    .show(ui, |ui| {
                                        ui.horizontal(|ui| {
                                            ui.spacing_mut().item_spacing.x = 12.0;

                                            // Guest OS icon + 9px status dot
                                            theme::draw_vm_symbol(ui, vm.guest, phase, p.card_bg);

                                            // Name + tabular detail caption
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
                                                        theme::pill_badge(
                                                            ui,
                                                            "Agent Control",
                                                            Color32::from_rgb(0xe8, 0xc8, 0xff),
                                                            Color32::from_rgba_unmultiplied(
                                                                0xaf, 0x52, 0xde, 68,
                                                            ),
                                                        );
                                                    }
                                                });
                                                ui.label(
                                                    egui::RichText::new(vm.summary_detail(phase))
                                                        .size(12.0)
                                                        .color(p.fg_secondary),
                                                );
                                            });

                                            // Right-aligned row action controls
                                            ui.with_layout(
                                                egui::Layout::right_to_left(egui::Align::Center),
                                                |ui| {
                                                    ui.spacing_mut().item_spacing.x = 6.0;

                                                    // Ellipsis menu (all VMPal VM actions)
                                                    ui.menu_button(
                                                        egui::RichText::new("•••").size(13.0),
                                                        |ui| {
                                                            ui.set_min_width(185.0);
                                                            if !phase.is_active() {
                                                                if ui.button("Start").clicked() {
                                                                    action_start = Some((vm.id.clone(), false));
                                                                    ui.close_menu();
                                                                }
                                                                if ui.button("Start in Background").clicked() {
                                                                    action_start = Some((vm.id.clone(), true));
                                                                    ui.close_menu();
                                                                }
                                                            } else {
                                                                if ui.button("Open Window").clicked() {
                                                                    action_open = Some(vm.id.clone());
                                                                    ui.close_menu();
                                                                }
                                                                if phase == VmPhase::Paused {
                                                                    if ui.button("Resume").clicked() {
                                                                        action_resume = Some(vm.id.clone());
                                                                        ui.close_menu();
                                                                    }
                                                                } else if ui.button("Pause").clicked() {
                                                                    action_pause = Some(vm.id.clone());
                                                                    ui.close_menu();
                                                                }
                                                                if ui.button("Restart").clicked() {
                                                                    action_reset = Some(vm.id.clone());
                                                                    ui.close_menu();
                                                                }
                                                                if ui.button("Shut Down").clicked() {
                                                                    action_stop = Some((vm.id.clone(), false));
                                                                    ui.close_menu();
                                                                }
                                                                if ui.button("Stop").clicked() {
                                                                    action_stop = Some((vm.id.clone(), true));
                                                                    ui.close_menu();
                                                                }
                                                            }
                                                            ui.separator();
                                                            if ui.button("Settings…").clicked() {
                                                                action_settings = Some((
                                                                    vm.id.clone(),
                                                                    VmSettingsPane::General,
                                                                ));
                                                                ui.close_menu();
                                                            }
                                                            if ui.button("Manage Snapshots…").clicked() {
                                                                action_settings = Some((
                                                                    vm.id.clone(),
                                                                    VmSettingsPane::Snapshots,
                                                                ));
                                                                ui.close_menu();
                                                            }
                                                            if ui.button("Take Snapshot…").clicked() {
                                                                action_snapshot = Some(vm.id.clone());
                                                                ui.close_menu();
                                                            }
                                                            let ac_label = if vm.agent_control_enabled {
                                                                "Disable Agent Control"
                                                            } else {
                                                                "Allow Agent Control"
                                                            };
                                                            if ui.button(ac_label).clicked() {
                                                                action_toggle_agent = Some(vm.id.clone());
                                                                ui.close_menu();
                                                            }
                                                            if ui.button("Clone").clicked() {
                                                                action_clone = Some(vm.id.clone());
                                                                ui.close_menu();
                                                            }
                                                            ui.separator();
                                                            if ui
                                                                .button(
                                                                    egui::RichText::new("Move to Trash")
                                                                        .color(p.red),
                                                                )
                                                                .clicked()
                                                            {
                                                                action_delete = Some(vm.id.clone());
                                                                ui.close_menu();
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
                                                            action_stop = Some((vm.id.clone(), false));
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
                                                        action_start = Some((vm.id.clone(), false));
                                                    }
                                                },
                                            );
                                        });
                                    });

                                let resp = row_frame.response.interact(egui::Sense::click());
                                if resp.clicked() {
                                    self.selected_vm_id = Some(vm.id.clone());
                                }
                                if resp.double_clicked() {
                                    self.selected_vm_id = Some(vm.id.clone());
                                    action_open = Some(vm.id.clone());
                                }
                            }
                        });

                    // Execute deferred row actions
                    if let Some((id, headless)) = action_start {
                        self.start_vm(&id, headless);
                    }
                    if let Some((id, force)) = action_stop {
                        self.stop_vm(&id, force);
                    }
                    if let Some(id) = action_pause {
                        match backend::pause_vm_process(&self.caps, &id) {
                            Ok(m) => {
                                self.tracker.phases.insert(id, VmPhase::Paused);
                                self.set_toast(m, false);
                            }
                            Err(e) => self.set_toast(e, true),
                        }
                    }
                    if let Some(id) = action_resume {
                        match backend::resume_vm_process(&self.caps, &id) {
                            Ok(m) => {
                                self.tracker.phases.insert(id, VmPhase::Running);
                                self.set_toast(m, false);
                            }
                            Err(e) => self.set_toast(e, true),
                        }
                    }
                    if let Some(id) = action_reset {
                        match backend::reset_vm_process(&self.caps, &id) {
                            Ok(m) => self.set_toast(m, false),
                            Err(e) => self.set_toast(e, true),
                        }
                    }
                    if let Some(id) = action_open {
                        self.open_console_vm_id = Some(id);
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
                        self.snapshot_modal_vm_id = Some(id);
                    }
                    if let Some(id) = action_clone {
                        self.clone_vm(&id);
                    }
                    if let Some(id) = action_delete {
                        self.delete_vm(&id);
                    }
                    if let Some(id) = action_toggle_agent {
                        if let Some(vm) = self.store.vms.iter_mut().find(|v| v.id == id) {
                            vm.agent_control_enabled = !vm.agent_control_enabled;
                            let state = if vm.agent_control_enabled { "on" } else { "off" };
                            let name = vm.name.clone();
                            self.persist();
                            self.set_toast(format!("Agent control {} for \"{}\".", state, name), false);
                        }
                    }

                    ui.add_space(18.0);

                    // Clean VMPal-style AI Agents & MCP Connection Card right below the VM list
                    ui.label(
                        egui::RichText::new("AI AGENTS & MCP ACCESS")
                            .size(11.0)
                            .strong()
                            .color(p.fg_secondary),
                    );
                    ui.add_space(6.0);

                    egui::Frame::NONE
                        .fill(p.card_bg)
                        .stroke(Stroke::new(1.0, p.border))
                        .corner_radius(CornerRadius::same(12))
                        .inner_margin(Margin::same(14))
                        .show(ui, |ui| {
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
                                    ui.label(
                                        egui::RichText::new(format!(
                                            "{} of {} VMs allow agent control · {} coding agents detected ({} added) · MCP stdio & CLI ready",
                                            controllable,
                                            self.store.vms.len(),
                                            detected,
                                            connected
                                        ))
                                        .size(12.0)
                                        .color(p.fg_secondary),
                                    );
                                });
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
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
                                            self.coding_agents =
                                                agents::detect_coding_agents(&self.caps.exe_path);
                                            self.app_settings_pane = AppSettingsPane::AiAgents;
                                            self.show_app_settings = true;
                                        }
                                    },
                                );
                            });

                            ui.add_space(10.0);
                            // Command box (.vmpal-command-box from style.css)
                            let mcp_cmd = format!("{} mcp", self.caps.exe_path.display());
                            egui::Frame::NONE
                                .fill(p.view_bg)
                                .stroke(Stroke::new(1.0, p.border))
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
                        });
                });
        });
    }

    // ========================================================================
    // VM WINDOW VIEW (with VMPal .vmpal-machine-cover dark 80% overlay + live exec)
    // ========================================================================
    fn draw_vm_window_view(&mut self, ui: &mut Ui, p: Palette, vm_id: &str) {
        let Some(vm) = self.store.vms.iter().find(|v| v.id == vm_id).cloned() else {
            self.open_console_vm_id = None;
            return;
        };
        let phase = self.tracker.phase(&vm.id);

        egui::Frame::NONE
            .inner_margin(Margin::same(14))
            .show(ui, |ui| {
                // Sub-toolbar for the open VM window
                ui.horizontal(|ui| {
                    if ui.button("← Back").clicked() {
                        self.open_console_vm_id = None;
                    }
                    ui.add_space(6.0);
                    theme::draw_vm_symbol(ui, vm.guest, phase, p.window_bg);
                    ui.vertical(|ui| {
                        ui.label(egui::RichText::new(&vm.name).size(15.0).strong().color(p.fg));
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
                            self.snapshot_modal_vm_id = Some(vm.id.clone());
                        }
                        if phase.is_active() {
                            if ui.button("Shut Down").clicked() {
                                self.stop_vm(&vm.id, false);
                            }
                            if ui.button("Suspend").clicked() {
                                match backend::suspend_vm_process(&self.caps, &vm.id) {
                                    Ok(m) => {
                                        self.tracker.phases.insert(vm.id.clone(), VmPhase::Suspended);
                                        self.set_toast(m, false);
                                    }
                                    Err(e) => self.set_toast(e, true),
                                }
                            }
                            if phase == VmPhase::Paused {
                                if ui.button("Resume").clicked() {
                                    let _ = backend::resume_vm_process(&self.caps, &vm.id);
                                }
                            } else if ui.button("Pause").clicked() {
                                let _ = backend::pause_vm_process(&self.caps, &vm.id);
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
                            self.start_vm(&vm.id, false);
                        }
                    });
                });

                ui.add_space(10.0);

                // Display Surface (shows VMPal's 80% black cover when stopped/paused, or live QEMU runtime + agent command runner)
                let screen_h = (ui.available_height() - 150.0).max(220.0);
                egui::Frame::NONE
                    .fill(Color32::from_rgba_unmultiplied(0, 0, 0, 210))
                    .stroke(Stroke::new(1.0, p.border))
                    .corner_radius(CornerRadius::same(10))
                    .inner_margin(Margin::same(16))
                    .show(ui, |ui| {
                        ui.set_min_height(screen_h);
                        ui.set_width(ui.available_width());

                        if !phase.is_active() || phase == VmPhase::Paused {
                            // Exact VMPal .vmpal-machine-cover look: 36px light name + 15px monospace status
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
                                            let _ = backend::resume_vm_process(&self.caps, &vm.id);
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
                                            self.start_vm(&vm.id, false);
                                        }
                                        if ui.button("Start Headless (Agent Mode)").clicked() {
                                            self.start_vm(&vm.id, true);
                                        }
                                    }
                                });
                            });
                        } else {
                            // Live VM Display (QMP framebuffer) + Serial/QEMU Log switcher
                            let meta = backend::load_runtime_meta(&self.caps.data_dir, &vm.id);
                            if !self.vm_show_logs_tab
                                && self.last_screen_refresh.elapsed() >= Duration::from_millis(750)
                            {
                                self.last_screen_refresh = Instant::now();
                                if let Ok((w, h, rgba)) =
                                    backend::capture_vm_screenshot_rgba(&self.caps, &vm.id)
                                {
                                    let img = egui::ColorImage::from_rgba_unmultiplied(
                                        [w as usize, h as usize],
                                        &rgba,
                                    );
                                    self.vm_screen_size = [w, h];
                                    self.vm_screen_texture = Some(ui.ctx().load_texture(
                                        format!("vm-screen-{}", vm.id),
                                        img,
                                        egui::TextureOptions::LINEAR,
                                    ));
                                }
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
                                            "PID {} · SSH :{} · QMP + QGA + Serial",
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
                                            match backend::capture_vm_screenshot(
                                                &self.caps,
                                                &vm.id,
                                                &out,
                                            ) {
                                                Ok((w, h)) => self.set_toast(
                                                    format!("Saved {}x{} frame to {}", w, h, out.display()),
                                                    false,
                                                ),
                                                Err(e) => self.set_toast(e, true),
                                            }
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
                                        self.vm_screen_size[0] as f32 / self.vm_screen_size[1] as f32
                                    } else {
                                        16.0 / 9.0
                                    };
                                    let mut draw_w = avail_w;
                                    let mut draw_h = draw_w / aspect;
                                    if draw_h > avail_h {
                                        draw_h = avail_h;
                                        draw_w = draw_h * aspect;
                                    }
                                    ui.vertical_centered(|ui| {
                                        ui.image((tex.id(), Vec2::new(draw_w, draw_h)));
                                    });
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
                                        let serial_tail =
                                            backend::console_read_tail(&self.caps.data_dir, &vm.id, 4000);
                                        if !serial_tail.is_empty() {
                                            ui.label(
                                                egui::RichText::new(&serial_tail)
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
                            ui.add(
                                egui::TextEdit::singleline(&mut self.console_type_input)
                                    .hint_text("Type directly into VM keyboard (e.g. root) + Enter")
                                    .desired_width(240.0)
                                    .font(egui::TextStyle::Monospace),
                            );
                            if ui.button("Send + Enter").clicked() {
                                let txt = self.console_type_input.clone();
                                match backend::send_vm_text(&self.caps, &vm.id, &txt, true) {
                                    Ok(n) => {
                                        self.console_type_input.clear();
                                        self.set_toast(format!("Sent {} keys to VM.", n), false);
                                    }
                                    Err(e) => self.set_toast(e, true),
                                }
                            }
                            ui.separator();
                            ui.label(
                                egui::RichText::new("Exec:")
                                    .size(12.0)
                                    .strong()
                                    .color(p.fg_secondary),
                            );
                            ui.add(
                                egui::TextEdit::singleline(&mut self.console_cmd_input)
                                    .desired_width((ui.available_width() - 70.0).max(120.0))
                                    .font(egui::TextStyle::Monospace),
                            );
                            if ui.button("Run").clicked() {
                                match backend::exec_in_vm(
                                    &self.caps,
                                    &vm,
                                    &self.console_cmd_input,
                                    10,
                                ) {
                                    Ok(res) => {
                                        self.vm_show_logs_tab = true;
                                        self.console_cmd_output = format!(
                                            "$ {} ({})\n{}\n{}[exit {} in {} ms]",
                                            self.console_cmd_input,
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
                        });
                    });
            });
    }

    // ========================================================================
    // SECTION 2: REMOTE COMPUTERS
    // ========================================================================
    fn draw_remote_section(&mut self, ui: &mut Ui, p: Palette) {
        egui::ScrollArea::vertical()
            .id_salt("remote_computers_scroll")
            .show(ui, |ui| {
            let avail_w = ui.available_width();
            let clamp_w = avail_w.min(820.0);
            let side_pad = ((avail_w - clamp_w) * 0.5).max(16.0);

            egui::Frame::NONE
                .inner_margin(Margin {
                    left: side_pad as i8,
                    right: side_pad as i8,
                    top: 12,
                    bottom: 24,
                })
                .show(ui, |ui| {
                    if self.store.remote_computers.is_empty() {
                        self.draw_empty_state(
                            ui,
                            p,
                            "R",
                            "No Computers",
                            "Add a Mac or Linux PC over SSH, Tailscale, or a Cloudflare Tunnel so you and your AI agents can reach it here.",
                            "Add Computer…",
                            |this| {
                                this.new_computer = NewComputerDraft::default();
                                this.show_add_computer = true;
                            },
                        );
                        return;
                    }

                    let mut remove_idx: Option<usize> = None;
                    let mut toggle_connect: Option<usize> = None;

                    egui::Frame::NONE
                        .fill(p.card_bg)
                        .stroke(Stroke::new(1.0, p.border))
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
                                            // Computer icon + orange/green connection dot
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
                                                ui.label(
                                                    egui::RichText::new(&comp.name)
                                                        .size(14.0)
                                                        .strong()
                                                        .color(p.fg),
                                                );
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
                                                    let btn_label = match comp.state {
                                                        RemoteConnectionState::Connected => "Disconnect",
                                                        _ => "Connect",
                                                    };
                                                    if ui.button(btn_label).clicked() {
                                                        toggle_connect = Some(i);
                                                    }
                                                },
                                            );
                                        });
                                    });
                            }
                        });

                    if let Some(i) = toggle_connect {
                        if let Some(c) = self.store.remote_computers.get_mut(i) {
                            c.state = match c.state {
                                RemoteConnectionState::Connected => {
                                    RemoteConnectionState::Disconnected
                                }
                                _ => {
                                    c.last_connected = Some(Utc::now());
                                    RemoteConnectionState::Connected
                                }
                            };
                            self.persist();
                        }
                    }
                    if let Some(i) = remove_idx {
                        self.store.remote_computers.remove(i);
                        self.persist();
                    }
                });
        });
    }

    // ========================================================================
    // SECTION 3: CONTAINERS (Running/Stopped headings + 7px green dot + Log sidebar)
    // ========================================================================
    fn draw_containers_section(&mut self, ui: &mut Ui, p: Palette) {
        if self.last_containers_refresh.elapsed() >= Duration::from_secs(5) {
            self.refresh_containers();
        }

        if !self.store.containers.enabled {
            self.draw_empty_state(
                ui,
                p,
                "C",
                "Containers are off",
                "Turn them on to run Linux containers with docker or podman and see them here.",
                "Turn On Containers",
                |this| {
                    this.store.containers.enabled = true;
                    this.persist();
                    this.refresh_containers();
                },
            );
            return;
        }

        let avail_h = ui.available_height();
        let sidebar_w = if self.containers_sidebar_open { 310.0 } else { 0.0 };
        let main_w = (ui.available_width() - sidebar_w).max(320.0);

        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = 0.0;
            // Left container list (explicit vertical top-down layout)
            ui.allocate_ui_with_layout(
                Vec2::new(main_w, avail_h),
                egui::Layout::top_down(egui::Align::Min),
                |ui| {
                    egui::Frame::NONE
                        .inner_margin(Margin::same(14))
                        .show(ui, |ui| {
                            ui.set_width((main_w - 28.0).max(260.0));
                            ui.horizontal(|ui| {
                                let engine_label = backend::container_engine_bin(&self.caps)
                                    .map(|(n, _)| format!("Engine: {}", n))
                                    .unwrap_or_else(|| "No docker/podman found".into());
                                ui.label(
                                    egui::RichText::new(engine_label)
                                        .size(12.0)
                                        .color(p.fg_secondary),
                                );
                                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                    if ui.button("New Container…").clicked() {
                                        self.show_container_gallery = true;
                                    }
                                    if ui.button("Refresh").clicked() {
                                        self.refresh_containers();
                                    }
                                });
                            });
                            ui.add_space(10.0);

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
                                    "C",
                                    "No containers yet",
                                    "Create one from the gallery or run one with the docker command, such as “docker run -d -p 8080:80 nginx”.",
                                    "Open Gallery…",
                                    |this| this.show_container_gallery = true,
                                );
                                return;
                            }

                            let mut act: Option<(&str, String)> = None;
                            let running_list: Vec<ContainerItem> =
                                self.containers.iter().filter(|c| c.running).cloned().collect();
                            let stopped_list: Vec<ContainerItem> =
                                self.containers.iter().filter(|c| !c.running).cloned().collect();

                            egui::ScrollArea::vertical()
                                .id_salt("containers_list_scroll")
                                .auto_shrink([false, false])
                                .show(ui, |ui| {
                                    for (heading, items) in [("Running", running_list), ("Stopped", stopped_list)] {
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
                                            let selected = self.selected_container_id.as_deref() == Some(c.id.as_str());
                                            let fill = if selected { p.card_hover } else { p.card_bg };
                                            let resp = egui::Frame::NONE
                                                .fill(fill)
                                                .stroke(Stroke::new(
                                                    1.0_f32,
                                                    if selected { p.accent } else { p.border },
                                                ))
                                                .corner_radius(CornerRadius::same(10))
                                                .inner_margin(Margin::symmetric(12, 10))
                                                .show(ui, |ui| {
                                                    ui.set_width(ui.available_width());
                                                    ui.horizontal(|ui| {
                                                        // 7px .vmpal-container-dot
                                                        let (dr, _) = ui.allocate_exact_size(
                                                            Vec2::splat(10.0),
                                                            egui::Sense::hover(),
                                                        );
                                                        ui.painter().circle_filled(
                                                            dr.center(),
                                                            3.5,
                                                            if c.running { p.green } else { p.fg_tertiary },
                                                        );
                                                        ui.vertical(|ui| {
                                                            ui.label(
                                                                egui::RichText::new(&c.name)
                                                                    .size(13.5)
                                                                    .strong()
                                                                    .color(p.fg),
                                                            );
                                                            ui.label(
                                                                egui::RichText::new(format!(
                                                                    "{} · {}",
                                                                    c.image, c.status
                                                                ))
                                                                .size(11.5)
                                                                .color(p.fg_secondary),
                                                            );
                                                        });
                                                        ui.with_layout(
                                                            egui::Layout::right_to_left(egui::Align::Center),
                                                            |ui| {
                                                                if ui.small_button("Remove").clicked() {
                                                                    act = Some(("rm", c.id.clone()));
                                                                }
                                                                if c.running {
                                                                    if ui.small_button("Stop").clicked() {
                                                                        act = Some(("stop", c.id.clone()));
                                                                    }
                                                                } else if ui.small_button("Start").clicked() {
                                                                    act = Some(("start", c.id.clone()));
                                                                }
                                                            },
                                                        );
                                                    });
                                                })
                                                .response
                                                .interact(egui::Sense::click());
                                            if resp.clicked() {
                                                self.selected_container_id = Some(c.id.clone());
                                                self.container_logs_text =
                                                    backend::container_logs(&self.caps, &c.id)
                                                        .unwrap_or_default();
                                            }
                                            ui.add_space(6.0);
                                        }
                                        ui.add_space(10.0);
                                    }
                                });

                            if let Some((op, id)) = act {
                                match backend::container_action(&self.caps, op, &id) {
                                    Ok(_) => {
                                        self.set_toast(format!("Container {} succeeded.", op), false);
                                        self.refresh_containers();
                                    }
                                    Err(e) => self.set_toast(e, true),
                                }
                            }
                        });
                },
            );

            // Right details & log sidebar (explicit vertical top-down layout)
            if self.containers_sidebar_open {
                ui.allocate_ui_with_layout(
                    Vec2::new(sidebar_w, avail_h),
                    egui::Layout::top_down(egui::Align::Min),
                    |ui| {
                        egui::Frame::NONE
                            .fill(p.sidebar_bg)
                            .stroke(Stroke::new(1.0_f32, p.separator))
                            .inner_margin(Margin::same(14))
                            .show(ui, |ui| {
                                ui.set_width((sidebar_w - 28.0).max(200.0));
                                ui.set_min_height((avail_h - 28.0).max(120.0));
                                if let Some(sel_id) = self.selected_container_id.clone() {
                                    if let Some(c) = self.containers.iter().find(|x| x.id == sel_id).cloned()
                                    {
                                        ui.label(egui::RichText::new(&c.name).size(14.5).strong());
                                        ui.label(
                                            egui::RichText::new(&c.image)
                                                .size(12.0)
                                                .color(p.fg_secondary),
                                        );
                                        ui.add_space(6.0);
                                        if !c.ports.is_empty() {
                                            ui.label(
                                                egui::RichText::new(format!("Ports: {}", c.ports))
                                                    .size(11.5)
                                                    .color(p.fg_secondary),
                                            );
                                        }
                                        ui.add_space(10.0);
                                        ui.horizontal(|ui| {
                                            ui.label(
                                                egui::RichText::new("Log")
                                                    .size(12.0)
                                                    .strong()
                                                    .color(p.fg_secondary),
                                            );
                                            ui.with_layout(
                                                egui::Layout::right_to_left(egui::Align::Center),
                                                |ui| {
                                                    if ui.small_button("Reload").clicked() {
                                                        self.container_logs_text =
                                                            backend::container_logs(&self.caps, &c.id)
                                                                .unwrap_or_default();
                                                    }
                                                },
                                            );
                                        });
                                        ui.add_space(6.0);
                                        egui::Frame::NONE
                                            .fill(p.view_bg)
                                            .corner_radius(CornerRadius::same(8))
                                            .inner_margin(Margin::same(8))
                                            .show(ui, |ui| {
                                                ui.set_width(ui.available_width());
                                                egui::ScrollArea::vertical()
                                                    .id_salt("containers_log_scroll")
                                                    .auto_shrink([false, false])
                                                    .show(ui, |ui| {
                                                        let txt = if self.container_logs_text.trim().is_empty() {
                                                            "No output yet."
                                                        } else {
                                                            &self.container_logs_text
                                                        };
                                                        ui.label(
                                                            egui::RichText::new(txt)
                                                                .monospace()
                                                                .size(11.0)
                                                                .color(p.fg_secondary),
                                                        );
                                                    });
                                            });
                                    }
                                } else {
                                    ui.label(
                                        egui::RichText::new("Nothing Selected")
                                            .size(13.0)
                                            .color(p.fg_secondary),
                                    );
                                }
                            });
                    },
                );
            }
        });
    }

    // ========================================================================
    // SECTION 4: HUB (VMPal boxed-list scripts + clean right Inspector/Editor)
    // ========================================================================
    fn draw_hub_section(&mut self, ui: &mut Ui, p: Palette) {
        if self.store.scripts.is_empty() {
            self.draw_empty_state(
                ui,
                p,
                ">_",
                "No Scripts",
                "Create a shell or PowerShell script that runs on this PC or inside any virtual machine.",
                "New Script",
                |this| {
                    let script = HubScript {
                        id: format!("script-{}", &Uuid::new_v4().to_string()[..6]),
                        name: "Untitled Script".to_string(),
                        language: ScriptLanguage::Shell,
                        color: HubColor::Blue,
                        body: "#!/usr/bin/env bash\necho \"Hello from Hub\"\n".to_string(),
                        run_on_this_pc: true,
                        target_vm_ids: vec![],
                        clone_each_run: false,
                        timeout_seconds: 120,
                        runs: vec![],
                    };
                    this.selected_script_id = Some(script.id.clone());
                    this.hub_sidebar_open = true;
                    this.hub_editing = true;
                    this.store.scripts.push(script);
                    this.persist();
                },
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

            // LEFT PANE: Clean VMPal boxed-list of scripts
            ui.allocate_ui_with_layout(
                Vec2::new(left_w, avail.y),
                egui::Layout::top_down(egui::Align::Min),
                |ui| {
                    let inner_w = if self.hub_sidebar_open {
                        (left_w - 28.0).max(260.0)
                    } else {
                        (left_w - 32.0).min(820.0)
                    };
                    let side_pad = if self.hub_sidebar_open {
                        14.0
                    } else {
                        ((left_w - inner_w) * 0.5).max(16.0)
                    };

                    egui::Frame::NONE
                        .inner_margin(Margin {
                            left: side_pad as i8,
                            right: side_pad as i8,
                            top: 12,
                            bottom: 16,
                        })
                        .show(ui, |ui| {
                            ui.set_width(inner_w);

                            // Subtle section subheader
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
                                    // Single unified Libadwaita boxed-list card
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
                                                            Pos2::new(sr.left() + 12.0, sr.center().y),
                                                            Pos2::new(sr.right() - 12.0, sr.center().y),
                                                        ],
                                                        Stroke::new(1.0_f32, p.separator),
                                                    );
                                                }

                                                let selected = self.selected_script_id.as_deref()
                                                    == Some(sc.id.as_str());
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
                                                } else if let Some(tid) = sc.target_vm_ids.first() {
                                                    self.store
                                                        .vms
                                                        .iter()
                                                        .find(|v| &v.id == tid)
                                                        .map(|v| v.name.clone())
                                                        .unwrap_or_else(|| "VM".to_string())
                                                } else {
                                                    "No target".to_string()
                                                };

                                                let last_badge = sc.runs.first().map(|r| {
                                                    if r.status == ScriptRunStatus::Passed {
                                                        ("Passed", p.green)
                                                    } else {
                                                        ("Failed", p.red)
                                                    }
                                                });

                                                let row_frame = egui::Frame::NONE
                                                    .fill(fill)
                                                    .corner_radius(corners)
                                                    .inner_margin(Margin::symmetric(12, 10))
                                                    .show(ui, |ui| {
                                                        ui.set_width(ui.available_width());
                                                        ui.horizontal(|ui| {
                                                            ui.spacing_mut().item_spacing.x = 10.0;

                                                            // Refined 28x28 rounded tint icon with crisp white glyph
                                                            let (ir, _) = ui.allocate_exact_size(
                                                                Vec2::splat(28.0),
                                                                egui::Sense::hover(),
                                                            );
                                                            let icon_bg = Color32::from_rgba_unmultiplied(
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

                                                            // Title + subtle metadata
                                                            ui.vertical(|ui| {
                                                                ui.spacing_mut().item_spacing.y = 2.0;
                                                                ui.label(
                                                                    egui::RichText::new(&sc.name)
                                                                        .size(13.5)
                                                                        .strong()
                                                                        .color(p.fg),
                                                                );
                                                                ui.horizontal(|ui| {
                                                                    ui.spacing_mut().item_spacing.x = 5.0;
                                                                    ui.label(
                                                                        egui::RichText::new(format!(
                                                                            "{} · {}",
                                                                            sc.language.label(),
                                                                            target_short
                                                                        ))
                                                                        .size(11.5)
                                                                        .color(p.fg_secondary),
                                                                    );
                                                                    if let Some((lbl, col)) = last_badge {
                                                                        ui.label(
                                                                            egui::RichText::new(format!(
                                                                                "· {}",
                                                                                lbl
                                                                            ))
                                                                            .size(11.0)
                                                                            .color(col),
                                                                        );
                                                                    }
                                                                });
                                                            });

                                                            // Right compact Run + menu
                                                            ui.with_layout(
                                                                egui::Layout::right_to_left(
                                                                    egui::Align::Center,
                                                                ),
                                                                |ui| {
                                                                    ui.spacing_mut().item_spacing.x = 4.0;
                                                                    ui.menu_button(
                                                                        egui::RichText::new("•••")
                                                                            .size(12.0),
                                                                        |ui| {
                                                                            if ui.button("Run Now").clicked() {
                                                                                run_script_idx = Some(idx);
                                                                                ui.close_menu();
                                                                            }
                                                                            if ui.button("Edit Script").clicked() {
                                                                                self.selected_script_id =
                                                                                    Some(sc.id.clone());
                                                                                self.hub_sidebar_open = true;
                                                                                self.hub_editing = true;
                                                                                ui.close_menu();
                                                                            }
                                                                            if ui.button("Duplicate").clicked() {
                                                                                duplicate_script_idx = Some(idx);
                                                                                ui.close_menu();
                                                                            }
                                                                            ui.separator();
                                                                            if ui
                                                                                .button(
                                                                                    egui::RichText::new("Delete")
                                                                                        .color(p.red),
                                                                                )
                                                                                .clicked()
                                                                            {
                                                                                delete_script_idx = Some(idx);
                                                                                ui.close_menu();
                                                                            }
                                                                        },
                                                                    );
                                                                    if ui.small_button("Run").clicked() {
                                                                        run_script_idx = Some(idx);
                                                                    }
                                                                },
                                                            );
                                                        });
                                                    });

                                                // Crisp 3px accent bar on selected row
                                                if selected {
                                                    let r = row_frame.response.rect;
                                                    let bar = egui::Rect::from_min_max(
                                                        Pos2::new(r.left() + 1.0, r.top() + 8.0),
                                                        Pos2::new(r.left() + 4.0, r.bottom() - 8.0),
                                                    );
                                                    ui.painter().rect_filled(
                                                        bar,
                                                        CornerRadius::same(2),
                                                        accent,
                                                    );
                                                }

                                                let resp =
                                                    row_frame.response.interact(egui::Sense::click());
                                                if resp.clicked() {
                                                    if self.selected_script_id.as_deref()
                                                        != Some(sc.id.as_str())
                                                    {
                                                        self.selected_script_id = Some(sc.id.clone());
                                                        self.hub_editing = false;
                                                    }
                                                }
                                                if resp.double_clicked() {
                                                    self.selected_script_id = Some(sc.id.clone());
                                                    self.hub_sidebar_open = true;
                                                    self.hub_editing = true;
                                                }
                                            }
                                        });
                                });
                        });
                },
            );

            // RIGHT PANE: Full-height clean Script Inspector & Editor + Run History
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

                                // Top Inspector Header
                                {
                                    let sc = &self.store.scripts[sidx];
                                    let accent = theme::hub_color_rgb(sc.color);
                                    let target_label = if sc.run_on_this_pc {
                                        "Runs on This PC".to_string()
                                    } else if let Some(tid) = sc.target_vm_ids.first() {
                                        let vn = vms_snapshot
                                            .iter()
                                            .find(|(id, _)| id == tid)
                                            .map(|(_, n)| n.as_str())
                                            .unwrap_or("VM");
                                        if sc.clone_each_run {
                                            format!("Runs on {} (fresh clone each run)", vn)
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
                                                    "{} · {}",
                                                    sc.language.label(),
                                                    target_label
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
                                                    .add(
                                                        egui::Button::new(
                                                            egui::RichText::new("Run Now")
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
                                            // CLEAN SPACIOUS EDITOR MODE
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
                                                            egui::Layout::right_to_left(egui::Align::Center),
                                                            |ui| {
                                                                if ui
                                                                    .add(
                                                                        egui::TextEdit::singleline(&mut sc.name)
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
                                                            egui::Layout::right_to_left(egui::Align::Center),
                                                            |ui| {
                                                                if ui
                                                                    .selectable_label(
                                                                        sc.language == ScriptLanguage::PowerShell,
                                                                        "PowerShell",
                                                                    )
                                                                    .clicked()
                                                                {
                                                                    sc.language = ScriptLanguage::PowerShell;
                                                                    changed = true;
                                                                }
                                                                if ui
                                                                    .selectable_label(
                                                                        sc.language == ScriptLanguage::Shell,
                                                                        "Shell (bash)",
                                                                    )
                                                                    .clicked()
                                                                {
                                                                    sc.language = ScriptLanguage::Shell;
                                                                    changed = true;
                                                                }
                                                            },
                                                        );
                                                    });
                                                    ui.separator();
                                                    ui.horizontal(|ui| {
                                                        ui.label("Color");
                                                        ui.with_layout(
                                                            egui::Layout::right_to_left(egui::Align::Center),
                                                            |ui| {
                                                                ui.spacing_mut().item_spacing.x = 3.0;
                                                                for &c in HubColor::all().iter().rev() {
                                                                    let (rect, resp) = ui.allocate_exact_size(
                                                                        Vec2::splat(18.0),
                                                                        egui::Sense::click(),
                                                                    );
                                                                    let col = theme::hub_color_rgb(c);
                                                                    ui.painter().circle_filled(rect.center(), 6.5, col);
                                                                    if sc.color == c {
                                                                        ui.painter().circle_stroke(
                                                                            rect.center(),
                                                                            8.5,
                                                                            Stroke::new(1.5_f32, p.fg),
                                                                        );
                                                                    }
                                                                    if resp.on_hover_text(c.name()).clicked() {
                                                                        sc.color = c;
                                                                        changed = true;
                                                                    }
                                                                }
                                                            },
                                                        );
                                                    });
                                                    ui.separator();
                                                    ui.horizontal(|ui| {
                                                        ui.label("Runs On");
                                                        ui.with_layout(
                                                            egui::Layout::right_to_left(egui::Align::Center),
                                                            |ui| {
                                                                if !sc.run_on_this_pc {
                                                                    let cur_id = sc
                                                                        .target_vm_ids
                                                                        .first()
                                                                        .cloned()
                                                                        .unwrap_or_default();
                                                                    let cur_label = vms_snapshot
                                                                        .iter()
                                                                        .find(|(id, _)| id == &cur_id)
                                                                        .map(|(_, n)| n.as_str())
                                                                        .unwrap_or("Select VM…");
                                                                    egui::ComboBox::from_id_salt("hub_target_vm")
                                                                        .selected_text(cur_label)
                                                                        .show_ui(ui, |ui| {
                                                                            for (vid, vname) in &vms_snapshot {
                                                                                if ui
                                                                                    .selectable_label(cur_id == *vid, vname)
                                                                                    .clicked()
                                                                                {
                                                                                    sc.target_vm_ids = vec![vid.clone()];
                                                                                    changed = true;
                                                                                }
                                                                            }
                                                                        });
                                                                }
                                                                if ui
                                                                    .checkbox(&mut sc.run_on_this_pc, "This PC")
                                                                    .changed()
                                                                {
                                                                    changed = true;
                                                                }
                                                            },
                                                        );
                                                    });
                                                    if !sc.run_on_this_pc {
                                                        if ui
                                                            .checkbox(
                                                                &mut sc.clone_each_run,
                                                                "Clone a new VM each run (deleted after run)",
                                                            )
                                                            .changed()
                                                        {
                                                            changed = true;
                                                        }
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
                                                    egui::Layout::right_to_left(egui::Align::Center),
                                                    |ui| {
                                                        if ui
                                                            .button(
                                                                egui::RichText::new("Delete Script")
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
                                            // CLEAN VMPAL OVERVIEW + CODE PREVIEW + RUN HISTORY
                                            let sc = self.store.scripts[sidx].clone();

                                            ui.horizontal(|ui| {
                                                ui.label(
                                                    egui::RichText::new("SCRIPT")
                                                        .size(11.0)
                                                        .strong()
                                                        .color(p.fg_secondary),
                                                );
                                                ui.with_layout(
                                                    egui::Layout::right_to_left(egui::Align::Center),
                                                    |ui| {
                                                        if ui.small_button("Copy").clicked() {
                                                            ui.ctx().copy_text(sc.body.clone());
                                                            self.set_toast("Copied script.", false);
                                                        }
                                                    },
                                                );
                                            });
                                            ui.add_space(6.0);

                                            // Clean dark code block with compact line numbers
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
                                                                egui::RichText::new(format!("{:>2}", ln + 1))
                                                                    .monospace()
                                                                    .size(11.5)
                                                                    .color(p.fg_tertiary),
                                                            );
                                                            let line_col = if line.trim_start().starts_with('#') {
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

                                            ui.horizontal(|ui| {
                                                ui.label(
                                                    egui::RichText::new(format!(
                                                        "HISTORY ({})",
                                                        sc.runs.len()
                                                    ))
                                                    .size(11.0)
                                                    .strong()
                                                    .color(p.fg_secondary),
                                                );
                                            });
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
                                                    let (status_lbl, status_col) = match run.status {
                                                        ScriptRunStatus::Passed => ("Passed", p.green),
                                                        ScriptRunStatus::Failed => ("Failed", p.red),
                                                        ScriptRunStatus::Running => ("Running", p.orange),
                                                        ScriptRunStatus::Stopped => ("Stopped", p.fg_secondary),
                                                    };
                                                    egui::Frame::NONE
                                                        .fill(p.card_bg)
                                                        .stroke(Stroke::new(1.0_f32, p.border))
                                                        .corner_radius(CornerRadius::same(10))
                                                        .inner_margin(Margin::same(12))
                                                        .show(ui, |ui| {
                                                            ui.set_width(ui.available_width());
                                                            ui.horizontal(|ui| {
                                                                ui.spacing_mut().item_spacing.x = 6.0;
                                                                let (dr, _) = ui.allocate_exact_size(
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
                                                                        run.target_label, run.duration_ms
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
                                                                                    .format("%H:%M:%S")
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
                                                                .corner_radius(CornerRadius::same(6))
                                                                .inner_margin(Margin::symmetric(10, 8))
                                                                .show(ui, |ui| {
                                                                    ui.set_width(ui.available_width());
                                                                    ui.label(
                                                                        egui::RichText::new(
                                                                            run.output
                                                                                .chars()
                                                                                .take(400)
                                                                                .collect::<String>(),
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

        // Apply deferred Hub actions
        if create_new_script {
            let script = HubScript {
                id: format!("script-{}", &Uuid::new_v4().to_string()[..6]),
                name: "Untitled Script".to_string(),
                language: ScriptLanguage::Shell,
                color: HubColor::Blue,
                body: "#!/usr/bin/env bash\necho \"Hello from Hub\"\n".to_string(),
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
            let sc = self.store.scripts[idx].clone();
            let target_vm = if !sc.run_on_this_pc {
                sc.target_vm_ids
                    .first()
                    .and_then(|id| self.store.vms.iter().find(|v| &v.id == id))
                    .cloned()
            } else {
                None
            };
            let run = backend::run_hub_script(&self.caps, &sc.body, sc.language, target_vm.as_ref());
            let ok = run.status == ScriptRunStatus::Passed;
            self.store.scripts[idx].runs.insert(0, run);
            self.selected_script_id = Some(sc.id.clone());
            self.hub_editing = false;
            self.persist();
            self.set_toast(
                if ok {
                    format!("“{}” passed.", sc.name)
                } else {
                    format!("“{}” failed.", sc.name)
                },
                !ok,
            );
        }

        if let Some(idx) = delete_script_idx {
            self.store.scripts.remove(idx);
            self.selected_script_id = self.store.scripts.first().map(|s| s.id.clone());
            self.hub_editing = false;
            self.persist();
        }
    }

    // ========================================================================
    // EMPTY STATE (matches VMPal .vmpal-empty-symbol / title / message)
    // ========================================================================
    fn draw_empty_state(
        &mut self,
        ui: &mut Ui,
        p: Palette,
        glyph: &str,
        title: &str,
        message: &str,
        cta: &str,
        on_click: impl FnOnce(&mut Self),
    ) {
        ui.vertical_centered(|ui| {
            ui.add_space(76.0);
            let (rect, _) = ui.allocate_exact_size(Vec2::splat(52.0), egui::Sense::hover());
            ui.painter()
                .rect_stroke(rect, CornerRadius::same(12), Stroke::new(2.0, p.fg_tertiary), StrokeKind::Inside);
            ui.painter().text(
                rect.center(),
                egui::Align2::CENTER_CENTER,
                glyph,
                egui::FontId::proportional(20.0),
                p.fg_tertiary,
            );
            ui.add_space(12.0);
            ui.label(egui::RichText::new(title).size(16.0).strong().color(p.fg_secondary));
            ui.add_space(4.0);
            ui.add_sized(
                [420.0, 36.0],
                egui::Label::new(
                    egui::RichText::new(message)
                        .size(13.5)
                        .color(p.fg_secondary),
                )
                .wrap(),
            );
            ui.add_space(14.0);
            if ui
                .add(
                    egui::Button::new(egui::RichText::new(cta).color(Color32::WHITE))
                        .fill(p.accent),
                )
                .clicked()
            {
                on_click(self);
            }
        });
    }

    // ========================================================================
    // APP SETTINGS MODAL (820x600, 8 exact VMPal panes with gradient icons)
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
                    // Left navigation sidebar (explicit vertical top-down layout)
                    ui.allocate_ui_with_layout(
                        Vec2::new(side_w, avail.y),
                        egui::Layout::top_down(egui::Align::Min),
                        |ui| {
                            egui::Frame::NONE
                                .fill(p.sidebar_bg)
                                .corner_radius(CornerRadius::same(10))
                                .inner_margin(Margin::same(8))
                                .show(ui, |ui| {
                                    ui.set_width((side_w - 16.0).max(160.0));
                                    ui.set_min_height((avail.y - 16.0).max(200.0));
                                    for &pane in AppSettingsPane::all() {
                                        let selected = self.app_settings_pane == pane;
                                        let fill = if selected { p.accent_soft } else { Color32::TRANSPARENT };
                                        let resp = egui::Frame::NONE
                                            .fill(fill)
                                            .corner_radius(CornerRadius::same(8))
                                            .inner_margin(Margin::symmetric(8, 6))
                                            .show(ui, |ui| {
                                                ui.set_width(ui.available_width());
                                                ui.horizontal(|ui| {
                                                    theme::draw_pane_icon(ui, pane.tint(), pane.glyph(), 22.0);
                                                    ui.label(
                                                        egui::RichText::new(pane.title())
                                                            .size(13.0)
                                                            .color(if selected { p.fg } else { p.fg_secondary }),
                                                    );
                                                    if pane == AppSettingsPane::Containers {
                                                        theme::beta_badge(ui, p);
                                                    }
                                                });
                                            })
                                            .response
                                            .interact(egui::Sense::click());
                                        if resp.clicked() {
                                            self.app_settings_pane = pane;
                                            if pane == AppSettingsPane::AiAgents {
                                                self.coding_agents =
                                                    agents::detect_coding_agents(&self.caps.exe_path);
                                            } else if pane == AppSettingsPane::BaseOs {
                                                self.local_isos =
                                                    backend::discover_local_isos(&self.caps.data_dir);
                                            }
                                        }
                                    }
                                });
                        },
                    );

                    ui.add_space(10.0);

                    // Right settings pane content (explicit vertical top-down layout)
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
                                        AppSettingsPane::VirtualMachines => self.draw_settings_vms_pane(ui, p),
                                        AppSettingsPane::Containers => self.draw_settings_containers_pane(ui, p),
                                        AppSettingsPane::Locations => self.draw_settings_locations_pane(ui, p),
                                        AppSettingsPane::BaseOs => self.draw_settings_base_os_pane(ui, p),
                                        AppSettingsPane::AiAgents => self.draw_settings_agents_pane(ui, p),
                                        AppSettingsPane::RemoteControl => self.draw_settings_remote_pane(ui, p),
                                        AppSettingsPane::About => self.draw_settings_about_pane(ui, p),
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
            .stroke(Stroke::new(1.0, p.border))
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
                        ui.label(
                            egui::RichText::new(status)
                                .color(if self.caps.kvm_available { p.green } else { p.orange }),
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
                "Windows and Linux VMs run on QEMU, with Linux's own KVM hypervisor.",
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
            .stroke(Stroke::new(1.0, p.border))
            .corner_radius(CornerRadius::same(10))
            .inner_margin(Margin::same(12))
            .show(ui, |ui| {
                if ui
                    .checkbox(
                        &mut self.store.containers.enabled,
                        "Run Linux containers with the docker / podman command",
                    )
                    .changed()
                {
                    changed = true;
                }
                ui.separator();
                ui.horizontal(|ui| {
                    ui.label("CPU cores");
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
                    ui.label("Memory limit (GB)");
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
            .stroke(Stroke::new(1.0, p.border))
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
                egui::TextEdit::singleline(&mut self.new_location_input)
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

    fn draw_settings_base_os_pane(&mut self, ui: &mut Ui, p: Palette) {
        ui.horizontal(|ui| {
            ui.label(egui::RichText::new("Base OS & ISO Images").size(16.0).strong());
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui
                    .add(
                        egui::Button::new(egui::RichText::new("Add ISO File…").color(Color32::WHITE))
                            .fill(p.accent),
                    )
                    .clicked()
                {
                    if let Some(iso) = backend::pick_iso_file() {
                        let (name, guest) = backend::infer_vm_from_iso(&iso);
                        let sz = backend::disk_file_size(&iso).unwrap_or(0);
                        if !self.store.base_images.iter().any(|b| b.file_path == iso) {
                            self.store.base_images.insert(
                                0,
                                crate::models::BaseOsItem {
                                    id: Uuid::new_v4().to_string(),
                                    name,
                                    guest,
                                    file_path: iso.clone(),
                                    size_bytes: sz,
                                    downloaded: true,
                                },
                            );
                            self.persist();
                            self.set_toast("Added ISO image to Base OS library.", false);
                        }
                    }
                }
                if ui.button("Rescan Downloads").clicked() {
                    self.local_isos = backend::discover_local_isos(&self.caps.data_dir);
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

        // Local ISOs discovered automatically on this PC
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

        // Saved custom ISOs in library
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

    /// THE CORE FEATURE FOR THE USER: Exact VMPal Settings -> AI Agents pane!
    fn draw_settings_agents_pane(&mut self, ui: &mut Ui, p: Palette) {
        ui.label(egui::RichText::new("AI Agents").size(16.0).strong());
        ui.add_space(8.0);

        let mut changed = false;
        // Master toggle
        egui::Frame::NONE
            .fill(p.card_bg)
            .stroke(Stroke::new(1.0, p.border))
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
                "The agents you add can create, change, start, stop and delete VMs, take and revert snapshots, and use VMs that allow agent control: see their screens, use keyboard/mouse, and run commands in them.",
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

        // Real detected Coding Agents list (1-click Add / Update / Remove!)
        let mut install_idx: Option<usize> = None;
        let mut remove_idx: Option<usize> = None;

        egui::Frame::NONE
            .fill(p.card_bg)
            .stroke(Stroke::new(1.0, p.border))
            .corner_radius(CornerRadius::same(10))
            .inner_margin(Margin::same(10))
            .show(ui, |ui| {
                for (i, ag) in self.coding_agents.iter().enumerate() {
                    if i > 0 {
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
                                AgentInstallStatus::NotFound => {
                                    ui.label(
                                        egui::RichText::new("Not found on this PC")
                                            .size(11.5)
                                            .color(p.fg_tertiary),
                                    );
                                }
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
        // Scripts on this PC policy
        egui::Frame::NONE
            .fill(p.card_bg)
            .stroke(Stroke::new(1.0, p.border))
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

        // Live Agent Activity Log
        ui.add_space(12.0);
        ui.label(egui::RichText::new("Recent Agent Activity").size(13.0).strong());
        ui.add_space(4.0);
        egui::Frame::NONE
            .fill(p.view_bg)
            .stroke(Stroke::new(1.0, p.border))
            .corner_radius(CornerRadius::same(8))
            .inner_margin(Margin::same(10))
            .show(ui, |ui| {
                if self.recent_activity.is_empty() {
                    ui.label(
                        egui::RichText::new(
                            "No agent tool calls recorded yet. Add an agent above or run `<binary> list` / `<binary> mcp`.",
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

    fn draw_settings_remote_pane(&mut self, ui: &mut Ui, p: Palette) {
        ui.label(egui::RichText::new("Remote Control").size(16.0).strong());
        ui.add_space(8.0);
        let mut changed = false;
        egui::Frame::NONE
            .fill(p.card_bg)
            .stroke(Stroke::new(1.0, p.border))
            .corner_radius(CornerRadius::same(10))
            .inner_margin(Margin::same(12))
            .show(ui, |ui| {
                if ui
                    .checkbox(
                        &mut self.store.remote_control.enabled,
                        "Allow other computers to connect over Remote Control",
                    )
                    .changed()
                {
                    changed = true;
                }
                ui.separator();
                ui.label(
                    egui::RichText::new("What Other Computers May Do")
                        .size(12.0)
                        .strong()
                        .color(p.fg_secondary),
                );
                changed |= ui
                    .checkbox(&mut self.store.remote_control.see_screen, "See the Screen")
                    .changed();
                changed |= ui
                    .checkbox(
                        &mut self.store.remote_control.mouse_keyboard,
                        "Use the Mouse and Keyboard",
                    )
                    .changed();
                changed |= ui
                    .checkbox(
                        &mut self.store.remote_control.share_clipboard,
                        "Share the Clipboard",
                    )
                    .changed();
                changed |= ui
                    .checkbox(&mut self.store.remote_control.run_commands, "Run Commands")
                    .changed();
                changed |= ui
                    .checkbox(
                        &mut self.store.remote_control.run_admin_commands,
                        "Run Administrator Commands",
                    )
                    .changed();
            });
        if changed {
            self.persist();
        }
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
                    "Windows and Linux virtual machines, containers, scripts, remote computers, and MCP AI agent control powered by QEMU/KVM.",
                )
                .size(12.5)
                .color(p.fg_secondary),
            );
        });
    }

    // ========================================================================
    // VM SETTINGS MODAL (780x540, 5 exact VMPal panes)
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
        let mut open = true;
        let mut changed = false;
        let mut open_global_agents = false;
        let mut ask_take_snap = false;
        let mut revert_snap: Option<String> = None;
        let mut delete_snap: Option<(usize, String)> = None;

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
                    // Left 5-pane sidebar (explicit vertical top-down layout)
                    ui.allocate_ui_with_layout(
                        Vec2::new(side_w, avail.y),
                        egui::Layout::top_down(egui::Align::Min),
                        |ui| {
                            egui::Frame::NONE
                                .fill(p.sidebar_bg)
                                .corner_radius(CornerRadius::same(10))
                                .inner_margin(Margin::same(8))
                                .show(ui, |ui| {
                                    ui.set_width((side_w - 16.0).max(150.0));
                                    ui.set_min_height((avail.y - 16.0).max(200.0));
                                    for &pane in VmSettingsPane::all() {
                                        let selected = self.vm_settings_pane == pane;
                                        let fill = if selected { p.accent_soft } else { Color32::TRANSPARENT };
                                        let resp = egui::Frame::NONE
                                            .fill(fill)
                                            .corner_radius(CornerRadius::same(8))
                                            .inner_margin(Margin::symmetric(8, 6))
                                            .show(ui, |ui| {
                                                ui.set_width(ui.available_width());
                                                ui.horizontal(|ui| {
                                                    theme::draw_pane_icon(ui, pane.tint(), pane.glyph(), 22.0);
                                                    ui.label(
                                                        egui::RichText::new(pane.title())
                                                            .size(13.0)
                                                            .color(if selected { p.fg } else { p.fg_secondary }),
                                                    );
                                                });
                                            })
                                            .response
                                            .interact(egui::Sense::click());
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
                                ui.label(egui::RichText::new("General").size(16.0).strong());
                                ui.add_space(8.0);
                                egui::Frame::NONE
                                    .fill(p.card_bg)
                                    .stroke(Stroke::new(1.0, p.border))
                                    .corner_radius(CornerRadius::same(10))
                                    .inner_margin(Margin::same(12))
                                    .show(ui, |ui| {
                                        ui.horizontal(|ui| {
                                            ui.label("Name");
                                            changed |= ui
                                                .add(egui::TextEdit::singleline(&mut vm.name).desired_width(280.0))
                                                .changed();
                                        });
                                        ui.separator();
                                        ui.horizontal(|ui| {
                                            ui.label("Account User");
                                            changed |= ui
                                                .add(egui::TextEdit::singleline(&mut vm.account_user).desired_width(200.0))
                                                .changed();
                                        });
                                        ui.horizontal(|ui| {
                                            ui.label("ISO Image");
                                            changed |= ui
                                                .add(
                                                    egui::TextEdit::singleline(&mut vm.iso_path)
                                                        .hint_text("Any Linux or Windows .iso file")
                                                        .desired_width(230.0),
                                                )
                                                .changed();
                                            if ui.button("Browse…").clicked() {
                                                if let Some(p_iso) = backend::pick_iso_file() {
                                                    vm.iso_path = p_iso;
                                                    changed = true;
                                                }
                                            }
                                            if !vm.iso_path.is_empty() && ui.small_button("Eject").clicked() {
                                                vm.iso_path.clear();
                                                changed = true;
                                            }
                                        });
                                        ui.separator();
                                        changed |= ui
                                            .checkbox(&mut vm.terminal_only, "Terminal only (headless boot)")
                                            .changed();
                                    });
                            }
                            VmSettingsPane::Hardware => {
                                ui.label(egui::RichText::new("Hardware").size(16.0).strong());
                                ui.add_space(8.0);
                                egui::Frame::NONE
                                    .fill(p.card_bg)
                                    .stroke(Stroke::new(1.0, p.border))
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
                                            let max_ram = self.caps.host_ram_total_mb.max(2048) as u32;
                                            changed |= ui
                                                .add(
                                                    egui::Slider::new(&mut vm.memory_mb, 512..=max_ram)
                                                        .step_by(256.0),
                                                )
                                                .changed();
                                        });
                                        ui.horizontal(|ui| {
                                            ui.label("Disk limit (GB)");
                                            changed |= ui
                                                .add(egui::Slider::new(&mut vm.disk_limit_gb, 4..=256))
                                                .changed();
                                        });
                                        ui.separator();
                                        changed |= ui
                                            .checkbox(&mut vm.gpu_acceleration, "GPU acceleration (virgl)")
                                            .changed();
                                        changed |= ui
                                            .checkbox(&mut vm.nested_virtualization, "Nested virtualization")
                                            .changed();
                                        changed |= ui
                                            .checkbox(&mut vm.speakers_enabled, "Speakers")
                                            .changed();
                                        changed |= ui
                                            .checkbox(&mut vm.microphone_enabled, "Microphone")
                                            .changed();
                                        ui.separator();
                                        ui.horizontal(|ui| {
                                            ui.label("Display");
                                            if ui
                                                .selectable_label(
                                                    vm.display_sizing == DisplaySizing::MatchWindow,
                                                    "Match the window",
                                                )
                                                .clicked()
                                            {
                                                vm.display_sizing = DisplaySizing::MatchWindow;
                                                changed = true;
                                            }
                                            if ui
                                                .selectable_label(
                                                    vm.display_sizing == DisplaySizing::Fixed,
                                                    "Fixed",
                                                )
                                                .clicked()
                                            {
                                                vm.display_sizing = DisplaySizing::Fixed;
                                                changed = true;
                                            }
                                        });
                                        if vm.display_sizing == DisplaySizing::Fixed {
                                            ui.horizontal(|ui| {
                                                ui.label("Resolution (640×480 – 7680×4320)");
                                                changed |= ui
                                                    .add(
                                                        egui::DragValue::new(&mut vm.display_width)
                                                            .range(640..=7680)
                                                            .speed(8),
                                                    )
                                                    .changed();
                                                ui.label("×");
                                                changed |= ui
                                                    .add(
                                                        egui::DragValue::new(&mut vm.display_height)
                                                            .range(480..=4320)
                                                            .speed(8),
                                                    )
                                                    .changed();
                                            });
                                        }
                                        ui.separator();
                                        changed |= ui
                                            .checkbox(&mut vm.network_enabled, "Network access")
                                            .changed();
                                        ui.label(
                                            egui::RichText::new("Port Forwarding")
                                                .size(12.0)
                                                .strong()
                                                .color(p.fg_secondary),
                                        );
                                        let mut rm_pf: Option<usize> = None;
                                        for (pi, pf) in vm.port_forwards.iter().enumerate() {
                                            ui.horizontal(|ui| {
                                                ui.label(format!(
                                                    "{}: localhost:{} → VM:{}",
                                                    pf.label, pf.host_port, pf.guest_port
                                                ));
                                                if ui.small_button("Remove").clicked() {
                                                    rm_pf = Some(pi);
                                                }
                                            });
                                        }
                                        if let Some(pi) = rm_pf {
                                            vm.port_forwards.remove(pi);
                                            changed = true;
                                        }
                                        ui.horizontal(|ui| {
                                            ui.add(
                                                egui::TextEdit::singleline(&mut self.new_pf_label)
                                                    .hint_text("Label")
                                                    .desired_width(100.0),
                                            );
                                            ui.add(
                                                egui::TextEdit::singleline(&mut self.new_pf_host)
                                                    .hint_text("Host port")
                                                    .desired_width(70.0),
                                            );
                                            ui.label("→");
                                            ui.add(
                                                egui::TextEdit::singleline(&mut self.new_pf_guest)
                                                    .hint_text("VM port")
                                                    .desired_width(70.0),
                                            );
                                            if ui.small_button("Add Port").clicked() {
                                                if let (Ok(hp), Ok(gp)) = (
                                                    self.new_pf_host.parse::<u16>(),
                                                    self.new_pf_guest.parse::<u16>(),
                                                ) {
                                                    if hp >= 1024 && gp > 0 {
                                                        vm.port_forwards.push(PortForward {
                                                            id: Uuid::new_v4().to_string(),
                                                            label: if self.new_pf_label.trim().is_empty() {
                                                                format!("Port {}", gp)
                                                            } else {
                                                                self.new_pf_label.trim().to_string()
                                                            },
                                                            host_port: hp,
                                                            guest_port: gp,
                                                        });
                                                        self.new_pf_label.clear();
                                                        changed = true;
                                                    }
                                                }
                                            }
                                        });
                                    });
                            }
                            VmSettingsPane::Sharing => {
                                ui.label(egui::RichText::new("Sharing").size(16.0).strong());
                                ui.add_space(8.0);
                                egui::Frame::NONE
                                    .fill(p.card_bg)
                                    .stroke(Stroke::new(1.0, p.border))
                                    .corner_radius(CornerRadius::same(10))
                                    .inner_margin(Margin::same(12))
                                    .show(ui, |ui| {
                                        ui.label(egui::RichText::new("Shared Folders").strong());
                                        ui.label(
                                            egui::RichText::new(
                                                "Shared folders appear inside the VM at /media/VMPal.",
                                            )
                                            .size(11.5)
                                            .color(p.fg_secondary),
                                        );
                                        let mut rm_sf: Option<usize> = None;
                                        for (si, sf) in vm.shared_folders.iter().enumerate() {
                                            ui.horizontal(|ui| {
                                                ui.label(format!(
                                                    "{} → {} ({})",
                                                    sf.name,
                                                    sf.host_path,
                                                    if sf.read_only { "Read Only" } else { "Read & Write" }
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
                                                egui::TextEdit::singleline(&mut self.new_folder_name)
                                                    .hint_text("Name")
                                                    .desired_width(90.0),
                                            );
                                            ui.add(
                                                egui::TextEdit::singleline(&mut self.new_folder_path)
                                                    .hint_text("/host/folder")
                                                    .desired_width(180.0),
                                            );
                                            ui.checkbox(&mut self.new_folder_ro, "RO");
                                            if ui.small_button("Add Folder…").clicked()
                                                && !self.new_folder_path.trim().is_empty()
                                            {
                                                let nm = if self.new_folder_name.trim().is_empty() {
                                                    "Shared".to_string()
                                                } else {
                                                    self.new_folder_name.trim().to_string()
                                                };
                                                vm.shared_folders.push(SharedFolder {
                                                    id: Uuid::new_v4().to_string(),
                                                    name: nm,
                                                    host_path: self.new_folder_path.trim().to_string(),
                                                    read_only: self.new_folder_ro,
                                                });
                                                self.new_folder_name.clear();
                                                self.new_folder_path.clear();
                                                changed = true;
                                            }
                                        });
                                        ui.separator();
                                        changed |= ui
                                            .checkbox(
                                                &mut vm.clipboard_enabled,
                                                "Clipboard — Copy and paste between this PC and the VM",
                                            )
                                            .changed();
                                        changed |= ui
                                            .checkbox(
                                                &mut vm.drag_and_drop_enabled,
                                                "Drag and drop — Drag files into the VM's window",
                                            )
                                            .changed();
                                    });
                            }
                            VmSettingsPane::Snapshots => {
                                ui.horizontal(|ui| {
                                    ui.label(egui::RichText::new("Snapshots").size(16.0).strong());
                                    ui.with_layout(
                                        egui::Layout::right_to_left(egui::Align::Center),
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
                                    .stroke(Stroke::new(1.0, p.border))
                                    .corner_radius(CornerRadius::same(10))
                                    .inner_margin(Margin::same(12))
                                    .show(ui, |ui| {
                                        if vm.snapshots.is_empty() {
                                            ui.label(
                                                egui::RichText::new("No snapshots yet.")
                                                    .color(p.fg_secondary),
                                            );
                                        } else {
                                            for (si, snap) in vm.snapshots.iter().enumerate() {
                                                if si > 0 {
                                                    ui.separator();
                                                }
                                                ui.horizontal(|ui| {
                                                    ui.vertical(|ui| {
                                                        ui.label(egui::RichText::new(&snap.name).strong());
                                                        ui.label(
                                                            egui::RichText::new(format!(
                                                                "{} · {} · {}",
                                                                snap.created_at.format("%Y-%m-%d %H:%M"),
                                                                if snap.while_running { "Running" } else { "Shut down" },
                                                                if snap.size_bytes == 0 {
                                                                    "Takes no space yet".into()
                                                                } else {
                                                                    backend::format_bytes(snap.size_bytes)
                                                                }
                                                            ))
                                                            .size(11.5)
                                                            .color(p.fg_secondary),
                                                        );
                                                    });
                                                    ui.with_layout(
                                                        egui::Layout::right_to_left(egui::Align::Center),
                                                        |ui| {
                                                            if ui.small_button("Delete").clicked() {
                                                                delete_snap =
                                                                    Some((si, snap.name.clone()));
                                                            }
                                                            if ui.small_button("Revert").clicked() {
                                                                revert_snap = Some(snap.name.clone());
                                                            }
                                                        },
                                                    );
                                                });
                                            }
                                        }
                                    });
                            }
                            VmSettingsPane::AiAgents => {
                                ui.label(egui::RichText::new("AI Agents").size(16.0).strong());
                                ui.add_space(8.0);
                                egui::Frame::NONE
                                    .fill(p.card_bg)
                                    .stroke(Stroke::new(1.0, p.border))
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
                                                egui::Layout::right_to_left(egui::Align::Center),
                                                |ui| {
                                                    if ui.button("Configure for All VMs…").clicked() {
                                                        open_global_agents = true;
                                                    }
                                                },
                                            );
                                        });
                                    });
                                ui.add_space(6.0);
                                ui.label(
                                    egui::RichText::new(
                                        "The agents you connect can see this VM's screen, use its keyboard and mouse, take/revert snapshots, and run commands in it. Changes apply right away.",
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
        if open_global_agents {
            self.app_settings_pane = AppSettingsPane::AiAgents;
            self.show_app_settings = true;
        }
        if ask_take_snap {
            let count = self.store.vms[vm_idx].snapshots.len() + 1;
            self.snapshot_name_input = format!("Snapshot {}", count);
            self.snapshot_modal_vm_id = Some(target_id.clone());
        }
        if let Some(sname) = revert_snap {
            let vm = self.store.vms[vm_idx].clone();
            match backend::revert_qcow2_snapshot(&self.caps, &vm, &sname) {
                Ok(_) => self.set_toast(format!("Reverted \"{}\" to \"{}\".", vm.name, sname), false),
                Err(e) => self.set_toast(e, true),
            }
        }
        if let Some((si, sname)) = delete_snap {
            let vm = self.store.vms[vm_idx].clone();
            let _ = backend::delete_qcow2_snapshot(&self.caps, &vm, &sname);
            self.store.vms[vm_idx].snapshots.remove(si);
            self.persist();
            self.set_toast(format!("Deleted snapshot \"{}\".", sname), false);
        }
        if !open {
            self.vm_settings_target_id = None;
        }
    }

    // ========================================================================
    // NEW VIRTUAL MACHINE MODAL (480px wide, matches VMPal NewMachineDialog)
    // ========================================================================
    fn draw_new_vm_modal(&mut self, ctx: &egui::Context, p: Palette) {
        if !self.show_new_vm {
            return;
        }
        let mut open = self.show_new_vm;
        let mut do_create = false;
        let mut cancel_clicked = false;

        egui::Window::new("New Virtual Machine")
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .default_size([520.0, 500.0])
            .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
            .show(ctx, |ui| {
                egui::ScrollArea::vertical()
                    .id_salt("new_vm_modal_scroll")
                    .max_height(460.0)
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
                                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                        egui::ComboBox::from_id_salt("new_vm_os")
                                            .selected_text(self.new_vm.guest.label())
                                            .show_ui(ui, |ui| {
                                                for &g in GuestOs::all() {
                                                    if ui
                                                        .selectable_label(self.new_vm.guest == g, g.label())
                                                        .clicked()
                                                    {
                                                        self.new_vm.guest = g;
                                                        let (c, r, d) = g.default_hardware();
                                                        self.new_vm.cpu_count = c.min(self.caps.host_cpus.max(1));
                                                        self.new_vm.memory_mb =
                                                            r.min(self.caps.host_ram_total_mb.max(1024) as u32);
                                                        self.new_vm.disk_limit_gb = d;
                                                        self.new_vm.gpu_acceleration = !g.is_windows();
                                                        if self.new_vm.iso_path.is_empty() {
                                                            self.new_vm.name = g.label().to_string();
                                                        }
                                                    }
                                                }
                                            });
                                    });
                                });
                                ui.separator();
                                ui.horizontal(|ui| {
                                    ui.label("ISO Image");
                                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                        if ui.button("Choose ISO…").clicked() {
                                            if let Some(path) = backend::pick_iso_file() {
                                                self.new_vm.apply_iso(
                                                    path,
                                                    self.caps.host_cpus,
                                                    self.caps.host_ram_total_mb,
                                                );
                                            }
                                        }
                                        ui.add(
                                            egui::TextEdit::singleline(&mut self.new_vm.iso_path)
                                                .hint_text("Any Linux .iso (Ubuntu, Debian, Fedora, Arch, Alpine…)")
                                                .desired_width(250.0),
                                        );
                                    });
                                });
                                if !self.new_vm.iso_path.trim().is_empty() {
                                    if let Some(sz) = backend::disk_file_size(self.new_vm.iso_path.trim()) {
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
                                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                        ui.add(
                                            egui::TextEdit::singleline(&mut self.new_vm.name)
                                                .desired_width(280.0),
                                        );
                                    });
                                });
                            });

                        ui.add_space(10.0);
                        ui.label(egui::RichText::new("Account").size(12.0).strong().color(p.fg_secondary));
                        egui::Frame::NONE
                            .fill(p.card_bg)
                            .stroke(Stroke::new(1.0_f32, p.border))
                            .corner_radius(CornerRadius::same(10))
                            .inner_margin(Margin::same(12))
                            .show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                ui.horizontal(|ui| {
                                    ui.label("User name");
                                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                        ui.add(
                                            egui::TextEdit::singleline(&mut self.new_vm.account_user)
                                                .desired_width(240.0),
                                        );
                                    });
                                });
                                ui.horizontal(|ui| {
                                    ui.label("Password");
                                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                        ui.add(
                                            egui::TextEdit::singleline(&mut self.new_vm.account_password)
                                                .password(true)
                                                .hint_text("Optional")
                                                .desired_width(240.0),
                                        );
                                    });
                                });
                            });

                        ui.add_space(10.0);
                        ui.label(egui::RichText::new("Hardware").size(12.0).strong().color(p.fg_secondary));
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
                                    ui.add(egui::Slider::new(&mut self.new_vm.disk_limit_gb, 4..=256));
                                });
                                ui.checkbox(&mut self.new_vm.gpu_acceleration, "GPU acceleration");
                                ui.checkbox(
                                    &mut self.new_vm.agent_control,
                                    "Allow AI agent control of this VM",
                                );
                            });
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

        if cancel_clicked {
            open = false;
        }
        if do_create && !self.new_vm.name.trim().is_empty() {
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
            let ssh_port = self.next_free_ssh_port();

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
                clipboard_enabled: true,
                drag_and_drop_enabled: true,
                terminal_only: self.new_vm.iso_path.trim().is_empty()
                    && (self.new_vm.guest == GuestOs::AlpineLinux
                        || self.new_vm.guest == GuestOs::UbuntuServer),
                display_sizing: DisplaySizing::MatchWindow,
                display_width: 1440,
                display_height: 900,
                display_scale: 2.0,
                account_user: if self.new_vm.account_user.trim().is_empty() {
                    "developer".to_string()
                } else {
                    self.new_vm.account_user.trim().to_string()
                },
                account_password_saved: !self.new_vm.account_password.is_empty(),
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

            let _ = backend::create_disk_image(&self.caps, &vm);
            self.store.vms.push(vm);
            self.selected_vm_id = Some(id);
            self.persist();
            self.set_toast(format!("Created VM \"{}\".", name), false);
            open = false;
        }
        self.show_new_vm = open;
    }

    // ========================================================================
    // ADD COMPUTER, SNAPSHOT & CONTAINER GALLERY MODALS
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
                .fixed_size([380.0, 140.0])
                .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
                .show(ctx, |ui| {
                    ui.label("Enter a name for the snapshot.");
                    ui.add_space(6.0);
                    ui.add(
                        egui::TextEdit::singleline(&mut self.snapshot_name_input)
                            .desired_width(f32::INFINITY),
                    );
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
            if do_snap && !self.snapshot_name_input.trim().is_empty() {
                let name = self.snapshot_name_input.trim().to_string();
                self.take_snapshot(&vm_id, &name);
                open = false;
            }
            if !open {
                self.snapshot_modal_vm_id = None;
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
                .fixed_size([440.0, 290.0])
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
                                        .selectable_label(self.new_computer.transport == t, t.label())
                                        .clicked()
                                    {
                                        self.new_computer.transport = t;
                                    }
                                }
                            });
                    });
                    ui.horizontal(|ui| {
                        ui.label("Name");
                        ui.add(
                            egui::TextEdit::singleline(&mut self.new_computer.name)
                                .hint_text("Studio Workstation")
                                .desired_width(260.0),
                        );
                    });
                    ui.horizontal(|ui| {
                        ui.label("Address");
                        ui.add(
                            egui::TextEdit::singleline(&mut self.new_computer.address)
                                .hint_text("192.168.1.20 or studio-mac.local")
                                .desired_width(260.0),
                        );
                    });
                    ui.horizontal(|ui| {
                        ui.label("User name");
                        ui.add(
                            egui::TextEdit::singleline(&mut self.new_computer.username)
                                .desired_width(140.0),
                        );
                        ui.label("Port");
                        ui.add(
                            egui::TextEdit::singleline(&mut self.new_computer.port)
                                .desired_width(60.0),
                        );
                    });
                    ui.checkbox(&mut self.new_computer.use_ssh_key, "Sign in with SSH key");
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
            if do_add && !self.new_computer.address.trim().is_empty() {
                let comp = RemoteComputer {
                    id: Uuid::new_v4().to_string(),
                    name: if self.new_computer.name.trim().is_empty() {
                        self.new_computer.address.trim().to_string()
                    } else {
                        self.new_computer.name.trim().to_string()
                    },
                    address: self.new_computer.address.trim().to_string(),
                    port: self.new_computer.port.parse().unwrap_or(22),
                    username: self.new_computer.username.trim().to_string(),
                    transport: self.new_computer.transport,
                    use_ssh_key: self.new_computer.use_ssh_key,
                    key_path: self.new_computer.key_path.clone(),
                    cf_client_id: String::new(),
                    state: RemoteConnectionState::Disconnected,
                    last_connected: None,
                };
                self.store.remote_computers.push(comp);
                self.persist();
                open = false;
            }
            self.show_add_computer = open;
        }

        // New Container Gallery Modal (.vmpal-gallery-search + .vmpal-gallery-card)
        if self.show_container_gallery {
            let mut open = self.show_container_gallery;
            let mut run_spec: Option<(String, Option<u16>)> = None;

            egui::Window::new("New Container")
                .open(&mut open)
                .collapsible(false)
                .resizable(true)
                .default_size([640.0, 440.0])
                .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
                .show(ctx, |ui| {
                    // Capsule search field (.vmpal-gallery-search)
                    egui::Frame::NONE
                        .fill(p.capsule_fill)
                        .corner_radius(CornerRadius::same(18))
                        .inner_margin(Margin::symmetric(12, 6))
                        .show(ui, |ui| {
                            ui.add(
                                egui::TextEdit::singleline(&mut self.gallery_search)
                                    .frame(false)
                                    .hint_text("Search images, or paste an image such as nginx or postgres:16")
                                    .desired_width(f32::INFINITY),
                            );
                        });
                    ui.add_space(10.0);

                    let q = self.gallery_search.trim().to_lowercase();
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
                                .stroke(Stroke::new(1.0, p.border))
                                .corner_radius(CornerRadius::same(8))
                                .inner_margin(Margin::same(10))
                                .show(ui, |ui| {
                                    ui.horizontal(|ui| {
                                        let col = Color32::from_rgb(img.tint[0], img.tint[1], img.tint[2]);
                                        let (rect, _) = ui.allocate_exact_size(
                                            Vec2::splat(34.0),
                                            egui::Sense::hover(),
                                        );
                                        ui.painter().rect_filled(rect, CornerRadius::same(6), col);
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
                                                    .add(
                                                        egui::Button::new(
                                                            egui::RichText::new("Create")
                                                                .color(Color32::WHITE),
                                                        )
                                                        .fill(p.accent),
                                                    )
                                                    .clicked()
                                                {
                                                    let p_opt = if img.default_port > 0 {
                                                        Some(img.default_port)
                                                    } else {
                                                        None
                                                    };
                                                    run_spec = Some((
                                                        format!("{}:{}", img.name, img.tag),
                                                        p_opt,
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

            if let Some((image_ref, port)) = run_spec {
                let hp = port.map(|cp| if cp < 1024 { cp + 8000 } else { cp });
                match backend::container_run(&self.caps, &image_ref, None, hp, port) {
                    Ok(_) => {
                        self.set_toast(format!("Started container from {}.", image_ref), false);
                        self.refresh_containers();
                        open = false;
                    }
                    Err(e) => self.set_toast(e, true),
                }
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

        self.handle_shortcuts(ctx);
        self.poll_external_changes();
        self.tracker.sync(&self.store.vms);

        let p = theme::apply_theme(ctx, self.store.dark_mode);

        self.draw_headerbar(ctx, p);
        self.draw_footer(ctx, p);

        egui::CentralPanel::default()
            .frame(egui::Frame::NONE.fill(p.window_bg))
            .show(ctx, |ui| match self.section {
                MainSection::Machines => self.draw_machines_section(ui, p),
                MainSection::Remote => self.draw_remote_section(ui, p),
                MainSection::Containers => self.draw_containers_section(ui, p),
                MainSection::Hub => self.draw_hub_section(ui, p),
            });

        self.draw_app_settings_modal(ctx, p);
        self.draw_vm_settings_modal(ctx, p);
        self.draw_new_vm_modal(ctx, p);
        self.draw_auxiliary_modals(ctx, p);

        // Keep live updates smooth when any VM is active
        if self.store.vms.iter().any(|v| self.tracker.phase(&v.id).is_active()) {
            ctx.request_repaint_after(Duration::from_millis(500));
        }
    }
}
