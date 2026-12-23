//! Removing Rewind from the PC: the "Delete everything" button in Settings, and the
//! cleanup the Windows uninstaller runs (`Rewind.exe --cleanup`).

use anyhow::{Context, Result};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};

use crate::util;
use crate::App;

/// Files a Rewind download puts next to Rewind.exe. Only these are deleted from that
/// folder, so nothing else the user keeps there is touched.
const PROGRAM_FILES: [&str; 6] = ["Rewind.exe", "ffmpeg.exe", "README.txt", "LICENSE.txt", "FFmpeg-LICENSE.txt", "FFmpeg-SOURCE.txt"];

/// Forget everything Rewind left outside its folders: autostart, upload sign-ins, and the
/// file that makes Counter-Strike 2 talk to it.
fn forget_pc_settings() {
    util::set_autostart(false);
    crate::auto::forget_cs2();
    crate::youtube::sign_out(); // also cancels the permission at Google
    for site in ["Medal", "Streamable", "YouTubeClient"] {
        util::cred_delete(&util::cred_target(site));
    }
}

/// `Rewind.exe --cleanup`, run by the uninstaller before it removes the program files:
/// close a running Rewind, then remove autostart, sign-ins and Rewind's data folder.
pub fn cleanup_cli() {
    util::quit_running();
    forget_pc_settings();
    let data = util::data_dir();
    for _ in 0..20 {
        if !data.exists() || std::fs::remove_dir_all(&data).is_ok() {
            break;
        }
        // The window's WebView can take a moment to let go of its files.
        std::thread::sleep(std::time::Duration::from_millis(500));
    }
}

/// The "Delete everything" button. Clips go to the Recycle Bin when asked for; the
/// program and its data are removed by a small script that runs once Rewind has quit.
pub fn delete_everything(app: &App, clips: bool) -> Result<()> {
    if clips {
        let list = app.lib.list();
        let names: Vec<String> =
            list["clips"].as_array().map(|a| a.iter().filter_map(|c| c["name"].as_str().map(String::from)).collect()).unwrap_or_default();
        app.lib.delete(&names).context("couldn't move the clips to the Recycle Bin")?;
        for dir in [app.lib.ready.clone(), crate::archive::root(&app.lib)] {
            if dir.exists() && !util::recycle(&[dir.clone()]) {
                anyhow::bail!("couldn't move {} to the Recycle Bin", dir.display());
            }
        }
        // Remove the clips folder too if Rewind's files were all that was in it.
        let _ = std::fs::remove_dir(&app.lib.clips);
    }
    forget_pc_settings();

    let exe = std::env::current_exe().context("can't find Rewind.exe")?;
    let dir = exe.parent().map(Path::to_path_buf).unwrap_or_default();
    let script = std::env::temp_dir().join(format!("{}-remove-{}.cmd", util::app_id(), std::process::id()));
    std::fs::write(&script, removal_script(std::process::id(), &dir, &util::data_dir())).context("couldn't write the removal script")?;
    std::process::Command::new("cmd.exe")
        .arg("/c")
        .arg(&script)
        // A hidden console: without one, tasklist/find in the script hang.
        .creation_flags(util::CREATE_NO_WINDOW)
        .spawn()
        .context("couldn't start the removal script")?;
    Ok(())
}

/// A batch file that waits for Rewind (this process) to exit, then removes the program
/// (with its uninstaller if it was installed) and Rewind's data folder, then itself.
fn removal_script(pid: u32, dir: &Path, data: &Path) -> String {
    let q = |p: &Path| format!("\"{}\"", p.to_string_lossy());
    let mut s = String::from("@echo off\r\nchcp 65001 >nul\r\n");
    s += &format!(":wait\r\ntasklist /FI \"PID eq {pid}\" /NH | find \"{pid}\" >nul && (ping -n 2 127.0.0.1 >nul & goto wait)\r\n");
    s += "ping -n 3 127.0.0.1 >nul\r\n";
    let uninstaller = dir.join("unins000.exe");
    if uninstaller.exists() {
        // Installed with the setup: its uninstaller removes the files, shortcuts and
        // the entry in Windows' installed-apps list.
        s += &format!("{} /VERYSILENT /SUPPRESSMSGBOXES /NORESTART\r\n", q(&uninstaller));
    } else {
        for f in PROGRAM_FILES {
            s += &format!("del /f /q {} 2>nul\r\n", q(&dir.join(f)));
        }
        s += &format!("rmdir {} 2>nul\r\n", q(dir));
    }
    let data: PathBuf = data.to_path_buf();
    s += &format!(
        "for /l %%i in (1,1,20) do if exist {d} (rmdir /s /q {d} 2>nul & ping -n 2 127.0.0.1 >nul)\r\n",
        d = q(&data)
    );
    s += "(goto) 2>nul & del \"%~f0\"\r\n";
    s
}
