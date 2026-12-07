use std::ffi::OsString;
use std::fs;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};

use tauri::WebviewWindow;
use windows::Win32::Foundation::{ERROR_CANCELLED, HWND};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, CoTaskMemFree};
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::Win32::UI::Shell::{
    FOS_FORCEFILESYSTEM, FOS_PATHMUSTEXIST, FOS_PICKFOLDERS, FileOpenDialog, IFileOpenDialog,
    IShellItem, SHCreateItemFromParsingName, SIGDN_FILESYSPATH, ShellExecuteW,
};
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
use windows::core::{PCWSTR, w};

pub fn create_folder(folder: &Path) -> Result<(), String> {
    if !folder.is_absolute() {
        return Err("Scegli una cartella di destinazione.".into());
    }
    fs::create_dir_all(folder)
        .map_err(|error| format!("Impossibile creare la cartella di destinazione. {error}"))
}

pub fn open_folder(folder: &Path) -> Result<(), String> {
    create_folder(folder)?;
    let path: Vec<u16> = folder.as_os_str().encode_wide().chain([0]).collect();
    // ShellExecute receives the path as a separate value, including spaces and punctuation.
    let launched = unsafe {
        ShellExecuteW(
            None,
            w!("open"),
            PCWSTR(path.as_ptr()),
            None,
            None,
            SW_SHOWNORMAL,
        )
    };
    if launched.0 as isize <= 32 {
        return Err("Impossibile aprire la cartella in Esplora file.".into());
    }
    Ok(())
}

pub fn choose_folder(window: WebviewWindow, folder: &Path) -> Result<Option<PathBuf>, String> {
    let owner = window.hwnd().map_err(|error| error.to_string())?;
    // This command runs on Tauri's Windows UI thread, which already owns a COM apartment.
    unsafe { show_folder_dialog(HWND(owner.0), folder) }
        .map_err(|error| format!("Impossibile scegliere la cartella. {error}"))
}

unsafe fn show_folder_dialog(owner: HWND, folder: &Path) -> windows::core::Result<Option<PathBuf>> {
    unsafe {
        let dialog: IFileOpenDialog =
            CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)?;
        dialog.SetOptions(
            dialog.GetOptions()? | FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM | FOS_PATHMUSTEXIST,
        )?;
        dialog.SetTitle(w!("Cartella delle registrazioni"))?;

        if let Some(initial) = folder
            .ancestors()
            .find(|path| path.is_absolute() && path.is_dir())
        {
            let wide: Vec<u16> = initial.as_os_str().encode_wide().chain([0]).collect();
            if let Ok(item) =
                SHCreateItemFromParsingName::<_, _, IShellItem>(PCWSTR(wide.as_ptr()), None)
            {
                let _ = dialog.SetFolder(&item);
            }
        }

        if let Err(error) = dialog.Show(Some(owner)) {
            return if error.code() == ERROR_CANCELLED.to_hresult() {
                Ok(None)
            } else {
                Err(error)
            };
        }
        let result = dialog.GetResult()?.GetDisplayName(SIGDN_FILESYSPATH)?;
        let path = PathBuf::from(OsString::from_wide(result.as_wide()));
        CoTaskMemFree(Some(result.0.cast()));
        Ok(Some(path))
    }
}

pub fn recording_stem(folder: &Path, suffixes: &[&str], extension: &str) -> String {
    let now = unsafe { GetLocalTime() };
    let stem = format!(
        "Audio PC {:04}-{:02}-{:02} {:02}-{:02}-{:02}.{:03}",
        now.wYear, now.wMonth, now.wDay, now.wHour, now.wMinute, now.wSecond, now.wMilliseconds,
    );
    let mut candidate = stem.clone();
    let mut index = 1u32;
    while suffixes.iter().any(|suffix| {
        folder
            .join(format!("{candidate}{suffix}.{extension}"))
            .exists()
    }) {
        candidate = format!("{stem} ({index})");
        index += 1;
    }
    candidate
}
