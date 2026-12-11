use crate::backend;
use crate::models::{
    AgentActivityEvent, DisplaySizing, GuestOs, HostCapabilities, HostScriptsPolicy, LibraryStore,
    PortForward, VmConfig, VmSnapshot,
};
use chrono::Utc;
use serde_json::{json, Value};
use std::fs;
use std::io::{self, BufRead, Write};
use std::path::{Path, PathBuf};
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AgentConfigFormat {
    JsonMcpServers, // { "mcpServers": { "vm-studio": { "command": ..., "args": ["mcp"] } } }
    JsonServers,    // VS Code: { "servers": { "vm-studio": { "type": "stdio", "command": ..., "args": ["mcp"] } } }
    JsonLocalMcp,   // OpenCode / Kilo: { "mcp": { "vm-studio": { "type": "local", "command": [exe, "mcp"], "enabled": true } } }
    TomlMcpServers, // Codex: [mcp_servers.vm_studio]
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AgentInstallStatus {
    NotFound,
    Available,
    Added,
    Outdated,
}

#[derive(Debug, Clone)]
pub struct CodingAgentEntry {
    pub id: &'static str,
    pub name: &'static str,
    pub config_path: PathBuf,
    pub detect_dir: PathBuf,
    pub format: AgentConfigFormat,
    pub status: AgentInstallStatus,
}

const SERVER_KEY: &str = "vm-studio";
const TOML_KEY: &str = "vm_studio";

pub fn detect_coding_agents(exe_path: &Path) -> Vec<CodingAgentEntry> {
    let home = dirs::home_dir().unwrap_or_else(|| PathBuf::from("."));
    let config_home = dirs::config_dir().unwrap_or_else(|| home.join(".config"));
    let codex_home = std::env::var("CODEX_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|_| home.join(".codex"));
    let copilot_home = std::env::var("COPILOT_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|_| home.join(".copilot"));

    let specs: Vec<(&'static str, &'static str, PathBuf, PathBuf, AgentConfigFormat)> = vec![
        (
            "claude-code",
            "Claude Code",
            home.join(".claude.json"),
            home.join(".claude"),
            AgentConfigFormat::JsonMcpServers,
        ),
        (
            "codex",
            "Codex",
            codex_home.join("config.toml"),
            codex_home.clone(),
            AgentConfigFormat::TomlMcpServers,
        ),
        (
            "antigravity",
            "Antigravity",
            home.join(".gemini/antigravity/mcp_config.json"),
            home.join(".gemini"),
            AgentConfigFormat::JsonMcpServers,
        ),
        (
            "cursor",
            "Cursor",
            home.join(".cursor/mcp.json"),
            home.join(".cursor"),
            AgentConfigFormat::JsonMcpServers,
        ),
        (
            "vscode-copilot",
            "VS Code (GitHub Copilot)",
            config_home.join("Code/User/mcp.json"),
            config_home.join("Code"),
            AgentConfigFormat::JsonServers,
        ),
        (
            "grok-build",
            "Grok Build",
            home.join(".grok/mcp_config.json"),
            home.join(".grok"),
            AgentConfigFormat::JsonMcpServers,
        ),
        (
            "cline",
            "Cline",
            home.join(".cline/data/settings/cline_mcp_settings.json"),
            home.join(".cline"),
            AgentConfigFormat::JsonMcpServers,
        ),
        (
            "opencode",
            "OpenCode",
            config_home.join("opencode/opencode.json"),
            home.join(".opencode"),
            AgentConfigFormat::JsonLocalMcp,
        ),
        (
            "kilo-code",
            "Kilo Code",
            config_home.join("kilo/kilo.json"),
            config_home.join("kilo"),
            AgentConfigFormat::JsonLocalMcp,
        ),
        (
            "kiro",
            "Kiro",
            home.join(".kiro/settings/mcp.json"),
            home.join(".kiro"),
            AgentConfigFormat::JsonMcpServers,
        ),
        (
            "copilot-cli",
            "GitHub Copilot CLI",
            copilot_home.join("mcp-config.json"),
            copilot_home.clone(),
            AgentConfigFormat::JsonMcpServers,
        ),
        (
            "factory-droid",
            "Factory Droid",
            home.join(".factory/mcp.json"),
            home.join(".factory"),
            AgentConfigFormat::JsonMcpServers,
        ),
        (
            "augment-code",
            "Augment Code",
            home.join(".augment/settings.json"),
            home.join(".augment"),
            AgentConfigFormat::JsonMcpServers,
        ),
    ];

    let exe_str = exe_path.to_string_lossy().to_string();

    specs
        .into_iter()
        .map(|(id, name, config_path, detect_dir, format)| {
            let status = inspect_agent_status(&config_path, &detect_dir, format, &exe_str);
            CodingAgentEntry {
                id,
                name,
                config_path,
                detect_dir,
                format,
                status,
            }
        })
        .collect()
}

fn inspect_agent_status(
    config_path: &Path,
    detect_dir: &Path,
    format: AgentConfigFormat,
    exe_str: &str,
) -> AgentInstallStatus {
    let installed = detect_dir.exists() || config_path.exists();
    if !installed {
        return AgentInstallStatus::NotFound;
    }
    let Ok(raw) = fs::read_to_string(config_path) else {
        return AgentInstallStatus::Available;
    };
    match format {
        AgentConfigFormat::TomlMcpServers => {
            let header = format!("[mcp_servers.{}]", TOML_KEY);
            if !raw.contains(&header) {
                return AgentInstallStatus::Available;
            }
            if raw.contains(exe_str) {
                AgentInstallStatus::Added
            } else {
                AgentInstallStatus::Outdated
            }
        }
        AgentConfigFormat::JsonMcpServers
        | AgentConfigFormat::JsonServers
        | AgentConfigFormat::JsonLocalMcp => {
            let Ok(val) = serde_json::from_str::<Value>(&raw) else {
                return AgentInstallStatus::Available;
            };
            let container_key = match format {
                AgentConfigFormat::JsonMcpServers => "mcpServers",
                AgentConfigFormat::JsonServers => "servers",
                AgentConfigFormat::JsonLocalMcp => "mcp",
                AgentConfigFormat::TomlMcpServers => unreachable!(),
            };
            let Some(entry) = val.get(container_key).and_then(|o| o.get(SERVER_KEY)) else {
                return AgentInstallStatus::Available;
            };
            let current_cmd = match format {
                AgentConfigFormat::JsonLocalMcp => entry
                    .get("command")
                    .and_then(|c| c.as_array())
                    .and_then(|a| a.first())
                    .and_then(|v| v.as_str()),
                _ => entry.get("command").and_then(|c| c.as_str()),
            };
            if current_cmd == Some(exe_str) {
                AgentInstallStatus::Added
            } else {
                AgentInstallStatus::Outdated
            }
        }
    }
}

pub fn install_coding_agent(agent: &CodingAgentEntry, exe_path: &Path) -> Result<(), String> {
    if let Some(parent) = agent.config_path.parent() {
        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    if agent.config_path.exists() {
        let backup = PathBuf::from(format!("{}.vmstudio-backup", agent.config_path.display()));
        let _ = fs::copy(&agent.config_path, &backup);
    }

    let exe_str = exe_path.to_string_lossy().to_string();

    match agent.format {
        AgentConfigFormat::TomlMcpServers => {
            let existing = fs::read_to_string(&agent.config_path).unwrap_or_default();
            let cleaned = remove_toml_table(&existing, &format!("mcp_servers.{}", TOML_KEY));
            let escaped = exe_str.replace('\\', "\\\\").replace('"', "\\\"");
            let mut out = cleaned.trim_end().to_string();
            if !out.is_empty() {
                out.push_str("\n\n");
            }
            out.push_str(&format!(
                "[mcp_servers.{}]\ncommand = \"{}\"\nargs = [\"mcp\"]\n",
                TOML_KEY, escaped
            ));
            fs::write(&agent.config_path, out).map_err(|e| e.to_string())
        }
        AgentConfigFormat::JsonMcpServers
        | AgentConfigFormat::JsonServers
        | AgentConfigFormat::JsonLocalMcp => {
            let mut root = if agent.config_path.exists() {
                let raw = fs::read_to_string(&agent.config_path).map_err(|e| e.to_string())?;
                if raw.trim().is_empty() {
                    json!({})
                } else {
                    serde_json::from_str::<Value>(&raw)
                        .map_err(|_| format!("{} isn't a valid JSON object.", agent.config_path.display()))?
                }
            } else {
                json!({})
            };
            let obj = root
                .as_object_mut()
                .ok_or_else(|| format!("{} isn't a JSON object.", agent.config_path.display()))?;

            let (container_key, entry_val) = match agent.format {
                AgentConfigFormat::JsonMcpServers => (
                    "mcpServers",
                    json!({ "command": exe_str, "args": ["mcp"] }),
                ),
                AgentConfigFormat::JsonServers => (
                    "servers",
                    json!({ "type": "stdio", "command": exe_str, "args": ["mcp"] }),
                ),
                AgentConfigFormat::JsonLocalMcp => (
                    "mcp",
                    json!({ "type": "local", "command": [exe_str, "mcp"], "enabled": true }),
                ),
                AgentConfigFormat::TomlMcpServers => unreachable!(),
            };

            let container = obj
                .entry(container_key.to_string())
                .or_insert_with(|| json!({}));
            let container_obj = container
                .as_object_mut()
                .ok_or_else(|| format!("\"{}\" isn't a JSON object.", container_key))?;
            container_obj.insert(SERVER_KEY.to_string(), entry_val);

            let pretty = serde_json::to_string_pretty(&root).map_err(|e| e.to_string())?;
            fs::write(&agent.config_path, pretty).map_err(|e| e.to_string())
        }
    }
}

pub fn remove_coding_agent(agent: &CodingAgentEntry) -> Result<(), String> {
    if !agent.config_path.exists() {
        return Ok(());
    }
    let raw = fs::read_to_string(&agent.config_path).map_err(|e| e.to_string())?;
    match agent.format {
        AgentConfigFormat::TomlMcpServers => {
            let cleaned = remove_toml_table(&raw, &format!("mcp_servers.{}", TOML_KEY));
            fs::write(&agent.config_path, cleaned).map_err(|e| e.to_string())
        }
        AgentConfigFormat::JsonMcpServers
        | AgentConfigFormat::JsonServers
        | AgentConfigFormat::JsonLocalMcp => {
            let mut root: Value = serde_json::from_str(&raw).map_err(|e| e.to_string())?;
            let container_key = match agent.format {
                AgentConfigFormat::JsonMcpServers => "mcpServers",
                AgentConfigFormat::JsonServers => "servers",
                AgentConfigFormat::JsonLocalMcp => "mcp",
                AgentConfigFormat::TomlMcpServers => unreachable!(),
            };
            if let Some(c) = root.get_mut(container_key).and_then(|v| v.as_object_mut()) {
                c.remove(SERVER_KEY);
            }
            let pretty = serde_json::to_string_pretty(&root).map_err(|e| e.to_string())?;
            fs::write(&agent.config_path, pretty).map_err(|e| e.to_string())
        }
    }
}

fn remove_toml_table(text: &str, table: &str) -> String {
    let exact = format!("[{}]", table);
    let prefix = format!("[{}.", table);
    let mut out = Vec::new();
    let mut skipping = false;
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('[') && trimmed.ends_with(']') {
            skipping = trimmed == exact || trimmed.starts_with(&prefix);
        }
        if !skipping {
            out.push(line);
        }
    }
    out.join("\n")
}

// ============================================================================
// REAL MCP JSON-RPC 2.0 SERVER OVER STDIO
// ============================================================================

pub fn serve_mcp() -> i32 {
    let caps = backend::detect_host_capabilities();
    let stdin = io::stdin();
    let stdout = io::stdout();
    let mut out = stdout.lock();

    for line_res in stdin.lock().lines() {
        let Ok(line) = line_res else { break };
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Ok(req) = serde_json::from_str::<Value>(trimmed) else {
            let err = json!({
                "jsonrpc": "2.0",
                "id": Value::Null,
                "error": { "code": -32700, "message": "Parse error" }
            });
            let _ = writeln!(out, "{}", err);
            let _ = out.flush();
            continue;
        };

        let id = req.get("id").cloned();
        let method = req.get("method").and_then(|m| m.as_str()).unwrap_or("");
        let params = req.get("params").cloned().unwrap_or_else(|| json!({}));

        // JSON-RPC notifications have no id and expect no response
        if id.is_none() && method.starts_with("notifications/") {
            continue;
        }

        let response = match method {
            "initialize" => json!({
                "jsonrpc": "2.0",
                "id": id.unwrap_or(Value::Null),
                "result": {
                    "protocolVersion": "2024-11-05",
                    "capabilities": { "tools": {} },
                    "serverInfo": {
                        "name": "vm-studio",
                        "version": env!("CARGO_PKG_VERSION")
                    }
                }
            }),
            "ping" => json!({
                "jsonrpc": "2.0",
                "id": id.unwrap_or(Value::Null),
                "result": {}
            }),
            "tools/list" => json!({
                "jsonrpc": "2.0",
                "id": id.unwrap_or(Value::Null),
                "result": { "tools": mcp_tool_definitions() }
            }),
            "tools/call" => {
                let tool_name = params.get("name").and_then(|v| v.as_str()).unwrap_or("");
                let args = params
                    .get("arguments")
                    .cloned()
                    .unwrap_or_else(|| json!({}));
                let result = dispatch_mcp_tool(&caps, "mcp", tool_name, &args);
                json!({
                    "jsonrpc": "2.0",
                    "id": id.unwrap_or(Value::Null),
                    "result": result
                })
            }
            _ => json!({
                "jsonrpc": "2.0",
                "id": id.unwrap_or(Value::Null),
                "error": { "code": -32601, "message": format!("Method not found: {}", method) }
            }),
        };

        let _ = writeln!(out, "{}", response);
        let _ = out.flush();
    }
    0
}

fn mcp_tool_definitions() -> Value {
    json!([
        {
            "name": "vmpal_list_vms",
            "description": "List all virtual machines in the library with their state, CPU, memory, disk, SSH port, and agent control setting.",
            "inputSchema": { "type": "object", "properties": {} }
        },
        {
            "name": "vmpal_get_vm",
            "description": "Get full configuration, runtime status, snapshots, shared folders, and port forwards for a virtual machine by name or ID.",
            "inputSchema": {
                "type": "object",
                "properties": { "vm": { "type": "string", "description": "VM name or ID" } },
                "required": ["vm"]
            }
        },
        {
            "name": "vmpal_create_vm",
            "description": "Create a new virtual machine with a real qcow2 disk image and agent control enabled.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "name": { "type": "string" },
                    "os": { "type": "string", "enum": ["custom", "linux", "ubuntu", "ubuntu-server", "debian", "fedora", "arch", "alpine", "windows"] },
                    "cpus": { "type": "integer", "minimum": 1 },
                    "memory_mb": { "type": "integer", "minimum": 512 },
                    "disk_gb": { "type": "integer", "minimum": 4 },
                    "iso_path": { "type": "string", "description": "Path to any Linux or Windows .iso image" },
                    "agent_control": { "type": "boolean" }
                },
                "required": ["name"]
            }
        },
        {
            "name": "vmpal_update_vm",
            "description": "Update a VM's hardware settings or toggle agent control.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "vm": { "type": "string" },
                    "cpus": { "type": "integer" },
                    "memory_mb": { "type": "integer" },
                    "disk_gb": { "type": "integer" },
                    "agent_control": { "type": "boolean" },
                    "gpu_acceleration": { "type": "boolean" },
                    "iso_path": { "type": "string" }
                },
                "required": ["vm"]
            }
        },
        {
            "name": "vmpal_start_vm",
            "description": "Start a virtual machine with QEMU/KVM, QMP control socket, and SSH port forwarding.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "vm": { "type": "string" },
                    "headless": { "type": "boolean", "description": "Run without a GUI display window (default true for agents)" }
                },
                "required": ["vm"]
            }
        },
        {
            "name": "vmpal_stop_vm",
            "description": "Shut down or force-stop a running virtual machine.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "vm": { "type": "string" },
                    "force": { "type": "boolean" }
                },
                "required": ["vm"]
            }
        },
        {
            "name": "vmpal_pause_vm",
            "description": "Pause execution of a running VM via QMP.",
            "inputSchema": {
                "type": "object",
                "properties": { "vm": { "type": "string" } },
                "required": ["vm"]
            }
        },
        {
            "name": "vmpal_suspend_vm",
            "description": "Suspend a running VM to disk (saves RAM & device state to state.qemu so starting resumes right where it left off).",
            "inputSchema": {
                "type": "object",
                "properties": { "vm": { "type": "string" } },
                "required": ["vm"]
            }
        },
        {
            "name": "vmpal_clone_vm",
            "description": "Clone a stopped virtual machine and its qcow2 disk image.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "vm": { "type": "string" },
                    "name": { "type": "string", "description": "Optional name for the cloned VM" }
                },
                "required": ["vm"]
            }
        },
        {
            "name": "vmpal_restart_vm",
            "description": "Restart or resume a running VM via QMP.",
            "inputSchema": {
                "type": "object",
                "properties": { "vm": { "type": "string" } },
                "required": ["vm"]
            }
        },
        {
            "name": "vmpal_delete_vm",
            "description": "Stop and remove a VM from the library.",
            "inputSchema": {
                "type": "object",
                "properties": { "vm": { "type": "string" } },
                "required": ["vm"]
            }
        },
        {
            "name": "vmpal_status",
            "description": "Check whether a VM is running, QMP reachable, and ready for agent commands.",
            "inputSchema": {
                "type": "object",
                "properties": { "vm": { "type": "string" } },
                "required": ["vm"]
            }
        },
        {
            "name": "vmpal_exec",
            "description": "Run a shell command inside a running virtual machine (requires agent control enabled on the VM).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "vm": { "type": "string" },
                    "command": { "type": "string" },
                    "timeoutSeconds": { "type": "integer" }
                },
                "required": ["vm", "command"]
            }
        },
        {
            "name": "vmpal_screenshot",
            "description": "Capture the live framebuffer of a running VM via QMP screendump as a PNG image.",
            "inputSchema": {
                "type": "object",
                "properties": { "vm": { "type": "string" } },
                "required": ["vm"]
            }
        },
        {
            "name": "vmpal_type_text",
            "description": "Type ASCII text directly into a running VM keyboard via QMP send-key (works immediately on fresh Linux ISO boots, login prompts, and desktops).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "vm": { "type": "string" },
                    "text": { "type": "string" },
                    "enter": { "type": "boolean", "description": "Press Enter after typing (default false)" }
                },
                "required": ["vm", "text"]
            }
        },
        {
            "name": "vmpal_console_read",
            "description": "Read recent output from a VM's serial console log.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "vm": { "type": "string" },
                    "maxChars": { "type": "integer" }
                },
                "required": ["vm"]
            }
        },
        {
            "name": "vmpal_console_write",
            "description": "Write input text directly to a running VM's serial console socket.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "vm": { "type": "string" },
                    "text": { "type": "string" }
                },
                "required": ["vm", "text"]
            }
        },
        {
            "name": "vmpal_key",
            "description": "Send QEMU qcode key events (e.g. [\"ret\"], [\"ctrl\", \"c\"]) to a running VM.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "vm": { "type": "string" },
                    "keys": { "type": "array", "items": { "type": "string" } }
                },
                "required": ["vm", "keys"]
            }
        },
        {
            "name": "vmpal_mouse_button",
            "description": "Move pointer and optionally click inside a running VM.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "vm": { "type": "string" },
                    "x": { "type": "integer" },
                    "y": { "type": "integer" },
                    "button": { "type": "string", "enum": ["left", "right", "middle"] }
                },
                "required": ["vm", "x", "y"]
            }
        },
        {
            "name": "vmpal_act",
            "description": "Execute a batch of 1 to 50 screen input actions (key, left_click, right_click, middle_click, move) in a running VM.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "vm": { "type": "string" },
                    "actions": {
                        "type": "array",
                        "minItems": 1,
                        "maxItems": 50,
                        "items": { "type": "object" }
                    }
                },
                "required": ["vm", "actions"]
            }
        },
        {
            "name": "vmpal_send_files",
            "description": "Copy host files into a VM's shared folder (/media/VMPal).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "vm": { "type": "string" },
                    "paths": { "type": "array", "items": { "type": "string" } }
                },
                "required": ["vm", "paths"]
            }
        },
        {
            "name": "vmpal_snapshots",
            "description": "List snapshots of a virtual machine.",
            "inputSchema": {
                "type": "object",
                "properties": { "vm": { "type": "string" } },
                "required": ["vm"]
            }
        },
        {
            "name": "vmpal_take_snapshot",
            "description": "Take a qcow2/QMP snapshot of a virtual machine.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "vm": { "type": "string" },
                    "name": { "type": "string" }
                },
                "required": ["vm", "name"]
            }
        },
        {
            "name": "vmpal_revert_snapshot",
            "description": "Revert a virtual machine to a saved snapshot.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "vm": { "type": "string" },
                    "name": { "type": "string" }
                },
                "required": ["vm", "name"]
            }
        },
        {
            "name": "vmpal_list_containers",
            "description": "List Docker/Podman containers on this host.",
            "inputSchema": { "type": "object", "properties": {} }
        },
        {
            "name": "vmpal_run_container",
            "description": "Run a container from an image (e.g. nginx, alpine, python:3.12-slim).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "image": { "type": "string" },
                    "name": { "type": "string" },
                    "host_port": { "type": "integer" },
                    "container_port": { "type": "integer" }
                },
                "required": ["image"]
            }
        },
        {
            "name": "vmpal_container_exec",
            "description": "Run a command inside a running container.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "container": { "type": "string" },
                    "command": { "type": "string" }
                },
                "required": ["container", "command"]
            }
        },
        {
            "name": "vmpal_list_scripts",
            "description": "List saved Hub scripts and their target machines.",
            "inputSchema": { "type": "object", "properties": {} }
        },
        {
            "name": "vmpal_run_script",
            "description": "Run a Hub script on its configured target (respecting host script permissions).",
            "inputSchema": {
                "type": "object",
                "properties": { "script": { "type": "string" } },
                "required": ["script"]
            }
        }
    ])
}

