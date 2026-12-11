# VM Studio

Desktop virtualization, containers, Hub scripts, remote SSH computers, and MCP AI agent control powered by QEMU/KVM.

## Features
- **Virtual Machines**: Create and run Linux (any ISO image: Ubuntu, Debian, Fedora, Arch, Alpine, etc.) and Windows VMs with QEMU/KVM, UEFI OVMF firmware, VirtIO-SCSI ISO boot, interactive live framebuffer preview, audio, disk resizing, snapshots, and suspend-to-disk.
- **AI Agents & MCP Server**: Built-in stdio Model Context Protocol server (`vm-studio mcp`) with 29 `vmstudio_*` tools for creating, starting, stopping, snapshotting, viewing screens, typing keys, clicking pixels, reading serial consoles, and running commands in VMs—plus one-click MCP setup for Claude Code, Codex, Antigravity, Cursor, VS Code Copilot, Grok Build, Cline, OpenCode, and more.
- **Containers**: Manage local Docker/Podman containers, inspect logs, enforce CPU/memory limits, and pull/run any image from the gallery or custom registry reference.
- **Hub**: Organize and run color-coded Shell and PowerShell scripts on your PC or inside VMs (including ephemeral cloned VM runs and configurable timeouts) with full run history.
- **Remote**: Connect to and run commands on remote computers over SSH, Tailscale, or Cloudflare Tunnel (`cloudflared`).

## Build & Run
```bash
cargo build --release
./target/release/vm-studio
```

## CLI & MCP Usage
```bash
./target/release/vm-studio check
./target/release/vm-studio mcp
./target/release/vm-studio list
./target/release/vm-studio create my-vm --os ubuntu --iso ~/Downloads/ubuntu.iso
./target/release/vm-studio start my-vm --headless
./target/release/vm-studio exec my-vm -- uname -a
```
