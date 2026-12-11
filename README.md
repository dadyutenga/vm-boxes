# vm-boxes

Desktop virtualization, containers, Hub scripts, remote computers, and MCP AI agent control powered by QEMU/KVM.

## Features
- **Virtual Machines**: Create and run Linux (any ISO image: Ubuntu, Debian, Fedora, Arch, Alpine, etc.) and Windows VMs with QEMU/KVM, UEFI OVMF firmware, VirtIO-SCSI ISO boot, live framebuffer screen preview, snapshots, and suspend-to-disk.
- **AI Agents & MCP Server**: Built-in stdio Model Context Protocol server (`vm-deck mcp`) with 29 tools for creating, starting, stopping, snapshotting, viewing screens, typing keys, reading serial consoles, and running commands in VMs—plus one-click setup for Claude Code, Codex, Antigravity, Cursor, VS Code Copilot, Grok Build, Cline, OpenCode, and more.
- **Containers**: Manage local Docker/Podman containers, inspect logs, and launch new containers from the gallery.
- **Hub**: Organize and run color-coded Shell and PowerShell scripts on your PC or inside VMs with full run history.
- **Remote**: Connect to and manage remote computers over SSH, Tailscale, or Cloudflare Tunnel.

## Build & Run
```bash
cargo build --release
./target/release/vm-deck
```

## CLI & MCP Usage
```bash
./target/release/vm-deck check
./target/release/vm-deck mcp
./target/release/vm-deck list
```