fn find_vm_index(store: &LibraryStore, query: &str) -> Option<usize> {
    let q = query.trim().to_lowercase();
    store
        .vms
        .iter()
        .position(|v| v.id.to_lowercase() == q || v.name.to_lowercase() == q)
}

fn next_free_ssh_port(store: &LibraryStore) -> u16 {
    let mut port = 2222u16;
    while store.vms.iter().any(|v| v.ssh_host_port == port) {
        port = port.saturating_add(1);
    }
    port
}

fn mcp_text(text: String, is_error: bool) -> Value {
    json!({
        "content": [{ "type": "text", "text": text }],
        "isError": is_error
    })
}

fn log_agent_event(
    caps: &HostCapabilities,
    source: &str,
    tool: &str,
    target: &str,
    ok: bool,
    summary: &str,
) {
    backend::append_activity(
        &caps.data_dir,
        &AgentActivityEvent {
            timestamp: Utc::now(),
            source: source.to_string(),
            tool: tool.to_string(),
            target: target.to_string(),
            ok,
            summary: summary.to_string(),
        },
    );
}

pub fn dispatch_mcp_tool(
    caps: &HostCapabilities,
    source: &str,
    raw_tool: &str,
    args: &Value,
) -> Value {
    // Normalize aliases (accept both vm_* and vmpal_*)
    let tool = match raw_tool {
        "vm_list" => "vmpal_list_vms",
        "vm_get" => "vmpal_get_vm",
        "vm_create" => "vmpal_create_vm",
        "vm_update" => "vmpal_update_vm",
        "vm_start" => "vmpal_start_vm",
        "vm_stop" => "vmpal_stop_vm",
        "vm_pause" => "vmpal_pause_vm",
        "vm_restart" => "vmpal_restart_vm",
        "vm_delete" => "vmpal_delete_vm",
        "vm_status" => "vmpal_status",
        "vm_exec" => "vmpal_exec",
        "vm_screenshot" => "vmpal_screenshot",
        "vm_snapshots" => "vmpal_snapshots",
        "vm_take_snapshot" => "vmpal_take_snapshot",
        "vm_revert_snapshot" => "vmpal_revert_snapshot",
        other => other,
    };

    let mut store = backend::load_library(caps);

    if !store.agents_can_manage_vms {
        let msg = "Coding agents cannot manage VMs yet. Enable 'Let coding agents on this PC manage all VMs' in Settings -> AI Agents.";
        log_agent_event(caps, source, tool, "-", false, msg);
        return mcp_text(msg.to_string(), true);
    }

    match tool {
        "vmpal_list_vms" => {
            let items: Vec<Value> = store
                .vms
                .iter()
                .map(|vm| {
                    let meta = backend::load_runtime_meta(&caps.data_dir, &vm.id);
                    let status = match &meta {
                        Some(m) if m.paused => "paused",
                        Some(_) => "running",
                        None => "stopped",
                    };
                    json!({
                        "id": vm.id,
                        "name": vm.name,
                        "os": vm.guest.label(),
                        "status": status,
                        "pid": meta.as_ref().map(|m| m.pid),
                        "cpus": vm.cpu_count,
                        "memory_mb": vm.memory_mb,
                        "disk_gb": vm.disk_limit_gb,
                        "ssh_port": vm.ssh_host_port,
                        "agent_control": vm.agent_control_enabled,
                        "snapshots": vm.snapshots.len()
                    })
                })
                .collect();
            log_agent_event(
                caps,
                source,
                tool,
                "library",
                true,
                &format!("Listed {} VMs", items.len()),
            );
            mcp_text(serde_json::to_string_pretty(&items).unwrap_or_default(), false)
        }

        "vmpal_get_vm" => {
            let q = args.get("vm").and_then(|v| v.as_str()).unwrap_or("");
            let Some(idx) = find_vm_index(&store, q) else {
                return mcp_text(format!("VM \"{}\" not found.", q), true);
            };
            let vm = &store.vms[idx];
            let meta = backend::load_runtime_meta(&caps.data_dir, &vm.id);
            let out = json!({
                "vm": vm,
                "runtime": meta,
                "disk_exists": Path::new(&vm.disk_path).exists()
            });
            log_agent_event(caps, source, tool, &vm.name, true, "Read VM details");
            mcp_text(serde_json::to_string_pretty(&out).unwrap_or_default(), false)
        }

        "vmpal_create_vm" => {
            let name = args
                .get("name")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim();
            if name.is_empty() {
                return mcp_text("Enter a name for the virtual machine.".into(), true);
            }
            let iso_path = args
                .get("iso_path")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let guest = match args.get("os").and_then(|v| v.as_str()) {
                Some("ubuntu-server") => GuestOs::UbuntuServer,
                Some("ubuntu") => GuestOs::UbuntuDesktop,
                Some("debian") => GuestOs::DebianLinux,
                Some("fedora") => GuestOs::FedoraLinux,
                Some("arch") => GuestOs::ArchLinux,
                Some("alpine") => GuestOs::AlpineLinux,
                Some("windows" | "windows11") => GuestOs::Windows11,
                Some("custom" | "iso") => GuestOs::LinuxCustomIso,
                Some("linux") => GuestOs::LinuxOther,
                None if !iso_path.is_empty() => backend::infer_vm_from_iso(&iso_path).1,
                _ => GuestOs::LinuxCustomIso,
            };
            let (def_cpu, def_ram, def_disk) = guest.default_hardware();
            let cpus = args
                .get("cpus")
                .and_then(|v| v.as_u64())
                .map(|v| v as u32)
                .unwrap_or(def_cpu)
                .clamp(1, caps.host_cpus.max(1));
            let memory_mb = args
                .get("memory_mb")
                .and_then(|v| v.as_u64())
                .map(|v| v as u32)
                .unwrap_or(def_ram)
                .clamp(512, caps.host_ram_total_mb.max(1024) as u32);
            let disk_gb = args
                .get("disk_gb")
                .and_then(|v| v.as_u64())
                .map(|v| v as u32)
                .unwrap_or(def_disk)
                .clamp(4, 256);
            let agent_control = args
                .get("agent_control")
                .and_then(|v| v.as_bool())
                .unwrap_or(true);

            let slug: String = name
                .to_lowercase()
                .chars()
                .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
                .collect();
            let id = format!("vm-{}-{}", slug.trim_matches('-'), &Uuid::new_v4().to_string()[..6]);
            let loc = store
                .locations
                .first()
                .cloned()
                .unwrap_or_else(|| caps.data_dir.join("VMs").to_string_lossy().to_string());
            let disk_path = Path::new(&loc)
                .join(format!("{}.qcow2", id))
                .to_string_lossy()
                .to_string();
            let ssh_port = next_free_ssh_port(&store);

            let vm = VmConfig {
                id: id.clone(),
                name: name.to_string(),
                guest,
                location: loc,
                disk_path,
                iso_path,
                cpu_count: cpus,
                memory_mb,
                disk_limit_gb: disk_gb,
                gpu_acceleration: !guest.is_windows(),
                nested_virtualization: false,
                speakers_enabled: true,
                microphone_enabled: false,
                network_enabled: true,
                clipboard_enabled: true,
                drag_and_drop_enabled: true,
                terminal_only: guest == GuestOs::AlpineLinux || guest == GuestOs::UbuntuServer,
                display_sizing: DisplaySizing::MatchWindow,
                display_width: 1440,
                display_height: 900,
                display_scale: 2.0,
                account_user: "agent".to_string(),
                account_password_saved: true,
                ssh_host_port: ssh_port,
                agent_control_enabled: agent_control,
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

            let disk_note = match backend::create_disk_image(caps, &vm) {
                Ok(msg) => msg,
                Err(e) => format!("VM registered (disk creation deferred: {})", e),
            };
            store.vms.push(vm.clone());
            if let Err(e) = backend::save_library(&caps.data_dir, &store) {
                return mcp_text(format!("Failed saving library: {}", e), true);
            }
            log_agent_event(
                caps,
                source,
                tool,
                &vm.name,
                true,
                &format!("Created {} ({} CPU, {} MB)", vm.name, cpus, memory_mb),
            );
            mcp_text(
                serde_json::to_string_pretty(&json!({
                    "created": vm,
                    "disk": disk_note
                }))
                .unwrap_or_default(),
                false,
            )
        }

        "vmpal_update_vm" => {
            let q = args.get("vm").and_then(|v| v.as_str()).unwrap_or("");
            let Some(idx) = find_vm_index(&store, q) else {
                return mcp_text(format!("VM \"{}\" not found.", q), true);
            };
            let vm = &mut store.vms[idx];
            if let Some(c) = args.get("cpus").and_then(|v| v.as_u64()) {
                vm.cpu_count = (c as u32).clamp(1, caps.host_cpus.max(1));
            }
            if let Some(m) = args.get("memory_mb").and_then(|v| v.as_u64()) {
                vm.memory_mb = (m as u32).clamp(512, caps.host_ram_total_mb.max(1024) as u32);
            }
            if let Some(d) = args.get("disk_gb").and_then(|v| v.as_u64()) {
                vm.disk_limit_gb = (d as u32).clamp(4, 256);
            }
            if let Some(ac) = args.get("agent_control").and_then(|v| v.as_bool()) {
                vm.agent_control_enabled = ac;
            }
            if let Some(g) = args.get("gpu_acceleration").and_then(|v| v.as_bool()) {
                vm.gpu_acceleration = g;
            }
            if let Some(iso) = args.get("iso_path").and_then(|v| v.as_str()) {
                vm.iso_path = iso.to_string();
            }
            let name = vm.name.clone();
            let _ = backend::save_library(&caps.data_dir, &store);
            log_agent_event(caps, source, tool, &name, true, "Updated VM settings");
            mcp_text(format!("Updated VM \"{}\".", name), false)
        }

        "vmpal_start_vm" => {
            let q = args.get("vm").and_then(|v| v.as_str()).unwrap_or("");
            let Some(idx) = find_vm_index(&store, q) else {
                return mcp_text(format!("VM \"{}\" not found.", q), true);
            };
            let headless = args
                .get("headless")
                .and_then(|v| v.as_bool())
                .unwrap_or(true);
            let vm = store.vms[idx].clone();
            match backend::start_vm_process(caps, &vm, headless) {
                Ok(meta) => {
                    store.vms[idx].last_started_at = Some(Utc::now());
                    let _ = backend::save_library(&caps.data_dir, &store);
                    log_agent_event(
                        caps,
                        source,
                        tool,
                        &vm.name,
                        true,
                        &format!("Started PID {}", meta.pid),
                    );
                    mcp_text(serde_json::to_string_pretty(&meta).unwrap_or_default(), false)
                }
                Err(e) => {
                    log_agent_event(caps, source, tool, &vm.name, false, &e);
                    mcp_text(e, true)
                }
            }
        }

        "vmpal_stop_vm" => {
            let q = args.get("vm").and_then(|v| v.as_str()).unwrap_or("");
            let Some(idx) = find_vm_index(&store, q) else {
                return mcp_text(format!("VM \"{}\" not found.", q), true);
            };
            let force = args.get("force").and_then(|v| v.as_bool()).unwrap_or(false);
            let vm = &store.vms[idx];
            match backend::stop_vm_process(caps, &vm.id, force) {
                Ok(msg) => {
                    log_agent_event(caps, source, tool, &vm.name, true, &msg);
                    mcp_text(msg, false)
                }
                Err(e) => {
                    log_agent_event(caps, source, tool, &vm.name, false, &e);
                    mcp_text(e, true)
                }
            }
        }

        "vmpal_pause_vm" => {
            let q = args.get("vm").and_then(|v| v.as_str()).unwrap_or("");
            let Some(idx) = find_vm_index(&store, q) else {
                return mcp_text(format!("VM \"{}\" not found.", q), true);
            };
            let vm = &store.vms[idx];
            match backend::pause_vm_process(caps, &vm.id) {
                Ok(msg) => {
                    log_agent_event(caps, source, tool, &vm.name, true, &msg);
                    mcp_text(msg, false)
                }
                Err(e) => mcp_text(e, true),
            }
        }

        "vmpal_suspend_vm" => {
            let q = args.get("vm").and_then(|v| v.as_str()).unwrap_or("");
            let Some(idx) = find_vm_index(&store, q) else {
                return mcp_text(format!("VM \"{}\" not found.", q), true);
            };
            let vm = &store.vms[idx];
            match backend::suspend_vm_process(caps, &vm.id) {
                Ok(msg) => {
                    log_agent_event(caps, source, tool, &vm.name, true, &msg);
                    mcp_text(msg, false)
                }
                Err(e) => {
                    log_agent_event(caps, source, tool, &vm.name, false, &e);
                    mcp_text(e, true)
                }
            }
        }

        "vmpal_clone_vm" => {
            let q = args.get("vm").and_then(|v| v.as_str()).unwrap_or("");
            let Some(idx) = find_vm_index(&store, q) else {
                return mcp_text(format!("VM \"{}\" not found.", q), true);
            };
            let orig = store.vms[idx].clone();
            if backend::load_runtime_meta(&caps.data_dir, &orig.id).is_some() {
                return mcp_text(format!("Shut down \"{}\" to clone it.", orig.name), true);
            }
            let mut clone = orig.clone();
            clone.id = format!("vm-clone-{}", &Uuid::new_v4().to_string()[..6]);
            clone.name = args
                .get("name")
                .and_then(|v| v.as_str())
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| format!("{} Clone", orig.name));
            clone.ssh_host_port = next_free_ssh_port(&store);
            clone.disk_path = Path::new(&clone.location)
                .join(format!("{}.qcow2", clone.id))
                .to_string_lossy()
                .to_string();
            clone.created_at = Utc::now();
            clone.last_started_at = None;
            match backend::clone_disk_image(caps, &orig.disk_path, &clone.disk_path) {
                Ok(msg) => {
                    store.vms.push(clone.clone());
                    let _ = backend::save_library(&caps.data_dir, &store);
                    log_agent_event(caps, source, tool, &clone.name, true, &msg);
                    mcp_text(serde_json::to_string_pretty(&clone).unwrap_or_default(), false)
                }
                Err(e) => mcp_text(e, true),
            }
        }

        "vmpal_restart_vm" => {
            let q = args.get("vm").and_then(|v| v.as_str()).unwrap_or("");
            let Some(idx) = find_vm_index(&store, q) else {
                return mcp_text(format!("VM \"{}\" not found.", q), true);
            };
            let vm = &store.vms[idx];
            if let Some(meta) = backend::load_runtime_meta(&caps.data_dir, &vm.id) {
                if meta.paused {
                    match backend::resume_vm_process(caps, &vm.id) {
                        Ok(msg) => {
                            log_agent_event(caps, source, tool, &vm.name, true, &msg);
                            return mcp_text(msg, false);
                        }
                        Err(e) => return mcp_text(e, true),
                    }
                }
            }
            match backend::reset_vm_process(caps, &vm.id) {
                Ok(msg) => {
                    log_agent_event(caps, source, tool, &vm.name, true, &msg);
                    mcp_text(msg, false)
                }
                Err(e) => mcp_text(e, true),
            }
        }

        "vmpal_delete_vm" => {
            let q = args.get("vm").and_then(|v| v.as_str()).unwrap_or("");
            let Some(idx) = find_vm_index(&store, q) else {
                return mcp_text(format!("VM \"{}\" not found.", q), true);
            };
            let vm = store.vms.remove(idx);
            let _ = backend::stop_vm_process(caps, &vm.id, true);
            let _ = backend::save_library(&caps.data_dir, &store);
            log_agent_event(caps, source, tool, &vm.name, true, "Removed VM");
            mcp_text(format!("Deleted VM \"{}\".", vm.name), false)
        }

        "vmpal_status" => {
            let q = args.get("vm").and_then(|v| v.as_str()).unwrap_or("");
            let Some(idx) = find_vm_index(&store, q) else {
                return mcp_text(format!("VM \"{}\" not found.", q), true);
            };
            let vm = &store.vms[idx];
            let meta = backend::load_runtime_meta(&caps.data_dir, &vm.id);
            let qmp_ok = meta
                .as_ref()
                .and_then(|m| backend::qmp_command(Path::new(&m.qmp_socket), "query-status", None).ok())
                .is_some();
            let status = json!({
                "vm": vm.name,
                "id": vm.id,
                "running": meta.is_some(),
                "paused": meta.as_ref().map(|m| m.paused).unwrap_or(false),
                "suspended": backend::has_suspended_state(&caps.data_dir, &vm.id),
                "pid": meta.as_ref().map(|m| m.pid),
                "qmpReady": qmp_ok,
                "guestAgentSocket": backend::agent_socket_path(&caps.data_dir, &vm.id).exists(),
                "consoleSocket": backend::console_socket_path(&caps.data_dir, &vm.id).exists(),
                "isoAttached": !vm.iso_path.is_empty(),
                "sshPort": vm.ssh_host_port,
                "agentControlEnabled": vm.agent_control_enabled,
                "executionAvailable": meta.is_some() && vm.agent_control_enabled
            });
            log_agent_event(caps, source, tool, &vm.name, true, "Checked VM status");
            mcp_text(serde_json::to_string_pretty(&status).unwrap_or_default(), false)
        }

        "vmpal_exec" => {
            let q = args.get("vm").and_then(|v| v.as_str()).unwrap_or("");
            let cmd = args.get("command").and_then(|v| v.as_str()).unwrap_or("");
            let timeout = args
                .get("timeoutSeconds")
                .and_then(|v| v.as_u64())
                .unwrap_or(15);
            let Some(idx) = find_vm_index(&store, q) else {
                return mcp_text(format!("VM \"{}\" not found.", q), true);
            };
            let vm = &store.vms[idx];
            if !vm.agent_control_enabled {
                let msg = format!(
                    "Agent control is off for \"{}\". Allow it in VM Settings -> AI Agents.",
                    vm.name
                );
                log_agent_event(caps, source, tool, &vm.name, false, &msg);
                return mcp_text(msg, true);
            }
            match backend::exec_in_vm(caps, vm, cmd, timeout) {
                Ok(res) => {
                    log_agent_event(
                        caps,
                        source,
                        tool,
                        &vm.name,
                        res.exit_code == 0,
                        &format!("exec `{}` -> exit {}", cmd.chars().take(40).collect::<String>(), res.exit_code),
                    );
                    mcp_text(serde_json::to_string_pretty(&res).unwrap_or_default(), res.exit_code != 0)
                }
                Err(e) => {
                    log_agent_event(caps, source, tool, &vm.name, false, &e);
                    mcp_text(e, true)
                }
            }
        }

        "vmpal_screenshot" => {
            let q = args.get("vm").and_then(|v| v.as_str()).unwrap_or("");
            let Some(idx) = find_vm_index(&store, q) else {
                return mcp_text(format!("VM \"{}\" not found.", q), true);
            };
            let vm = &store.vms[idx];
            if !vm.agent_control_enabled {
                return mcp_text(
                    "Agent control is off for this VM. Allow it in VM Settings -> AI Agents.".into(),
                    true,
                );
            }
            let out_png = backend::runtime_dir(&caps.data_dir).join(format!("{}-shot.png", vm.id));
            match backend::capture_vm_screenshot(caps, &vm.id, &out_png) {
                Ok((w, h)) => {
                    let bytes = fs::read(&out_png).unwrap_or_default();
                    let b64 = encode_base64(&bytes);
                    log_agent_event(
                        caps,
                        source,
                        tool,
                        &vm.name,
                        true,
                        &format!("Captured {}x{} screenshot", w, h),
                    );
                    json!({
                        "content": [
                            { "type": "text", "text": format!("Captured {}x{} screenshot of {}", w, h, vm.name) },
                            { "type": "image", "data": b64, "mimeType": "image/png" }
                        ],
                        "isError": false
                    })
                }
                Err(e) => {
                    log_agent_event(caps, source, tool, &vm.name, false, &e);
                    mcp_text(e, true)
                }
            }
        }

        "vmpal_type_text" => {
            let q = args.get("vm").and_then(|v| v.as_str()).unwrap_or("");
            let text = args.get("text").and_then(|v| v.as_str()).unwrap_or("");
            let enter = args.get("enter").and_then(|v| v.as_bool()).unwrap_or(false);
            let Some(idx) = find_vm_index(&store, q) else {
                return mcp_text(format!("VM \"{}\" not found.", q), true);
            };
            let vm = &store.vms[idx];
            if !vm.agent_control_enabled {
                return mcp_text("Agent control is off for this VM.".into(), true);
            }
            match backend::send_vm_text(caps, &vm.id, text, enter) {
                Ok(n) => {
                    log_agent_event(caps, source, tool, &vm.name, true, &format!("Typed {} keys", n));
                    mcp_text(format!("Typed {} key events into \"{}\".", n, vm.name), false)
                }
                Err(e) => mcp_text(e, true),
            }
        }

        "vmpal_console_read" => {
            let q = args.get("vm").and_then(|v| v.as_str()).unwrap_or("");
            let max_chars = args.get("maxChars").and_then(|v| v.as_u64()).unwrap_or(4096) as usize;
            let Some(idx) = find_vm_index(&store, q) else {
                return mcp_text(format!("VM \"{}\" not found.", q), true);
            };
            let vm = &store.vms[idx];
            if !vm.agent_control_enabled {
                return mcp_text("Agent control is off for this VM.".into(), true);
            }
            let out = backend::console_read_tail(&caps.data_dir, &vm.id, max_chars);
            mcp_text(
                if out.is_empty() {
                    "(no serial console output yet)".into()
                } else {
                    out
                },
                false,
            )
        }

        "vmpal_console_write" => {
            let q = args.get("vm").and_then(|v| v.as_str()).unwrap_or("");
            let text = args.get("text").and_then(|v| v.as_str()).unwrap_or("");
            let Some(idx) = find_vm_index(&store, q) else {
                return mcp_text(format!("VM \"{}\" not found.", q), true);
            };
            let vm = &store.vms[idx];
            if !vm.agent_control_enabled {
                return mcp_text("Agent control is off for this VM.".into(), true);
            }
            match backend::console_write(&caps.data_dir, &vm.id, text) {
                Ok(()) => {
                    log_agent_event(caps, source, tool, &vm.name, true, "Wrote to serial console");
                    mcp_text(format!("Sent {} bytes to serial console of \"{}\".", text.len(), vm.name), false)
                }
                Err(e) => mcp_text(e, true),
            }
        }

        "vmpal_key" => {
            let q = args.get("vm").and_then(|v| v.as_str()).unwrap_or("");
            let Some(idx) = find_vm_index(&store, q) else {
                return mcp_text(format!("VM \"{}\" not found.", q), true);
            };
            let vm = &store.vms[idx];
            if !vm.agent_control_enabled {
                return mcp_text("Agent control is off for this VM.".into(), true);
            }
            let keys: Vec<String> = args
                .get("keys")
                .and_then(|v| v.as_array())
                .map(|arr| {
                    arr.iter()
                        .filter_map(|v| v.as_str().map(|s| s.to_string()))
                        .collect()
                })
                .unwrap_or_default();
            match backend::send_vm_keys(caps, &vm.id, &keys) {
                Ok(()) => {
                    log_agent_event(caps, source, tool, &vm.name, true, &format!("Sent keys {:?}", keys));
                    mcp_text(format!("Sent keys {:?} to \"{}\".", keys, vm.name), false)
                }
                Err(e) => mcp_text(e, true),
            }
        }

        "vmpal_mouse_button" => {
            let q = args.get("vm").and_then(|v| v.as_str()).unwrap_or("");
            let Some(idx) = find_vm_index(&store, q) else {
                return mcp_text(format!("VM \"{}\" not found.", q), true);
            };
            let vm = &store.vms[idx];
            if !vm.agent_control_enabled {
                return mcp_text("Agent control is off for this VM.".into(), true);
            }
            let x = args.get("x").and_then(|v| v.as_i64()).unwrap_or(0);
            let y = args.get("y").and_then(|v| v.as_i64()).unwrap_or(0);
            let btn = args.get("button").and_then(|v| v.as_str());
            match backend::send_vm_mouse(caps, &vm.id, x, y, btn, btn.is_some()) {
                Ok(()) => {
                    log_agent_event(caps, source, tool, &vm.name, true, &format!("Mouse ({}, {})", x, y));
                    mcp_text(format!("Moved pointer to ({}, {}) in \"{}\".", x, y, vm.name), false)
                }
                Err(e) => mcp_text(e, true),
            }
        }

        "vmpal_act" => {
            let q = args.get("vm").and_then(|v| v.as_str()).unwrap_or("");
            let Some(idx) = find_vm_index(&store, q) else {
                return mcp_text(format!("VM \"{}\" not found.", q), true);
            };
            let vm = &store.vms[idx];
            if !vm.agent_control_enabled {
                return mcp_text("Agent control is off for this VM.".into(), true);
            }
            let Some(actions) = args.get("actions").and_then(|v| v.as_array()) else {
                return mcp_text("actions must be a list of 1 to 50 actions.".into(), true);
            };
            if actions.is_empty() || actions.len() > 50 {
                return mcp_text("actions must be a list of 1 to 50 actions.".into(), true);
            }
            let mut done = 0usize;
            for item in actions {
                let kind = item.get("action").and_then(|v| v.as_str()).unwrap_or("");
                match kind {
                    "key" => {
                        let keys: Vec<String> = item
                            .get("keys")
                            .and_then(|v| v.as_array())
                            .map(|a| a.iter().filter_map(|v| v.as_str().map(|s| s.to_string())).collect())
                            .unwrap_or_default();
                        if let Err(e) = backend::send_vm_keys(caps, &vm.id, &keys) {
                            return mcp_text(e, true);
                        }
                        done += 1;
                    }
                    "left_click" | "right_click" | "middle_click" | "move" => {
                        let coord = item.get("coordinate").and_then(|v| v.as_array());
                        let x = coord.and_then(|c| c.first()).and_then(|v| v.as_i64()).unwrap_or(0);
                        let y = coord.and_then(|c| c.get(1)).and_then(|v| v.as_i64()).unwrap_or(0);
                        let btn = match kind {
                            "left_click" => Some("left"),
                            "right_click" => Some("right"),
                            "middle_click" => Some("middle"),
                            _ => None,
                        };
                        if let Err(e) = backend::send_vm_mouse(caps, &vm.id, x, y, btn, btn.is_some()) {
                            return mcp_text(e, true);
                        }
                        done += 1;
                    }
                    other => {
                        return mcp_text(format!("“{}” isn't a supported action.", other), true);
                    }
                }
            }
            log_agent_event(caps, source, tool, &vm.name, true, &format!("Executed {} actions", done));
            mcp_text(format!("Completed {} actions on \"{}\".", done, vm.name), false)
        }

        "vmpal_send_files" => {
            let q = args.get("vm").and_then(|v| v.as_str()).unwrap_or("");
            let Some(idx) = find_vm_index(&store, q) else {
                return mcp_text(format!("VM \"{}\" not found.", q), true);
            };
            let vm = &store.vms[idx];
            if !vm.agent_control_enabled {
                return mcp_text("Agent control is off for this VM.".into(), true);
            }
            let paths: Vec<String> = args
                .get("paths")
                .and_then(|v| v.as_array())
                .map(|a| a.iter().filter_map(|v| v.as_str().map(|s| s.to_string())).collect())
                .unwrap_or_default();
            match backend::send_files_to_vm(caps, vm, &paths) {
                Ok(copied) => {
                    log_agent_event(caps, source, tool, &vm.name, true, &format!("Copied {} files", copied.len()));
                    mcp_text(serde_json::to_string_pretty(&copied).unwrap_or_default(), false)
                }
                Err(e) => mcp_text(e, true),
            }
        }

        "vmpal_snapshots" => {
            let q = args.get("vm").and_then(|v| v.as_str()).unwrap_or("");
            let Some(idx) = find_vm_index(&store, q) else {
                return mcp_text(format!("VM \"{}\" not found.", q), true);
            };
            let vm = &store.vms[idx];
            mcp_text(serde_json::to_string_pretty(&vm.snapshots).unwrap_or_default(), false)
        }

        "vmpal_take_snapshot" => {
            let q = args.get("vm").and_then(|v| v.as_str()).unwrap_or("");
            let snap_name = args
                .get("name")
                .and_then(|v| v.as_str())
                .unwrap_or("Agent Snapshot")
                .trim();
            let Some(idx) = find_vm_index(&store, q) else {
                return mcp_text(format!("VM \"{}\" not found.", q), true);
            };
            let vm = store.vms[idx].clone();
            let running = backend::load_runtime_meta(&caps.data_dir, &vm.id).is_some();
            let real_qcow2 = backend::create_qcow2_snapshot(caps, &vm, snap_name).unwrap_or(false);
            let snap = VmSnapshot {
                id: Uuid::new_v4().to_string(),
                name: snap_name.to_string(),
                created_at: Utc::now(),
                while_running: running,
                size_bytes: backend::disk_file_size(&vm.disk_path).unwrap_or(0) / 10,
                real_qcow2,
            };
            store.vms[idx].snapshots.insert(0, snap.clone());
            let _ = backend::save_library(&caps.data_dir, &store);
            log_agent_event(caps, source, tool, &vm.name, true, &format!("Snapshot \"{}\"", snap_name));
            mcp_text(serde_json::to_string_pretty(&snap).unwrap_or_default(), false)
        }

        "vmpal_revert_snapshot" => {
            let q = args.get("vm").and_then(|v| v.as_str()).unwrap_or("");
            let snap_name = args.get("name").and_then(|v| v.as_str()).unwrap_or("");
            let Some(idx) = find_vm_index(&store, q) else {
                return mcp_text(format!("VM \"{}\" not found.", q), true);
            };
            let vm = &store.vms[idx];
            match backend::revert_qcow2_snapshot(caps, vm, snap_name) {
                Ok(_) => {
                    log_agent_event(caps, source, tool, &vm.name, true, &format!("Reverted to \"{}\"", snap_name));
                    mcp_text(format!("Reverted \"{}\" to snapshot \"{}\".", vm.name, snap_name), false)
                }
                Err(e) => mcp_text(e, true),
            }
        }

        "vmpal_list_containers" => match backend::list_containers(caps) {
            Ok(list) => {
                let items: Vec<Value> = list
                    .iter()
                    .map(|c| {
                        json!({
                            "id": c.id,
                            "name": c.name,
                            "image": c.image,
                            "status": c.status,
                            "running": c.running,
                            "ports": c.ports,
                            "engine": c.engine
                        })
                    })
                    .collect();
                mcp_text(serde_json::to_string_pretty(&items).unwrap_or_default(), false)
            }
            Err(e) => mcp_text(e, true),
        },

        "vmpal_run_container" => {
            let image = args.get("image").and_then(|v| v.as_str()).unwrap_or("");
            let name = args.get("name").and_then(|v| v.as_str());
            let hp = args.get("host_port").and_then(|v| v.as_u64()).map(|v| v as u16);
            let cp = args.get("container_port").and_then(|v| v.as_u64()).map(|v| v as u16);
            match backend::container_run(caps, image, name, hp, cp) {
                Ok(id) => {
                    log_agent_event(caps, source, tool, image, true, &format!("Started container {}", id));
                    mcp_text(format!("Started container {}", id), false)
                }
                Err(e) => mcp_text(e, true),
            }
        }

        "vmpal_container_exec" => {
            let id = args.get("container").and_then(|v| v.as_str()).unwrap_or("");
            let cmd = args.get("command").and_then(|v| v.as_str()).unwrap_or("");
            match backend::container_exec(caps, id, cmd) {
                Ok(out) => mcp_text(out, false),
                Err(e) => mcp_text(e, true),
            }
        }

        "vmpal_list_scripts" => {
            let items: Vec<Value> = store
                .scripts
                .iter()
                .map(|s| {
                    json!({
                        "id": s.id,
                        "name": s.name,
                        "language": s.language.label(),
                        "run_on_this_pc": s.run_on_this_pc,
                        "target_vm_ids": s.target_vm_ids
                    })
                })
                .collect();
            mcp_text(serde_json::to_string_pretty(&items).unwrap_or_default(), false)
        }

        "vmpal_run_script" => {
            let q = args.get("script").and_then(|v| v.as_str()).unwrap_or("");
            let Some(sidx) = store
                .scripts
                .iter()
                .position(|s| s.id.eq_ignore_ascii_case(q) || s.name.eq_ignore_ascii_case(q))
            else {
                return mcp_text(format!("Script \"{}\" not found.", q), true);
            };
            let script = store.scripts[sidx].clone();
            if script.run_on_this_pc && store.host_scripts_policy == HostScriptsPolicy::Off {
                return mcp_text(
                    "AI agents can't run Hub scripts on this PC. Change 'Scripts on this PC' in Settings -> AI Agents.".into(),
                    true,
                );
            }
            let target_vm = if !script.run_on_this_pc {
                script
                    .target_vm_ids
                    .first()
                    .and_then(|id| store.vms.iter().find(|v| &v.id == id))
                    .cloned()
            } else {
                None
            };
            let run = backend::run_hub_script(
                caps,
                &script.body,
                script.language,
                target_vm.as_ref(),
            );
            let ok = run.exit_code == 0;
            store.scripts[sidx].runs.insert(0, run.clone());
            let _ = backend::save_library(&caps.data_dir, &store);
            log_agent_event(caps, source, tool, &script.name, ok, &format!("exit {}", run.exit_code));
            mcp_text(serde_json::to_string_pretty(&run).unwrap_or_default(), !ok)
        }

        _ => mcp_text(format!("Unknown tool: {}", raw_tool), true),
    }
}

