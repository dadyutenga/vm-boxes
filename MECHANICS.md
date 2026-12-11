# Verified Mechanics Extracted from VMPal-x86_64.AppImage

Extracted from SquashFS at byte offset `944632` (`0xe69f8`) inside `/home/dadi/Downloads/VMPal-x86_64.AppImage` using `unsquashfs`, `nm`, `readelf`, and `objdump` on the unstripped ELF binary `usr/bin/vmpal`, its embedded GResource `/com/tableplus/VMPal/style.css` (`.gresource.vmpal` at `0x5534e0`), localization catalog `usr/share/locale/*/LC_MESSAGES/vmpal.mo`, and Linux guest tools `usr/share/vmpal/tools/linux/vmpal-tools.py`.

## Window & Layout Geometry
- **Main library window**: default `640 × 480 px` (`0x14dd2c` / `0x14dd40`), minimum `420 × 190 px` (`0x14dd08` / `0x14dd0d`), 4 shortcut sections `Ctrl+1`..`Ctrl+4` (`0x14e7a2`) in `vm_pal_window_constructor` (`0x14dcd0`).
- **VM list max clamp width**: `820 px` (`vm_pal_machines_view_constructor`, `0x31a9e0`).
- **VM row layout**: `24 px` icon + `9 px` status dot (`vm_pal_machine_row_construct`, `0x316540`).
- **App Settings dialog**: `820 × 600 px` (`vm_pal_settings_dialog_constructor`, `0x3fc8a0`), 8 panes (`vm_pal_settings_dialog_pane_all` `0x3fc340`, `vm_pal_settings_dialog_pane_title` `0x3fc380`): Virtual Machines, Containers (`Beta`), Locations, Base OS, AI Agents, Remote Control, License & Fleet, About.
- **VM Settings window**: default `780 × 540 px`, minimum `650 × 480 px` (`vm_pal_machine_settings_window_constructor`, `0x3921e0`), 5 panes (`vm_pal_machine_settings_window_pane_all` `0x38eff0`, `vm_pal_machine_settings_window_pane_title` `0x38f030`): General, Hardware, Sharing, Snapshots, AI Agents.
- **New Virtual Machine dialog**: `480 px` width (`vm_pal_new_machine_dialog_constructor`, `0x3c3e30`; OS chooser `vm_pal_new_machine_dialog_show_system`, `0x3c3440`; validation `vm_pal_new_machine_dialog_check`, `0x3c2450`).
- **Hub view**: `vm_pal_hub_view_constructor` (`0x14b7f0`).
- **Remote view**: `vm_pal_remote_view_constructor` (`0x31d490`).

## Title Bar & Visual Tokens (`.gresource.vmpal` at `0x5534e0`, `/com/tableplus/VMPal/style.css`)
- **Header bar**: same background as window (`@window_bg_color`), `8 px` padding around `38 px` capsule groups (`.vmpal-title-group`) with `1 px` border (`alpha(currentColor, 0.12)`), no fill, `28 px` round buttons `4 px` apart, `1 × 16 px` vertical separators (`.vmpal-title-separator`).
- **Status dots**: Remote dot `9 px` (`.vmpal-remote-dot`: icons color off, `#34c759` on); VM row dot `9 px` with `2 px` card-bg border (`#34c759` running, `#ff9500` paused, `#007aff` suspended); Container running dot `7 px` (`#34c759`).
- **Guest OS tints**: Linux `#ff9500` (`.vmpal-guest-linux`), Windows `#007aff` (`.vmpal-guest-windows`), Locations `#5856d6` (`.vmpal-location-icon`).
- **VM window cover overlay**: `rgba(0, 0, 0, 0.8)` with `36 px` light VM name and `15 px` monospace status (`.vmpal-machine-cover`).
- **Settings pane gradient icons**: 9 named tints (indigo, teal, green, blue, purple, gray, cyan, orange, brown) with `6 px` corner radius (`.vmpal-pane-icon`).
- **Hub script colors**: 13 exact colors (red `#ff453a`, orange `#ff9f0a`, yellow `#ffd60a`, green `#30d158`, mint `#63e6e2`, teal `#40c8e0`, cyan `#64d2ff`, blue `#0a84ff`, indigo `#5e5ce6`, purple `#bf5af2`, pink `#ff375f`, brown `#ac8e68`, gray `#8e8e93`) at `0.18` alpha unselected and `0.45` alpha selected.

## Virtualization, Display, & Guest Tools
- **Hypervisor**: QEMU (`qemu-system-x86_64`) + Linux KVM (`/dev/kvm`), `qcow2` disks (`vm_pal_machine_config_hardware` `0x36d990`, `vm_pal_machine_config_save` `0x36db80`, `vm_pal_hardware_memory` `0x378260`).
- **Display bounds**: minimum `640 × 480 px`, maximum `7680 × 4320 px`, width multiple of `8 px`, default scale `2.0` (`vmpal.mo`, `vmpal-tools.py`).
- **Shared folders guest mount**: `/media/VMPal` (`vmpal-tools.py` `SHARED_FOLDERS`).
- **Guest tools vsock ports**: main `51781`, MCP `51782`, privileged `851`, terminal `852`, MCP frame limit `1048576` bytes (`vmpal-tools.py`).
- **Port forwarding**: host ports `1024–65535`, guest ports `1–65535` (`vmpal.mo`).
- **Hub script limits**: max inline VM script size `32000` bytes; clone wait timeout `30` minutes; max `2` concurrent clone runs (`vmpal.mo`).

## AI Agents & MCP Integration
- **MCP invocation**: `<binary> mcp` speaking JSON-RPC 2.0 over stdio (`vm_pal_coding_agent_set_up` `0xef2e0`, `vm_pal_agents_page_constructor` `0x3f4a00`).
- **Auto-detected Coding Agents (`vm_pal_coding_agent_all`, `0xeff60`)**: 13 coding agents (Claude Code, Codex, Antigravity, Cursor, VS Code GitHub Copilot, Grok Build, Cline, OpenCode, Kilo Code, Kiro, GitHub Copilot CLI, Factory Droid, Augment Code).
- **MCP screen/action limits (`vm_pal_agent_server_screen_tool`, `0xe08c0`; `vm_pal_agent_server_machine_tool`, `0xdba10`; `vm_pal_agent_server_screenshot`, `0xda3f0`)**:
  - `vmpal_act` batch size: minimum `1`, maximum `50` actions (`0xe12a7`, `0xe12e8`).
  - Aim text target max length: `200` characters (`0xe2a12`, `0xe3cf0`).
  - Max observe/wait timeout: `300` seconds (`0xe2cef`).
