//! Installs the `wx` command into the user PATH from the desktop Settings page.
use anyhow::{bail, Context, Result};
use std::path::PathBuf;
use tauri::State;

use crate::{hub, Desktop};

#[tauri::command]
pub fn desktop_install_cli(state: State<'_, Desktop>) -> Result<String, String> {
    install_cli(&state.binaries).map_err(|error| error.to_string())
}
fn install_cli(binaries: &std::path::Path) -> Result<String> {
    let source = hub::executable(binaries, "wx")?;
    #[cfg(unix)]
    {
        let directory =
            PathBuf::from(std::env::var_os("HOME").context("Home folder is unavailable")?)
                .join(".local/bin");
        std::fs::create_dir_all(&directory)?;
        let destination = directory.join("wx");
        if let Ok(existing) = std::fs::symlink_metadata(&destination) {
            if !existing.file_type().is_symlink() || std::fs::read_link(&destination)? != source {
                bail!(
                    "Another wx command is already installed in ~/.local/bin; it was not replaced"
                );
            }
        } else {
            std::os::unix::fs::symlink(source, &destination)?;
        }
        Ok("Installed in ~/.local/bin. Add that folder to your shell PATH if needed, then open a new terminal.".into())
    }
    #[cfg(windows)]
    {
        use winreg::{enums::HKEY_CURRENT_USER, RegKey};
        let directory = PathBuf::from(
            std::env::var_os("LOCALAPPDATA").context("Local application folder is unavailable")?,
        )
        .join("AgentWechat/bin");
        std::fs::create_dir_all(&directory)?;
        std::fs::copy(source, directory.join("wx.exe"))?;
        let (environment, _) = RegKey::predef(HKEY_CURRENT_USER).create_subkey("Environment")?;
        let current: String = environment.get_value("Path").unwrap_or_default();
        let selected = directory.to_string_lossy();
        if !current
            .split(';')
            .any(|item| item.eq_ignore_ascii_case(&selected))
        {
            let value = if current.is_empty() {
                selected.to_string()
            } else {
                format!("{current};{selected}")
            };
            let bytes: Vec<u8> = value
                .encode_utf16()
                .chain(Some(0))
                .flat_map(u16::to_le_bytes)
                .collect();
            environment.set_raw_value(
                "Path",
                &winreg::RegValue {
                    bytes,
                    vtype: winreg::enums::RegType::REG_EXPAND_SZ,
                },
            )?;
        }
        let environment_name: Vec<u16> = "Environment".encode_utf16().chain(Some(0)).collect();
        // Notify Explorer so newly launched terminals inherit the updated user PATH.
        // The UTF-16 string stays alive throughout the synchronous, timed call.
        unsafe {
            windows_sys::Win32::UI::WindowsAndMessaging::SendMessageTimeoutW(
                windows_sys::Win32::UI::WindowsAndMessaging::HWND_BROADCAST,
                windows_sys::Win32::UI::WindowsAndMessaging::WM_SETTINGCHANGE,
                0,
                environment_name.as_ptr() as isize,
                windows_sys::Win32::UI::WindowsAndMessaging::SMTO_ABORTIFHUNG,
                1000,
                std::ptr::null_mut(),
            );
        }
        Ok("Installed for this Windows user. Restart your terminal to use wx.".into())
    }
}
