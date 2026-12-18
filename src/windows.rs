//! Win32-specific terminal and network integration. No localized shell output.
use std::ptr;
use windows_sys::Win32::{
    Foundation::HANDLE,
    NetworkManagement::{IpHelper::*, Ndis::IfOperStatusUp},
    System::Console::*,
    UI::{Shell::ShellExecuteW, WindowsAndMessaging::SW_SHOWNORMAL},
};

pub struct ConsoleMode(HANDLE, u32);

impl ConsoleMode {
    // Crossterm enables line/echo/processed input on exit. Restore the
    // caller's exact flags after that, including a shell's custom input mode.
    pub fn interactive_input() -> Option<Self> {
        // SAFETY: the standard handle is borrowed for the life of the terminal.
        unsafe {
            let input = GetStdHandle(STD_INPUT_HANDLE);
            let mut old = 0;
            if GetConsoleMode(input, &mut old) == 0 {
                return None;
            }
            let mode = (old | ENABLE_EXTENDED_FLAGS | ENABLE_WINDOW_INPUT)
                & !(ENABLE_QUICK_EDIT_MODE | ENABLE_VIRTUAL_TERMINAL_INPUT);
            if SetConsoleMode(input, mode) == 0 {
                return None;
            }
            Some(Self(input, old))
        }
    }

    pub fn enable() -> Option<Self> {
        // SAFETY: GetStdHandle returns a borrowed console handle. Redirected
        // streams fail GetConsoleMode and are deliberately left alone.
        unsafe {
            let out = GetStdHandle(STD_OUTPUT_HANDLE);
            let mut old = 0;
            if GetConsoleMode(out, &mut old) == 0 {
                return None;
            }
            let vt = old | ENABLE_PROCESSED_OUTPUT | ENABLE_VIRTUAL_TERMINAL_PROCESSING;
            if vt == old || SetConsoleMode(out, vt) == 0 {
                return None;
            }
            Some(Self(out, old))
        }
    }
}

impl Drop for ConsoleMode {
    fn drop(&mut self) {
        // SAFETY: restore the mode of the same borrowed output handle.
        unsafe {
            SetConsoleMode(self.0, self.1);
        }
    }
}

fn name(buf: &[u16]) -> String {
    let end = buf.iter().position(|&unit| unit == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..end])
        .chars()
        .filter(|c| !c.is_control())
        .collect()
}

struct Adapter {
    index: u32,
    alias: String,
    kind: u32,
    hardware: bool,
    tunnel: bool,
}

fn is_tunnel(kind: u32, label: &str) -> bool {
    let label = label.to_ascii_lowercase();
    matches!(kind, IF_TYPE_TUNNEL | IF_TYPE_PPP)
        || [
            "wireguard",
            "wintun",
            "tap-windows",
            "openvpn",
            "tailscale",
            "zerotier",
            "anyconnect",
            "vpn",
            "clash",
            "sing-box",
            "cloudflare warp",
        ]
        .iter()
        .any(|part| label.contains(part))
}

fn select_profile(list: &[Adapter], route: u32) -> Option<(String, String, String)> {
    let active = list.iter().find(|a| a.index == route);
    let vpn = active
        .filter(|a| a.tunnel)
        .or_else(|| list.iter().find(|a| a.tunnel))
        .map(|a| a.alias.clone())
        .unwrap_or_default();
    let physical = active
        .filter(|a| !a.tunnel)
        .or_else(|| list.iter().find(|a| !a.tunnel && a.hardware));
    if let Some(a) = physical {
        let media = match a.kind {
            IF_TYPE_IEEE80211 => "Wi-Fi",
            IF_TYPE_ETHERNET_CSMACD => "Ethernet",
            IF_TYPE_WWANPP | IF_TYPE_WWANPP2 => "Cellular",
            _ => "Network",
        };
        Some((format!("{media} ({})", a.alias), media.into(), vpn))
    } else if !vpn.is_empty() {
        Some(("Tunnel Route".into(), "Tunnel".into(), vpn))
    } else {
        None
    }
}

struct Table(*mut MIB_IF_TABLE2);
impl Drop for Table {
    fn drop(&mut self) {
        // SAFETY: Table is constructed once for each successful GetIfTable2 call.
        unsafe {
            FreeMibTable(self.0.cast());
        }
    }
}

pub fn network_profile() -> Option<(String, String, String)> {
    let mut best = 0;
    let mut raw = ptr::null_mut();
    // SAFETY: both pointers are writable. The destination matches the UDP
    // route used in engine.rs; no packet is sent by this route lookup.
    unsafe {
        GetBestInterface(u32::from_ne_bytes([1, 1, 1, 1]), &mut best);
        if GetIfTable2(&mut raw) != 0 || raw.is_null() {
            return None;
        }
    }
    let table = Table(raw);
    // SAFETY: Table is a Win32 variable-length array with NumEntries rows.
    // Use the declared field for alignment and keep its owner alive throughout.
    let rows = unsafe {
        std::slice::from_raw_parts(
            ptr::addr_of!((*table.0).Table).cast::<MIB_IF_ROW2>(),
            (*table.0).NumEntries as usize,
        )
    };
    let adapters: Vec<_> = rows
        .iter()
        .filter(|r| r.OperStatus == IfOperStatusUp && r.Type != IF_TYPE_SOFTWARE_LOOPBACK)
        .map(|r| {
            let alias = name(&r.Alias);
            let description = name(&r.Description);
            let hardware = r.InterfaceAndOperStatusFlags._bitfield & 1 != 0;
            Adapter {
                index: r.InterfaceIndex,
                tunnel: is_tunnel(r.Type, &description) || (!hardware && is_tunnel(r.Type, &alias)),
                alias: if alias.is_empty() { description } else { alias },
                kind: r.Type,
                hardware,
            }
        })
        .collect();
    select_profile(&adapters, best)
}

pub fn open_release(url: &str) -> bool {
    if !url.starts_with(&format!("{}/", crate::update::RELEASES_URL))
        || url
            .chars()
            .any(|c| c.is_control() || c.is_whitespace() || c == '"')
    {
        return false;
    }
    let wide: Vec<u16> = url.encode_utf16().chain([0]).collect();
    // SAFETY: NUL-terminated UTF-16 lives through ShellExecuteW, no shell command.
    unsafe {
        ShellExecuteW(
            ptr::null_mut(),
            ptr::null(),
            wide.as_ptr(),
            ptr::null(),
            ptr::null(),
            SW_SHOWNORMAL,
        ) as isize
            > 32
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn tunnel_preserves_physical_alias() {
        let adapters = [
            Adapter {
                index: 2,
                alias: "无线网络".into(),
                kind: IF_TYPE_IEEE80211,
                hardware: true,
                tunnel: false,
            },
            Adapter {
                index: 7,
                alias: "测试隧道".into(),
                kind: IF_TYPE_TUNNEL,
                hardware: false,
                tunnel: true,
            },
        ];
        assert_eq!(
            select_profile(&adapters, 7),
            Some(("Wi-Fi (无线网络)".into(), "Wi-Fi".into(), "测试隧道".into()))
        );
        assert!(is_tunnel(6, "WireGuard Tunnel"));
        assert!(!is_tunnel(6, "Intel Ethernet"));
        assert_eq!(select_profile(&[], 0), None);
        assert!(!open_release("file:///test"));
    }
}
