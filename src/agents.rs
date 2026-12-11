use crate::backend::{self, HubScriptTarget};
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
    pub name: &'static str,
    pub config_path: PathBuf,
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

    let specs: Vec<(&'static str, PathBuf, Vec<PathBuf>, AgentConfigFormat)> = vec![
        (
            "Claude Code",
            home.join(".claude.json"),
            vec![home.join(".claude")],
            AgentConfigFormat::JsonMcpServers,
        ),
        (
            "Codex",
            codex_home.join("config.toml"),
            vec![codex_home.clone()],
            AgentConfigFormat::TomlMcpServers,
        ),
        (
            "Antigravity",
            home.join(".gemini/antigravity/mcp_config.json"),
            vec![home.join(".gemini")],
            AgentConfigFormat::JsonMcpServers,
        ),
        (
            "Cursor",
            home.join(".cursor/mcp.json"),
            vec![home.join(".cursor")],
            AgentConfigFormat::JsonMcpServers,
        ),
        (
            "VS Code (GitHub Copilot)",
            config_home.join("Code/User/mcp.json"),
            vec![config_home.join("Code")],
            AgentConfigFormat::JsonServers,
        ),
        (
            "Grok Build",
            home.join(".grok/mcp_config.json"),
            vec![home.join(".grok")],
            AgentConfigFormat::JsonMcpServers,
        ),
        (
            "Cline",
            home.join(".cline/data/settings/cline_mcp_settings.json"),
            vec![home.join(".cline")],
            AgentConfigFormat::JsonMcpServers,
        ),
        (
            "OpenCode",
            config_home.join("opencode/opencode.json"),
            vec![config_home.join("opencode"), home.join(".opencode")],
            AgentConfigFormat::JsonLocalMcp,
        ),
        (
            "Kilo Code",
            config_home.join("kilo/kilo.json"),
            vec![config_home.join("kilo")],
            AgentConfigFormat::JsonLocalMcp,
        ),
        (
            "Kiro",
            home.join(".kiro/settings/mcp.json"),
            vec![home.join(".kiro")],
            AgentConfigFormat::JsonMcpServers,
        ),
        (
            "GitHub Copilot CLI",
            copilot_home.join("mcp-config.json"),
            vec![copilot_home.clone()],
            AgentConfigFormat::JsonMcpServers,
        ),
        (
            "Factory Droid",
            home.join(".factory/mcp.json"),
            vec![home.join(".factory")],
            AgentConfigFormat::JsonMcpServers,
        ),
        (
            "Augment Code",
            home.join(".augment/settings.json"),
            vec![home.join(".augment")],
            AgentConfigFormat::JsonMcpServers,
        ),
    ];

    let exe_str = exe_path.to_string_lossy().to_string();

    specs
        .into_iter()
        .map(|(name, config_path, detect_dirs, format)| {
            let status = inspect_agent_status(&config_path, &detect_dirs, format, &exe_str);
            CodingAgentEntry {
                name,
                config_path,
                format,
                status,
            }
        })
        .collect()
}