fn encode_base64(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity((input.len() + 2) / 3 * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = if chunk.len() > 1 { chunk[1] as u32 } else { 0 };
        let b2 = if chunk.len() > 2 { chunk[2] as u32 } else { 0 };
        let triple = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((triple >> 18) & 0x3F) as usize] as char);
        out.push(TABLE[((triple >> 12) & 0x3F) as usize] as char);
        out.push(if chunk.len() > 1 {
            TABLE[((triple >> 6) & 0x3F) as usize] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            TABLE[(triple & 0x3F) as usize] as char
        } else {
            '='
        });
    }
    out
}

// ============================================================================
// STANDALONE CLI RUNNER (compatible with coding agents invoking via bash)
// ============================================================================

pub fn maybe_run_cli(args: &[String]) -> Option<i32> {
    let cmd = args.first()?.as_str();
    if cmd.starts_with("--screenshot") || cmd.starts_with("--section") {
        return None;
    }

    let caps = backend::detect_host_capabilities();
    match cmd {
        "mcp" => Some(serve_mcp()),
        "help" | "--help" | "-h" => {
            println!(
                "VM Studio CLI & MCP Server\n\n\
                 Commands:\n  \
                 mcp                                  Start stdio MCP JSON-RPC 2.0 server for AI agents\n  \
                 list                                 List all virtual machines\n  \
                 create <name> [--os ubuntu|alpine|windows] [--cpus N] [--ram-mb N] [--disk-gb N]\n  \
                 start <vm> [--headless]              Start a VM with QEMU/KVM + QMP\n  \
                 stop <vm> [--force]                  Stop a running VM\n  \
                 status <vm>                          Show VM runtime & agent control status\n  \
                 exec <vm> -- <command...>            Run a shell command inside a running VM\n  \
                 screenshot <vm> <out.png>            Capture a live VM screen via QMP screendump\n  \
                 snapshots <vm>                       List VM snapshots\n  \
                 take-snapshot <vm> <name>            Create a qcow2/QMP snapshot\n  \
                 revert-snapshot <vm> <name>          Revert a VM to a snapshot\n  \
                 check                                Check KVM, QEMU, Docker, and MCP readiness\n  \
                 --screenshot <file.png>              Launch GUI, render 120 frames, save PNG and exit"
            );
            Some(0)
        }
        "check" => {
            let store = backend::load_library(&caps);
            let agents = detect_coding_agents(&caps.exe_path);
            let found = agents
                .iter()
                .filter(|a| a.status != AgentInstallStatus::NotFound)
                .count();
            let added = agents
                .iter()
                .filter(|a| a.status == AgentInstallStatus::Added)
                .count();
            println!("KVM: {}", if caps.kvm_available { "Ready" } else { "Unavailable" });
            println!(
                "QEMU: {}",
                caps.qemu_path
                    .as_ref()
                    .map(|p| p.display().to_string())
                    .unwrap_or_else(|| "Not found".into())
            );
            println!(
                "qemu-img: {}",
                caps.qemu_img_path
                    .as_ref()
                    .map(|p| p.display().to_string())
                    .unwrap_or_else(|| "Not found".into())
            );
            println!(
                "Container Engine: {}",
                backend::container_engine_bin(&caps)
                    .map(|(n, p)| format!("{} ({})", n, p.display()))
                    .unwrap_or_else(|| "Not found".into())
            );
            println!("VMs in library: {}", store.vms.len());
            println!(
                "AI Agents: {} detected, {} connected (manage VMs: {})",
                found, added, store.agents_can_manage_vms
            );
            Some(0)
        }
        "list" => {
            let res = dispatch_mcp_tool(&caps, "cli", "vmpal_list_vms", &json!({}));
            print_mcp_result(&res)
        }
        "create" => {
            let Some(name) = args.get(1) else {
                eprintln!("Usage: create <name> [--os ubuntu|alpine|windows] [--cpus N] [--ram-mb N] [--disk-gb N]");
                return Some(2);
            };
            let mut payload = json!({ "name": name });
            let mut i = 2;
            while i < args.len() {
                match args[i].as_str() {
                    "--os" if i + 1 < args.len() => {
                        payload["os"] = json!(args[i + 1]);
                        i += 2;
                    }
                    "--cpus" if i + 1 < args.len() => {
                        if let Ok(n) = args[i + 1].parse::<u64>() {
                            payload["cpus"] = json!(n);
                        }
                        i += 2;
                    }
                    "--ram-mb" if i + 1 < args.len() => {
                        if let Ok(n) = args[i + 1].parse::<u64>() {
                            payload["memory_mb"] = json!(n);
                        }
                        i += 2;
                    }
                    "--disk-gb" if i + 1 < args.len() => {
                        if let Ok(n) = args[i + 1].parse::<u64>() {
                            payload["disk_gb"] = json!(n);
                        }
                        i += 2;
                    }
                    _ => i += 1,
                }
            }
            let res = dispatch_mcp_tool(&caps, "cli", "vmpal_create_vm", &payload);
            print_mcp_result(&res)
        }
        "start" => {
            let vm = args.get(1).map(|s| s.as_str()).unwrap_or("");
            let headless = args.iter().any(|a| a == "--headless") || true;
            let res = dispatch_mcp_tool(&caps, "cli", "vmpal_start_vm", &json!({ "vm": vm, "headless": headless }));
            print_mcp_result(&res)
        }
        "stop" => {
            let vm = args.get(1).map(|s| s.as_str()).unwrap_or("");
            let force = args.iter().any(|a| a == "--force");
            let res = dispatch_mcp_tool(&caps, "cli", "vmpal_stop_vm", &json!({ "vm": vm, "force": force }));
            print_mcp_result(&res)
        }
        "status" => {
            let vm = args.get(1).map(|s| s.as_str()).unwrap_or("");
            let res = dispatch_mcp_tool(&caps, "cli", "vmpal_status", &json!({ "vm": vm }));
            print_mcp_result(&res)
        }
        "exec" => {
            let vm = args.get(1).map(|s| s.as_str()).unwrap_or("");
            let cmd_parts: Vec<&str> = if let Some(pos) = args.iter().position(|a| a == "--") {
                args[pos + 1..].iter().map(|s| s.as_str()).collect()
            } else if args.len() > 2 {
                args[2..].iter().map(|s| s.as_str()).collect()
            } else {
                vec![]
            };
            let command = cmd_parts.join(" ");
            let res = dispatch_mcp_tool(&caps, "cli", "vmpal_exec", &json!({ "vm": vm, "command": command }));
            print_mcp_result(&res)
        }
        "screenshot" => {
            let vm = args.get(1).map(|s| s.as_str()).unwrap_or("");
            let out = args.get(2).map(|s| s.as_str()).unwrap_or("vm-screen.png");
            let store = backend::load_library(&caps);
            let Some(idx) = find_vm_index(&store, vm) else {
                eprintln!("VM \"{}\" not found.", vm);
                return Some(1);
            };
            match backend::capture_vm_screenshot(&caps, &store.vms[idx].id, Path::new(out)) {
                Ok((w, h)) => {
                    println!("Saved {}x{} screenshot to {}", w, h, out);
                    Some(0)
                }
                Err(e) => {
                    eprintln!("{}", e);
                    Some(1)
                }
            }
        }
        "snapshots" => {
            let vm = args.get(1).map(|s| s.as_str()).unwrap_or("");
            let res = dispatch_mcp_tool(&caps, "cli", "vmpal_snapshots", &json!({ "vm": vm }));
            print_mcp_result(&res)
        }
        "take-snapshot" => {
            let vm = args.get(1).map(|s| s.as_str()).unwrap_or("");
            let name = args.get(2).map(|s| s.as_str()).unwrap_or("Snapshot");
            let res = dispatch_mcp_tool(&caps, "cli", "vmpal_take_snapshot", &json!({ "vm": vm, "name": name }));
            print_mcp_result(&res)
        }
        "revert-snapshot" => {
            let vm = args.get(1).map(|s| s.as_str()).unwrap_or("");
            let name = args.get(2).map(|s| s.as_str()).unwrap_or("");
            let res = dispatch_mcp_tool(&caps, "cli", "vmpal_revert_snapshot", &json!({ "vm": vm, "name": name }));
            print_mcp_result(&res)
        }
        _ => None,
    }
}

fn print_mcp_result(res: &Value) -> Option<i32> {
    let is_err = res.get("isError").and_then(|v| v.as_bool()).unwrap_or(false);
    if let Some(arr) = res.get("content").and_then(|v| v.as_array()) {
        for item in arr {
            if let Some(txt) = item.get("text").and_then(|v| v.as_str()) {
                if is_err {
                    eprintln!("{}", txt);
                } else {
                    println!("{}", txt);
                }
            }
        }
    }
    Some(if is_err { 1 } else { 0 })
}