fn inspect_agent_status(
    config_path: &Path,
    detect_dirs: &[PathBuf],
    format: AgentConfigFormat,
    exe_str: &str,
) -> AgentInstallStatus {
    let installed = config_path.exists() || detect_dirs.iter().any(|d| d.exists());
    if !installed {
        return AgentInstallStatus::NotFound;
    }
    let Ok(raw) = fs::read_to_string(config_path) else {
        return AgentInstallStatus::Available;
    };
    match format {
        AgentConfigFormat::TomlMcpServers => {
            inspect_toml_server_status(&raw, &format!("mcp_servers.{}", TOML_KEY), exe_str)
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

/// Inspects only the target `[table]` section in a TOML file for `command = "<exe>"`.
fn inspect_toml_server_status(raw: &str, table: &str, exe_str: &str) -> AgentInstallStatus {
    let target_header = format!("[{}]", table);
    let mut in_section = false;
    let mut found_section = false;
    let escaped = exe_str.replace('\\', "\\\\").replace('"', "\\\"");

    for line in raw.lines() {
        let code = line.split('#').next().unwrap_or("").trim();
        if code.starts_with('[') && code.ends_with(']') {
            if code == target_header {
                in_section = true;
                found_section = true;
            } else {
                in_section = false;
            }
            continue;
        }
        if in_section {
            if let Some(rest) = code.strip_prefix("command") {
                let rest = rest.trim();
                if let Some(val) = rest.strip_prefix('=') {
                    let val = val.trim();
                    let quoted = format!("\"{}\"", escaped);
                    let single_quoted = format!("'{}'", exe_str);
                    if val == quoted || val == single_quoted {
                        return AgentInstallStatus::Added;
                    }
                    return AgentInstallStatus::Outdated;
                }
            }
        }
    }

    if found_section {
        AgentInstallStatus::Outdated
    } else {
        AgentInstallStatus::Available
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
                    serde_json::from_str::<Value>(&raw).map_err(|_| {
                        format!("{} isn't a valid JSON object.", agent.config_path.display())
                    })?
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
            let trimmed = cleaned.trim_end();
            let final_out = if trimmed.is_empty() {
                String::new()
            } else {
                format!("{}\n", trimmed)
            };
            fs::write(&agent.config_path, final_out).map_err(|e| e.to_string())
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
        let code = line.split('#').next().unwrap_or("").trim();
        if code.starts_with('[') && code.ends_with(']') {
            skipping = code == exact || code.starts_with(&prefix);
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

pub fn handle_mcp_request(caps: &HostCapabilities, req: &Value) -> Option<Value> {
    let id = req.get("id").cloned();
    let method = req.get("method").and_then(|m| m.as_str()).unwrap_or("");
    let params = req.get("params").cloned().unwrap_or_else(|| json!({}));

    // Per JSON-RPC 2.0, any request without an `id` is a notification and must receive no response
    let req_id = id?;

    let response = match method {
        "initialize" => json!({
            "jsonrpc": "2.0",
            "id": req_id,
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
            "id": req_id,
            "result": {}
        }),
        "tools/list" => json!({
            "jsonrpc": "2.0",
            "id": req_id,
            "result": { "tools": mcp_tool_definitions() }
        }),
        "tools/call" => {
            let tool_name = params.get("name").and_then(|v| v.as_str()).unwrap_or("");
            let args = params
                .get("arguments")
                .cloned()
                .unwrap_or_else(|| json!({}));
            let result = dispatch_mcp_tool(caps, "mcp", tool_name, &args);
            json!({
                "jsonrpc": "2.0",
                "id": req_id,
                "result": result
            })
        }
        _ => json!({
            "jsonrpc": "2.0",
            "id": req_id,
            "error": { "code": -32601, "message": format!("Method not found: {}", method) }
        }),
    };

    Some(response)
}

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

        if let Some(response) = handle_mcp_request(&caps, &req) {
            let _ = writeln!(out, "{}", response);
            let _ = out.flush();
        }
    }
    0
}

fn mcp_tool_definitions() -> Value {
    json!([
        {
            "name": "vmstudio_list_vms",
            "description": "List all virtual machines in the library with their state, CPU, memory, disk, SSH port, and agent control setting.",
            "inputSchema": { "type": "object", "properties": {} }
        },
        {
            "name": "vmstudio_get_vm",
            "description": "Get full configuration, runtime status, snapshots, shared folders, and port forwards for a virtual machine by name or ID.",
            "inputSchema": {
                "type": "object",
                "properties": { "vm": { "type": "string", "description": "VM name or ID" } },
                "required": ["vm"]
            }
        },
        {
            "name": "vmstudio_create_vm",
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
            "name": "vmstudio_update_vm",
            "description": "Update a VM's hardware settings, grow its disk (when stopped), or toggle agent control.",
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
            "name": "vmstudio_start_vm",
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
            "name": "vmstudio_stop_vm",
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
            "name": "vmstudio_pause_vm",
            "description": "Pause execution of a running VM via QMP.",
            "inputSchema": {
                "type": "object",
                "properties": { "vm": { "type": "string" } },
                "required": ["vm"]
            }
        },
        {
            "name": "vmstudio_suspend_vm",
            "description": "Suspend a running VM to disk (saves RAM & device state so starting resumes right where it left off).",
            "inputSchema": {
                "type": "object",
                "properties": { "vm": { "type": "string" } },
                "required": ["vm"]
            }
        },
        {
            "name": "vmstudio_clone_vm",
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
            "name": "vmstudio_restart_vm",
            "description": "Restart or resume a running VM via QMP.",
            "inputSchema": {
                "type": "object",
                "properties": { "vm": { "type": "string" } },
                "required": ["vm"]
            }
        },
        {
            "name": "vmstudio_delete_vm",
            "description": "Stop and remove a VM from the library along with its disk and runtime files.",
            "inputSchema": {
                "type": "object",
                "properties": { "vm": { "type": "string" } },
                "required": ["vm"]
            }
        },
        {
            "name": "vmstudio_status",
            "description": "Check whether a VM is running, QMP reachable, and ready for agent commands.",
            "inputSchema": {
                "type": "object",
                "properties": { "vm": { "type": "string" } },
                "required": ["vm"]
            }
        },
        {
            "name": "vmstudio_exec",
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
            "name": "vmstudio_screenshot",
            "description": "Capture the live framebuffer of a running VM via QMP screendump as a PNG image.",
            "inputSchema": {
                "type": "object",
                "properties": { "vm": { "type": "string" } },
                "required": ["vm"]
            }
        },
        {
            "name": "vmstudio_type_text",
            "description": "Type ASCII text directly into a running VM keyboard via QMP send-key.",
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
            "name": "vmstudio_console_read",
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
            "name": "vmstudio_console_write",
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
            "name": "vmstudio_key",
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
            "name": "vmstudio_mouse_button",
            "description": "Move pointer and optionally click inside a running VM using screenshot pixel coordinates (x, y).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "vm": { "type": "string" },
                    "x": { "type": "integer", "description": "Horizontal coordinate in screenshot pixels" },
                    "y": { "type": "integer", "description": "Vertical coordinate in screenshot pixels" },
                    "button": { "type": "string", "enum": ["left", "right", "middle"] }
                },
                "required": ["vm", "x", "y"]
            }
        },
        {
            "name": "vmstudio_act",
            "description": "Execute a batch of 1 to 50 screen input actions (key, left_click, right_click, middle_click, move) in a running VM using screenshot pixel coordinates.",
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
            "name": "vmstudio_send_files",
            "description": "Copy host files into a VM's shared folder (/media/VMStudio).",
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
            "name": "vmstudio_snapshots",
            "description": "List snapshots of a virtual machine.",
            "inputSchema": {
                "type": "object",
                "properties": { "vm": { "type": "string" } },
                "required": ["vm"]
            }
        },
        {
            "name": "vmstudio_take_snapshot",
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
            "name": "vmstudio_revert_snapshot",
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
            "name": "vmstudio_list_containers",
            "description": "List Docker/Podman containers on this host.",
            "inputSchema": { "type": "object", "properties": {} }
        },
        {
            "name": "vmstudio_run_container",
            "description": "Run a container from an image (e.g. nginx, alpine, python:3.12-slim) respecting configured CPU/memory limits.",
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
            "name": "vmstudio_container_exec",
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
            "name": "vmstudio_list_scripts",
            "description": "List saved Hub scripts and their target machines.",
            "inputSchema": { "type": "object", "properties": {} }
        },
        {
            "name": "vmstudio_run_script",
            "description": "Run a Hub script on its configured target (respecting host script policy and VM agent control permissions).",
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
    // Normalize convenient short aliases (vm_* -> vmstudio_*)
    let tool = match raw_tool {
        "vm_list" => "vmstudio_list_vms",
        "vm_get" => "vmstudio_get_vm",
        "vm_create" => "vmstudio_create_vm",
        "vm_update" => "vmstudio_update_vm",
        "vm_start" => "vmstudio_start_vm",
        "vm_stop" => "vmstudio_stop_vm",
        "vm_pause" => "vmstudio_pause_vm",
        "vm_suspend" => "vmstudio_suspend_vm",
        "vm_clone" => "vmstudio_clone_vm",
        "vm_restart" => "vmstudio_restart_vm",
        "vm_delete" => "vmstudio_delete_vm",
        "vm_status" => "vmstudio_status",
        "vm_exec" => "vmstudio_exec",
        "vm_screenshot" => "vmstudio_screenshot",
        "vm_snapshots" => "vmstudio_snapshots",
        "vm_take_snapshot" => "vmstudio_take_snapshot",
        "vm_revert_snapshot" => "vmstudio_revert_snapshot",
        other => other,
    };

    let mut store = backend::load_library(caps);

    if !store.agents_can_manage_vms {
        let msg = "Coding agents cannot manage VMs yet. Enable 'Let coding agents on this PC manage all VMs' in Settings -> AI Agents.";
        log_agent_event(caps, source, tool, "-", false, msg);
        return mcp_text(msg.to_string(), true);
    }

    match tool {
        "vmstudio_list_vms" => {
            let items: Vec<Value> = store
                .vms
                .iter()
                .map(|vm| {
                    let meta = backend::load_runtime_meta(&caps.data_dir, &vm.id);
                    let status = match &meta {
                        Some(m) if m.paused => "paused",
                        Some(_) => "running",
                        None if backend::has_suspended_state(&caps.data_dir, &vm.id) => "suspended",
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

        "vmstudio_get_vm" => {
            let q = args.get("vm").and_then(|v| v.as_str()).unwrap_or("");
            let Some(idx) = find_vm_index(&store, q) else {
                return mcp_text(format!("VM \"{}\" not found.", q), true);
            };
            let vm = &store.vms[idx];
            let meta = backend::load_runtime_meta(&caps.data_dir, &vm.id);
            let out = json!({
                "vm": vm,
                "runtime": meta,
                "suspended": backend::has_suspended_state(&caps.data_dir, &vm.id),
                "disk_exists": Path::new(&vm.disk_path).exists()
            });
            log_agent_event(caps, source, tool, &vm.name, true, "Read VM details");
            mcp_text(serde_json::to_string_pretty(&out).unwrap_or_default(), false)
        }

        "vmstudio_create_vm" => {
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
            let id = format!(
                "vm-{}-{}",
                slug.trim_matches('-'),
                &Uuid::new_v4().to_string()[..6]
            );
            let loc = store
                .locations
                .first()
                .cloned()
                .unwrap_or_else(|| caps.data_dir.join("VMs").to_string_lossy().to_string());
            let disk_path = Path::new(&loc)
                .join(format!("{}.qcow2", id))
                .to_string_lossy()
                .to_string();
            let ssh_port = backend::next_free_ssh_port(&store.vms);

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
                terminal_only: guest == GuestOs::AlpineLinux || guest == GuestOs::UbuntuServer,
                display_sizing: DisplaySizing::MatchWindow,
                display_width: 1280,
                display_height: 800,
                account_user: "agent".to_string(),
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

        "vmstudio_update_vm" => {
            let q = args.get("vm").and_then(|v| v.as_str()).unwrap_or("");
            let Some(idx) = find_vm_index(&store, q) else {
                return mcp_text(format!("VM \"{}\" not found.", q), true);
            };
            let mut resize_note = String::new();
            if let Some(d) = args.get("disk_gb").and_then(|v| v.as_u64()) {
                let target_gb = (d as u32).clamp(4, 256);
                let vm_snapshot = store.vms[idx].clone();
                if target_gb != vm_snapshot.disk_limit_gb {
                    match backend::resize_disk_image(caps, &vm_snapshot, target_gb) {
                        Ok(msg) => {
                            store.vms[idx].disk_limit_gb = target_gb;
                            resize_note = format!(" {}", msg);
                        }
                        Err(e) => return mcp_text(e, true),
                    }
                }
            }
            let vm = &mut store.vms[idx];
            if let Some(c) = args.get("cpus").and_then(|v| v.as_u64()) {
                vm.cpu_count = (c as u32).clamp(1, caps.host_cpus.max(1));
            }
            if let Some(m) = args.get("memory_mb").and_then(|v| v.as_u64()) {
                vm.memory_mb = (m as u32).clamp(512, caps.host_ram_total_mb.max(1024) as u32);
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
            mcp_text(format!("Updated VM \"{}\".{}", name, resize_note), false)
        }

        "vmstudio_start_vm" => {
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

        "vmstudio_stop_vm" => {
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

        "vmstudio_pause_vm" => {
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

        "vmstudio_suspend_vm" => {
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

        "vmstudio_clone_vm" => {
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
            clone.ssh_host_port = backend::next_free_ssh_port(&store.vms);
            for pf in &mut clone.port_forwards {
                if pf.guest_port == 22 {
                    pf.host_port = clone.ssh_host_port;
                }
            }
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

        "vmstudio_restart_vm" => {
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

        "vmstudio_delete_vm" => {
            let q = args.get("vm").and_then(|v| v.as_str()).unwrap_or("");
            let Some(idx) = find_vm_index(&store, q) else {
                return mcp_text(format!("VM \"{}\" not found.", q), true);
            };
            let vm = store.vms.remove(idx);
            let cleanup = backend::delete_vm_files(caps, &vm);
            let _ = backend::save_library(&caps.data_dir, &store);
            match cleanup {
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

        "vmstudio_status" => {
            let q = args.get("vm").and_then(|v| v.as_str()).unwrap_or("");
            let Some(idx) = find_vm_index(&store, q) else {
                return mcp_text(format!("VM \"{}\" not found.", q), true);
            };
            let vm = &store.vms[idx];
            let meta = backend::load_runtime_meta(&caps.data_dir, &vm.id);
            let qmp_ok = meta
                .as_ref()
                .and_then(|m| {
                    backend::qmp_command(Path::new(&m.qmp_socket), "query-status", None).ok()
                })
                .is_some();
            let status = json!({
                "vm": vm.name,
                "id": vm.id,
                "running": meta.is_some(),
                "paused": meta.as_ref().map(|m| m.paused).unwrap_or(false),
                "suspended": backend::has_suspended_state(&caps.data_dir, &vm.id),
                "pid": meta.as_ref().map(|m| m.pid),
                "screenWidth": meta.as_ref().map(|m| m.screen_width),
                "screenHeight": meta.as_ref().map(|m| m.screen_height),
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

        "vmstudio_exec" => {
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
                        &format!(
                            "exec `{}` -> exit {}",
                            cmd.chars().take(40).collect::<String>(),
                            res.exit_code
                        ),
                    );
                    mcp_text(
                        serde_json::to_string_pretty(&res).unwrap_or_default(),
                        res.exit_code != 0,
                    )
                }
                Err(e) => {
                    log_agent_event(caps, source, tool, &vm.name, false, &e);
                    mcp_text(e, true)
                }
            }
        }

        "vmstudio_screenshot" => {
            let q = args.get("vm").and_then(|v| v.as_str()).unwrap_or("");
            let Some(idx) = find_vm_index(&store, q) else {
                return mcp_text(format!("VM \"{}\" not found.", q), true);
            };
            let vm = &store.vms[idx];
            if !vm.agent_control_enabled {
                return mcp_text(
                    "Agent control is off for this VM. Allow it in VM Settings -> AI Agents."
                        .into(),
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

        "vmstudio_type_text" => {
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
                    log_agent_event(
                        caps,
                        source,
                        tool,
                        &vm.name,
                        true,
                        &format!("Typed {} keys", n),
                    );
                    mcp_text(
                        format!("Typed {} key events into \"{}\".", n, vm.name),
                        false,
                    )
                }
                Err(e) => mcp_text(e, true),
            }
        }

        "vmstudio_console_read" => {
            let q = args.get("vm").and_then(|v| v.as_str()).unwrap_or("");
            let max_chars = args
                .get("maxChars")
                .and_then(|v| v.as_u64())
                .unwrap_or(4096) as usize;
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

        "vmstudio_console_write" => {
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
                    mcp_text(
                        format!("Sent {} bytes to serial console of \"{}\".", text.len(), vm.name),
                        false,
                    )
                }
                Err(e) => mcp_text(e, true),
            }
        }

        "vmstudio_key" => {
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
                    log_agent_event(
                        caps,
                        source,
                        tool,
                        &vm.name,
                        true,
                        &format!("Sent keys {:?}", keys),
                    );
                    mcp_text(format!("Sent keys {:?} to \"{}\".", keys, vm.name), false)
                }
                Err(e) => mcp_text(e, true),
            }
        }

        "vmstudio_mouse_button" => {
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
                    log_agent_event(
                        caps,
                        source,
                        tool,
                        &vm.name,
                        true,
                        &format!("Mouse ({}, {})", x, y),
                    );
                    mcp_text(
                        format!("Moved pointer to ({}, {}) in \"{}\".", x, y, vm.name),
                        false,
                    )
                }
                Err(e) => mcp_text(e, true),
            }
        }

        "vmstudio_act" => {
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
                            .map(|a| {
                                a.iter()
                                    .filter_map(|v| v.as_str().map(|s| s.to_string()))
                                    .collect()
                            })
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
                        if let Err(e) = backend::send_vm_mouse(caps, &vm.id, x, y, btn, btn.is_some())
                        {
                            return mcp_text(e, true);
                        }
                        done += 1;
                    }
                    other => {
                        return mcp_text(format!("“{}” isn't a supported action.", other), true);
                    }
                }
            }
            log_agent_event(
                caps,
                source,
                tool,
                &vm.name,
                true,
                &format!("Executed {} actions", done),
            );
            mcp_text(format!("Completed {} actions on \"{}\".", done, vm.name), false)
        }

        "vmstudio_send_files" => {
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
                .map(|a| {
                    a.iter()
                        .filter_map(|v| v.as_str().map(|s| s.to_string()))
                        .collect()
                })
                .unwrap_or_default();
            match backend::send_files_to_vm(caps, vm, &paths) {
                Ok(copied) => {
                    log_agent_event(
                        caps,
                        source,
                        tool,
                        &vm.name,
                        true,
                        &format!("Copied {} files", copied.len()),
                    );
                    mcp_text(serde_json::to_string_pretty(&copied).unwrap_or_default(), false)
                }
                Err(e) => mcp_text(e, true),
            }
        }

        "vmstudio_snapshots" => {
            let q = args.get("vm").and_then(|v| v.as_str()).unwrap_or("");
            let Some(idx) = find_vm_index(&store, q) else {
                return mcp_text(format!("VM \"{}\" not found.", q), true);
            };
            let vm = &store.vms[idx];
            mcp_text(
                serde_json::to_string_pretty(&vm.snapshots).unwrap_or_default(),
                false,
            )
        }

        "vmstudio_take_snapshot" => {
            let q = args.get("vm").and_then(|v| v.as_str()).unwrap_or("");
            let snap_name = args
                .get("name")
                .and_then(|v| v.as_str())
                .unwrap_or("Agent Snapshot")
                .trim();
            if snap_name.is_empty() {
                return mcp_text("Enter a name for the snapshot.".into(), true);
            }
            let Some(idx) = find_vm_index(&store, q) else {
                return mcp_text(format!("VM \"{}\" not found.", q), true);
            };
            let vm = store.vms[idx].clone();
            if !vm.agent_control_enabled {
                return mcp_text("Agent control is off for this VM.".into(), true);
            }
            let running = backend::load_runtime_meta(&caps.data_dir, &vm.id).is_some();
            match backend::create_qcow2_snapshot(caps, &vm, snap_name) {
                Ok((tag, size_bytes)) => {
                    let snap = VmSnapshot {
                        id: Uuid::new_v4().to_string(),
                        name: snap_name.to_string(),
                        tag,
                        created_at: Utc::now(),
                        while_running: running,
                        size_bytes,
                        real_qcow2: true,
                    };
                    store.vms[idx].snapshots.insert(0, snap.clone());
                    let _ = backend::save_library(&caps.data_dir, &store);
                    log_agent_event(
                        caps,
                        source,
                        tool,
                        &vm.name,
                        true,
                        &format!("Snapshot \"{}\"", snap_name),
                    );
                    mcp_text(serde_json::to_string_pretty(&snap).unwrap_or_default(), false)
                }
                Err(e) => {
                    log_agent_event(caps, source, tool, &vm.name, false, &e);
                    mcp_text(format!("Failed taking snapshot: {}", e), true)
                }
            }
        }

        "vmstudio_revert_snapshot" => {
            let q = args.get("vm").and_then(|v| v.as_str()).unwrap_or("");
            let snap_name = args.get("name").and_then(|v| v.as_str()).unwrap_or("");
            let Some(idx) = find_vm_index(&store, q) else {
                return mcp_text(format!("VM \"{}\" not found.", q), true);
            };
            let vm = &store.vms[idx];
            if !vm.agent_control_enabled {
                return mcp_text("Agent control is off for this VM.".into(), true);
            }
            let snap_tag = vm
                .snapshots
                .iter()
                .find(|s| s.name == snap_name || s.tag == snap_name)
                .map(|s| {
                    if s.tag.is_empty() {
                        s.name.as_str()
                    } else {
                        s.tag.as_str()
                    }
                })
                .unwrap_or(snap_name);
            match backend::revert_qcow2_snapshot(caps, vm, snap_tag) {
                Ok(()) => {
                    log_agent_event(
                        caps,
                        source,
                        tool,
                        &vm.name,
                        true,
                        &format!("Reverted to \"{}\"", snap_name),
                    );
                    mcp_text(
                        format!("Reverted \"{}\" to snapshot \"{}\".", vm.name, snap_name),
                        false,
                    )
                }
                Err(e) => {
                    log_agent_event(caps, source, tool, &vm.name, false, &e);
                    mcp_text(e, true)
                }
            }
        }

        "vmstudio_list_containers" => match backend::list_containers(caps, store.containers.engine)
        {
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
                            "paused": c.paused,
                            "ports": c.ports,
                            "project": c.project,
                            "engine": c.engine
                        })
                    })
                    .collect();
                mcp_text(serde_json::to_string_pretty(&items).unwrap_or_default(), false)
            }
            Err(e) => mcp_text(e, true),
        },

        "vmstudio_run_container" => {
            let image = args.get("image").and_then(|v| v.as_str()).unwrap_or("");
            let name = args.get("name").and_then(|v| v.as_str());
            let hp = args.get("host_port").and_then(|v| v.as_u64()).map(|v| v as u16);
            let cp = args
                .get("container_port")
                .and_then(|v| v.as_u64())
                .map(|v| v as u16);
            match backend::container_run(
                caps,
                store.containers.engine,
                image,
                name,
                hp,
                cp,
                Some(store.containers.cpu_limit),
                Some(store.containers.memory_limit_gb),
            ) {
                Ok(id) => {
                    log_agent_event(
                        caps,
                        source,
                        tool,
                        image,
                        true,
                        &format!("Started container {}", id),
                    );
                    mcp_text(format!("Started container {}", id), false)
                }
                Err(e) => mcp_text(e, true),
            }
        }

        "vmstudio_container_exec" => {
            let id = args.get("container").and_then(|v| v.as_str()).unwrap_or("");
            let cmd = args.get("command").and_then(|v| v.as_str()).unwrap_or("");
            match backend::container_exec(caps, store.containers.engine, id, cmd) {
                Ok(out) => mcp_text(out, false),
                Err(e) => mcp_text(e, true),
            }
        }

        "vmstudio_list_scripts" => {
            let items: Vec<Value> = store
                .scripts
                .iter()
                .map(|s| {
                    json!({
                        "id": s.id,
                        "name": s.name,
                        "language": s.language.label(),
                        "run_on_this_pc": s.run_on_this_pc,
                        "target_vm_ids": s.target_vm_ids,
                        "clone_each_run": s.clone_each_run,
                        "timeout_seconds": s.timeout_seconds
                    })
                })
                .collect();
            mcp_text(serde_json::to_string_pretty(&items).unwrap_or_default(), false)
        }

        "vmstudio_run_script" => {
            let q = args.get("script").and_then(|v| v.as_str()).unwrap_or("");
            let Some(sidx) = store
                .scripts
                .iter()
                .position(|s| s.id.eq_ignore_ascii_case(q) || s.name.eq_ignore_ascii_case(q))
            else {
                return mcp_text(format!("Script \"{}\" not found.", q), true);
            };
            let script = store.scripts[sidx].clone();

            let run = if script.run_on_this_pc {
                match store.host_scripts_policy {
                    HostScriptsPolicy::Off => {
                        let msg = "AI agents can't run Hub scripts on this PC (policy is Off). Change 'Scripts on this PC' in Settings -> AI Agents.";
                        log_agent_event(caps, source, tool, &script.name, false, msg);
                        return mcp_text(msg.into(), true);
                    }
                    HostScriptsPolicy::AskInApp => {
                        let msg = "Host script policy is set to 'App Only'. Run this script inside VM Studio, or set 'Scripts on this PC' to 'Allow Agents' in Settings -> AI Agents.";
                        log_agent_event(caps, source, tool, &script.name, false, msg);
                        return mcp_text(msg.into(), true);
                    }
                    HostScriptsPolicy::Allow => backend::run_hub_script(
                        caps,
                        &script.body,
                        script.language,
                        HubScriptTarget::ThisPc,
                        script.timeout_seconds,
                    ),
                }
            } else {
                let Some(vm) = script
                    .target_vm_ids
                    .first()
                    .and_then(|id| store.vms.iter().find(|v| &v.id == id))
                    .cloned()
                else {
                    let msg = format!(
                        "Script \"{}\" targets a VM, but no valid target VM is configured.",
                        script.name
                    );
                    log_agent_event(caps, source, tool, &script.name, false, &msg);
                    return mcp_text(msg, true);
                };
                if !vm.agent_control_enabled {
                    let msg = format!(
                        "Agent control is off for target VM \"{}\". Allow it in VM Settings -> AI Agents.",
                        vm.name
                    );
                    log_agent_event(caps, source, tool, &vm.name, false, &msg);
                    return mcp_text(msg, true);
                }
                if script.clone_each_run {
                    backend::run_hub_script_on_cloned_vm(
                        caps,
                        &script.body,
                        script.language,
                        &vm,
                        &store.vms,
                        script.timeout_seconds,
                    )
                } else {
                    backend::run_hub_script(
                        caps,
                        &script.body,
                        script.language,
                        HubScriptTarget::Vm(&vm),
                        script.timeout_seconds,
                    )
                }
            };

            let ok = run.exit_code == 0;
            store.scripts[sidx].runs.insert(0, run.clone());
            let _ = backend::save_library(&caps.data_dir, &store);
            log_agent_event(
                caps,
                source,
                tool,
                &script.name,
                ok,
                &format!("exit {}", run.exit_code),
            );
            mcp_text(serde_json::to_string_pretty(&run).unwrap_or_default(), !ok)
        }

        _ => mcp_text(format!("Unknown tool: {}", raw_tool), true),
    }
}

fn encode_base64(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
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
// STANDALONE CLI RUNNER
// ============================================================================

pub fn parse_start_headless(args: &[String]) -> bool {
    args.iter().any(|a| a == "--headless")
}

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
                "VM Studio CLI & MCP Server (vm-studio)\n\n\
                 Commands:\n  \
                 mcp                                  Start stdio MCP JSON-RPC 2.0 server for AI agents\n  \
                 list                                 List all virtual machines\n  \
                 create <name> [--os ubuntu|alpine|debian|fedora|arch|windows] [--iso <path>] [--cpus N] [--ram-mb N] [--disk-gb N]\n  \
                 start <vm> [--headless]              Start a VM with QEMU/KVM + QMP (graphical unless --headless)\n  \
                 stop <vm> [--force]                  Stop a running VM\n  \
                 pause <vm>                           Pause a running VM\n  \
                 resume <vm>                          Resume a paused VM\n  \
                 suspend <vm>                         Suspend a running VM to disk\n  \
                 clone <vm> [new-name]                Clone a stopped VM and its disk\n  \
                 delete <vm>                          Stop and remove a VM and its disk files\n  \
                 status <vm>                          Show VM runtime & agent control status\n  \
                 exec <vm> -- <command...>            Run a shell command inside a running VM\n  \
                 type-text <vm> <text> [--enter]      Type text directly into a running VM via QMP\n  \
                 console <vm> [--max-chars N]         Read recent serial console output\n  \
                 screenshot <vm> <out.png>            Capture a live VM screen via QMP screendump\n  \
                 snapshots <vm>                       List VM snapshots\n  \
                 take-snapshot <vm> <name>            Create a qcow2/QMP snapshot\n  \
                 revert-snapshot <vm> <name>          Revert a VM to a snapshot\n  \
                 check                                Check KVM, QEMU, Docker/Podman, and MCP readiness\n  \
                 logs [N]                             Print the last N (default 100) application log lines\n  \
                 export-diagnostics                   Write a timestamped diagnostics report bundle\n  \
                 --screenshot <file.png>              Launch GUI, render 120 frames, save PNG and exit"
            );
            Some(0)
        }
        "logs" => {
            let limit = args
                .get(1)
                .and_then(|s| s.parse::<usize>().ok())
                .unwrap_or(100)
                .clamp(1, 5000);
            let path = backend::app_log_path(&caps.data_dir);
            println!("Log file: {}", path.display());
            let lines = backend::read_app_log_tail(&caps.data_dir, limit);
            if lines.is_empty() {
                println!("(no log entries yet)");
            } else {
                for line in lines {
                    println!("{}", line);
                }
            }
            Some(0)
        }
        "export-diagnostics" => {
            let store = backend::load_library(&caps);
            match backend::export_diagnostics_bundle(&caps, &store) {
                Ok(p) => {
                    println!("Saved diagnostics bundle: {}", p.display());
                    Some(0)
                }
                Err(e) => {
                    eprintln!("Error: {}", e);
                    Some(1)
                }
            }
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
            println!(
                "KVM: {}",
                if caps.kvm_available {
                    "Ready"
                } else {
                    "Unavailable"
                }
            );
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
            let engine_summary = match (&caps.docker_path, &caps.podman_path) {
                (Some(d), Some(p)) => format!(
                    "docker ({}), podman ({}) [active: {}]",
                    d.display(),
                    p.display(),
                    backend::container_engine_bin_for(&caps, store.containers.engine)
                        .map(|(n, _)| n)
                        .unwrap_or("none")
                ),
                _ => backend::container_engine_bin(&caps)
                    .map(|(n, p)| format!("{} ({})", n, p.display()))
                    .unwrap_or_else(|| "Not found".into()),
            };
            println!("Container Engine: {}", engine_summary);
            println!("VMs in library: {}", store.vms.len());
            println!(
                "AI Agents: {} detected, {} connected (manage VMs: {})",
                found, added, store.agents_can_manage_vms
            );
            Some(0)
        }
        "list" => {
            let res = dispatch_mcp_tool(&caps, "cli", "vmstudio_list_vms", &json!({}));
            print_mcp_result(&res)
        }
        "create" => {
            let Some(name) = args.get(1) else {
                eprintln!("Usage: create <name> [--os ubuntu|alpine|windows] [--iso <path>] [--cpus N] [--ram-mb N] [--disk-gb N]");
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
                    "--iso" if i + 1 < args.len() => {
                        payload["iso_path"] = json!(args[i + 1]);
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
            let res = dispatch_mcp_tool(&caps, "cli", "vmstudio_create_vm", &payload);
            print_mcp_result(&res)
        }
        "start" => {
            let vm = args.get(1).map(|s| s.as_str()).unwrap_or("");
            let headless = parse_start_headless(args);
            let res = dispatch_mcp_tool(
                &caps,
                "cli",
                "vmstudio_start_vm",
                &json!({ "vm": vm, "headless": headless }),
            );
            print_mcp_result(&res)
        }
        "stop" => {
            let vm = args.get(1).map(|s| s.as_str()).unwrap_or("");
            let force = args.iter().any(|a| a == "--force");
            let res = dispatch_mcp_tool(
                &caps,
                "cli",
                "vmstudio_stop_vm",
                &json!({ "vm": vm, "force": force }),
            );
            print_mcp_result(&res)
        }
        "pause" => {
            let vm = args.get(1).map(|s| s.as_str()).unwrap_or("");
            let res = dispatch_mcp_tool(&caps, "cli", "vmstudio_pause_vm", &json!({ "vm": vm }));
            print_mcp_result(&res)
        }
        "resume" => {
            let vm = args.get(1).map(|s| s.as_str()).unwrap_or("");
            let res = dispatch_mcp_tool(&caps, "cli", "vmstudio_restart_vm", &json!({ "vm": vm }));
            print_mcp_result(&res)
        }
        "suspend" => {
            let vm = args.get(1).map(|s| s.as_str()).unwrap_or("");
            let res = dispatch_mcp_tool(&caps, "cli", "vmstudio_suspend_vm", &json!({ "vm": vm }));
            print_mcp_result(&res)
        }
        "clone" => {
            let vm = args.get(1).map(|s| s.as_str()).unwrap_or("");
            let mut payload = json!({ "vm": vm });
            if let Some(n) = args.get(2) {
                payload["name"] = json!(n);
            }
            let res = dispatch_mcp_tool(&caps, "cli", "vmstudio_clone_vm", &payload);
            print_mcp_result(&res)
        }
        "delete" => {
            let vm = args.get(1).map(|s| s.as_str()).unwrap_or("");
            let res = dispatch_mcp_tool(&caps, "cli", "vmstudio_delete_vm", &json!({ "vm": vm }));
            print_mcp_result(&res)
        }
        "status" => {
            let vm = args.get(1).map(|s| s.as_str()).unwrap_or("");
            let res = dispatch_mcp_tool(&caps, "cli", "vmstudio_status", &json!({ "vm": vm }));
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
            let res = dispatch_mcp_tool(
                &caps,
                "cli",
                "vmstudio_exec",
                &json!({ "vm": vm, "command": command }),
            );
            print_mcp_result(&res)
        }
        "type-text" => {
            let vm = args.get(1).map(|s| s.as_str()).unwrap_or("");
            let text = args.get(2).map(|s| s.as_str()).unwrap_or("");
            let enter = args.iter().any(|a| a == "--enter");
            let res = dispatch_mcp_tool(
                &caps,
                "cli",
                "vmstudio_type_text",
                &json!({ "vm": vm, "text": text, "enter": enter }),
            );
            print_mcp_result(&res)
        }
        "console" => {
            let vm = args.get(1).map(|s| s.as_str()).unwrap_or("");
            let mut max_chars = 4096u64;
            if let Some(pos) = args.iter().position(|a| a == "--max-chars") {
                if let Some(v) = args.get(pos + 1).and_then(|s| s.parse::<u64>().ok()) {
                    max_chars = v;
                }
            }
            let res = dispatch_mcp_tool(
                &caps,
                "cli",
                "vmstudio_console_read",
                &json!({ "vm": vm, "maxChars": max_chars }),
            );
            print_mcp_result(&res)
        }
        "screenshot" => {
            let vm = args.get(1).map(|s| s.as_str()).unwrap_or("");
            let out = args.get(2).map(|s| s.as_str()).unwrap_or("vm-screen.png");
            let store = backend::load_library(&caps);
            if !store.agents_can_manage_vms {
                eprintln!("Coding agents cannot manage VMs yet. Enable access in Settings -> AI Agents.");
                return Some(1);
            }
            let Some(idx) = find_vm_index(&store, vm) else {
                eprintln!("VM \"{}\" not found.", vm);
                return Some(1);
            };
            let target_vm = &store.vms[idx];
            if !target_vm.agent_control_enabled {
                eprintln!("Agent control is off for \"{}\".", target_vm.name);
                return Some(1);
            }
            match backend::capture_vm_screenshot(&caps, &target_vm.id, Path::new(out)) {
                Ok((w, h)) => {
                    log_agent_event(
                        &caps,
                        "cli",
                        "vmstudio_screenshot",
                        &target_vm.name,
                        true,
                        &format!("Saved {}x{} screenshot to {}", w, h, out),
                    );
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
            let res = dispatch_mcp_tool(&caps, "cli", "vmstudio_snapshots", &json!({ "vm": vm }));
            print_mcp_result(&res)
        }
        "take-snapshot" => {
            let vm = args.get(1).map(|s| s.as_str()).unwrap_or("");
            let name = args.get(2).map(|s| s.as_str()).unwrap_or("Snapshot");
            let res = dispatch_mcp_tool(
                &caps,
                "cli",
                "vmstudio_take_snapshot",
                &json!({ "vm": vm, "name": name }),
            );
            print_mcp_result(&res)
        }
        "revert-snapshot" => {
            let vm = args.get(1).map(|s| s.as_str()).unwrap_or("");
            let name = args.get(2).map(|s| s.as_str()).unwrap_or("");
            let res = dispatch_mcp_tool(
                &caps,
                "cli",
                "vmstudio_revert_snapshot",
                &json!({ "vm": vm, "name": name }),
            );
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{HubColor, HubScript, ScriptLanguage};

    fn test_caps(dir: &Path) -> HostCapabilities {
        HostCapabilities {
            qemu_path: None,
            qemu_img_path: None,
            docker_path: None,
            podman_path: None,
            ssh_path: None,
            kvm_available: false,
            host_cpus: 4,
            host_ram_total_mb: 8192,
            host_ram_avail_mb: 4096,
            data_dir: dir.to_path_buf(),
            exe_path: PathBuf::from("/usr/local/bin/vm-studio"),
        }
    }

    #[test]
    fn mcp_notifications_without_id_return_no_response() {
        let dir = std::env::temp_dir().join(format!("vmstudio-mcp-{}", Uuid::new_v4()));
        let caps = test_caps(&dir);

        assert!(handle_mcp_request(&caps, &json!({ "jsonrpc": "2.0", "method": "notifications/initialized" })).is_none());
        assert!(handle_mcp_request(&caps, &json!({ "jsonrpc": "2.0", "method": "custom_notification" })).is_none());

        let init = handle_mcp_request(&caps, &json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize" })).unwrap();
        assert_eq!(init["result"]["serverInfo"]["name"], "vm-studio");

        let tools = handle_mcp_request(&caps, &json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list" })).unwrap();
        let arr = tools["result"]["tools"].as_array().unwrap();
        assert_eq!(arr.len(), 29);
        assert!(arr.iter().all(|t| t["name"].as_str().unwrap().starts_with("vmstudio_")));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn host_scripts_policy_blocks_ask_in_app_and_off_and_never_falls_back_to_host() {
        let dir = std::env::temp_dir().join(format!("vmstudio-policy-{}", Uuid::new_v4()));
        fs::create_dir_all(&dir).unwrap();
        let caps = test_caps(&dir);

        let mut store = LibraryStore::empty_defaults(&dir);
        store.host_scripts_policy = HostScriptsPolicy::AskInApp;
        store.scripts.push(HubScript {
            id: "s-host".into(),
            name: "Host Echo".into(),
            language: ScriptLanguage::Shell,
            color: HubColor::Blue,
            body: "echo SHOULD_NOT_RUN".into(),
            run_on_this_pc: true,
            target_vm_ids: vec![],
            clone_each_run: false,
            timeout_seconds: 10,
            runs: vec![],
        });
        store.scripts.push(HubScript {
            id: "s-vm-missing".into(),
            name: "VM Missing".into(),
            language: ScriptLanguage::Shell,
            color: HubColor::Red,
            body: "echo MUST_NOT_FALLBACK_TO_HOST".into(),
            run_on_this_pc: false,
            target_vm_ids: vec![],
            clone_each_run: false,
            timeout_seconds: 10,
            runs: vec![],
        });
        backend::save_library(&dir, &store).unwrap();

        // AskInApp must block unattended MCP host execution
        let r1 = dispatch_mcp_tool(&caps, "mcp", "vmstudio_run_script", &json!({ "script": "Host Echo" }));
        assert_eq!(r1["isError"], true);

        // Missing VM target must NEVER fall back to host even when policy is Allow
        store.host_scripts_policy = HostScriptsPolicy::Allow;
        backend::save_library(&dir, &store).unwrap();
        let r2 = dispatch_mcp_tool(&caps, "mcp", "vmstudio_run_script", &json!({ "script": "VM Missing" }));
        assert_eq!(r2["isError"], true);
        assert!(r2["content"][0]["text"].as_str().unwrap().contains("no valid target VM"));

        // Allow permits explicit host script
        let r3 = dispatch_mcp_tool(&caps, "mcp", "vmstudio_run_script", &json!({ "script": "Host Echo" }));
        assert_eq!(r3["isError"], false);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn toml_inspection_is_scoped_to_mcp_servers_section() {
        let toml = r#"
[other_section]
command = "/usr/local/bin/vm-studio"

[mcp_servers.vm_studio]
command = "/old/path/vm-studio"
args = ["mcp"]
"#;
        assert_eq!(
            inspect_toml_server_status(toml, "mcp_servers.vm_studio", "/usr/local/bin/vm-studio"),
            AgentInstallStatus::Outdated
        );

        let updated = r#"
[mcp_servers.vm_studio]
command = "/usr/local/bin/vm-studio"
args = ["mcp"]
"#;
        assert_eq!(
            inspect_toml_server_status(updated, "mcp_servers.vm_studio", "/usr/local/bin/vm-studio"),
            AgentInstallStatus::Added
        );
    }

    #[test]
    fn cli_start_headless_flag_respects_argument() {
        assert!(!parse_start_headless(&["start".into(), "ubuntu".into()]));
        assert!(parse_start_headless(&[
            "start".into(),
            "ubuntu".into(),
            "--headless".into()
        ]));
    }
}
