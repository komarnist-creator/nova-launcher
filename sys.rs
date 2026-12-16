//! Системные мелочи: пути, оперативная память, ярлык, самоустановка.
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;

pub const OS_NAME: &str = if cfg!(windows) {
    "windows"
} else if cfg!(target_os = "macos") {
    "osx"
} else {
    "linux"
};

pub const OS_ARCH: &str = if cfg!(target_pointer_width = "64") { "x86_64" } else { "x86" };

pub const RUNTIME_PLATFORM: &str = if cfg!(windows) {
    if cfg!(target_pointer_width = "64") { "windows-x64" } else { "windows-x86" }
} else if cfg!(target_os = "macos") {
    "mac-os"
} else {
    "linux"
};

pub const NO_WINDOW: u32 = 0x0800_0000; // CREATE_NO_WINDOW

pub fn mc_dir() -> PathBuf {
    let base = std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(PathBuf::from))
        .unwrap_or_else(|| PathBuf::from("."));
    base.join(".minecraft")
}

pub fn app_dir() -> PathBuf {
    let base = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(PathBuf::from))
        .unwrap_or_else(|| PathBuf::from("."));
    base.join("nova")
}

pub fn app_exe() -> PathBuf {
    app_dir().join("nova.exe")
}

/// (всего МБ, свободно МБ). На Windows вызывает GlobalMemoryStatusEx напрямую.
#[cfg(windows)]
pub fn ram_info() -> Option<(u64, u64)> {
    #[repr(C)]
    struct MemStatusEx {
        length: u32,
        load: u32,
        total_phys: u64,
        avail_phys: u64,
        total_page: u64,
        avail_page: u64,
        total_virt: u64,
        avail_virt: u64,
        avail_ext: u64,
    }
    #[link(name = "kernel32")]
    extern "system" {
        fn GlobalMemoryStatusEx(buf: *mut MemStatusEx) -> i32;
    }
    let mut m = MemStatusEx {
        length: std::mem::size_of::<MemStatusEx>() as u32,
        load: 0,
        total_phys: 0,
        avail_phys: 0,
        total_page: 0,
        avail_page: 0,
        total_virt: 0,
        avail_virt: 0,
        avail_ext: 0,
    };
    if unsafe { GlobalMemoryStatusEx(&mut m) } == 0 {
        return None;
    }
    Some((m.total_phys / 1_048_576, m.avail_phys / 1_048_576))
}

#[cfg(not(windows))]
pub fn ram_info() -> Option<(u64, u64)> {
    let s = std::fs::read_to_string("/proc/meminfo").ok()?;
    let grab = |key: &str| -> Option<u64> {
        s.lines()
            .find(|l| l.starts_with(key))
            .and_then(|l| l.split_whitespace().nth(1))
            .and_then(|n| n.parse::<u64>().ok())
            .map(|kb| kb / 1024)
    };
    Some((grab("MemTotal:")?, grab("MemAvailable:")?))
}

fn same_path(a: &Path, b: &Path) -> bool {
    a.to_string_lossy().to_lowercase() == b.to_string_lossy().to_lowercase()
}

/// Копирует exe в постоянную папку, чтобы скачанный файл можно было удалить.
#[cfg(windows)]
pub fn install_self() -> bool {
    let run = || -> std::io::Result<bool> {
        let cur = std::env::current_exe()?;
        let dst = app_exe();
        std::fs::create_dir_all(app_dir())?;
        if same_path(&cur, &dst) {
            return Ok(false);
        }
        std::fs::copy(&cur, &dst)?;
        Ok(true)
    };
    run().unwrap_or(false)
}

#[cfg(not(windows))]
pub fn install_self() -> bool {
    let _ = same_path;
    false
}

/// Ярлык nova на рабочем столе (только Windows).
#[cfg(windows)]
pub fn create_shortcut() -> bool {
    use std::os::windows::process::CommandExt;
    use std::process::Stdio;
    let target = if app_exe().exists() {
        app_exe()
    } else {
        match std::env::current_exe() {
            Ok(p) => p,
            Err(_) => return false,
        }
    };
    let t = target.to_string_lossy().replace('\'', "''");
    let wd = target
        .parent()
        .map(|p| p.to_string_lossy().replace('\'', "''"))
        .unwrap_or_default();
    let ps = format!(
        "$d=[Environment]::GetFolderPath('Desktop');$s=(New-Object -ComObject WScript.Shell).CreateShortcut($d+'\\nova.lnk');$s.TargetPath='{t}';$s.WorkingDirectory='{wd}';$s.IconLocation='{t},0';$s.Save()"
    );
    Command::new("powershell")
        .args(["-NoProfile", "-Command", &ps])
        .creation_flags(NO_WINDOW)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

#[cfg(not(windows))]
pub fn create_shortcut() -> bool {
    false
}

/// Окно "Открыть файл" для выбора картинки фона. Возвращает путь или None.
#[cfg(windows)]
pub fn pick_image() -> Option<String> {
    use std::os::windows::process::CommandExt;
    use std::process::Stdio;
    let script = "[Console]::OutputEncoding=[System.Text.Encoding]::UTF8;\
Add-Type -AssemblyName System.Windows.Forms;\
$o=New-Object System.Windows.Forms.Form;$o.TopMost=$true;$o.ShowInTaskbar=$false;$o.Opacity=0;$o.StartPosition='CenterScreen';$o.Show();\
$f=New-Object System.Windows.Forms.OpenFileDialog;$f.Title='Выберите картинку для фона';\
$f.Filter='Картинки (png, jpg)|*.png;*.jpg;*.jpeg|Все файлы|*.*';\
if($f.ShowDialog($o) -eq 'OK'){Write-Output $f.FileName};$o.Close()";
    let out = Command::new("powershell")
        .args(["-NoProfile", "-STA", "-ExecutionPolicy", "Bypass", "-Command", script])
        .creation_flags(NO_WINDOW)
        .stdin(Stdio::null())
        .output()
        .ok()?;
    let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if s.is_empty() {
        None
    } else {
        Some(s)
    }
}

#[cfg(not(windows))]
pub fn pick_image() -> Option<String> {
    None
}

pub fn open_dir(p: &Path) {
    let _ = std::fs::create_dir_all(p);
    #[cfg(windows)]
    {
        let _ = Command::new("explorer").arg(p).spawn();
    }
    #[cfg(not(windows))]
    {
        let _ = Command::new("xdg-open").arg(p).spawn();
    }
}

// ---------------------------------------------------------------- лог и аварии

pub fn log_path() -> PathBuf {
    app_dir().join("nova.log")
}

/// Дописывает строку в nova.log (папка nova в LOCALAPPDATA). Ошибки записи игнорируются.
pub fn log(msg: &str) {
    let _ = std::fs::create_dir_all(app_dir());
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(log_path()) {
        let secs = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let _ = writeln!(f, "[{secs}] {msg}");
    }
}

/// Лог не растёт бесконечно: больше полумегабайта - начинаем заново.
pub fn trim_log() {
    if let Ok(m) = std::fs::metadata(log_path()) {
        if m.len() > 512 * 1024 {
            let _ = std::fs::remove_file(log_path());
        }
    }
}

pub const MB_YESNO: u32 = 0x04;
pub const MB_ICONERROR: u32 = 0x10;
pub const MB_ICONQUESTION: u32 = 0x20;
pub const MB_ICONWARNING: u32 = 0x30;
pub const MB_ICONINFO: u32 = 0x40;
pub const MB_DEFBUTTON2: u32 = 0x100;
pub const IDYES: i32 = 6;

/// Окно сообщения Windows. Возвращает код нажатой кнопки (IDYES = 6).
#[cfg(windows)]
pub fn message_box(title: &str, text: &str, kind: u32) -> i32 {
    #[link(name = "user32")]
    extern "system" {
        fn MessageBoxW(h: *mut std::ffi::c_void, text: *const u16, caption: *const u16, kind: u32) -> i32;
    }
    let wide = |s: &str| -> Vec<u16> { s.encode_utf16().chain(std::iter::once(0)).collect() };
    let (t, c) = (wide(text), wide(title));
    unsafe { MessageBoxW(std::ptr::null_mut(), t.as_ptr(), c.as_ptr(), kind) }
}

#[cfg(not(windows))]
pub fn message_box(_title: &str, _text: &str, _kind: u32) -> i32 {
    IDYES
}

/// В релизе стоит panic = "abort", а окно без консоли: без этого хука лаунчер просто пропадал бы.
/// Теперь причина пишется в nova.log и показывается окном.
pub fn install_panic_hook() {
    std::panic::set_hook(Box::new(|info| {
        let msg = format!("PANIC: {info}");
        log(&msg);
        message_box(
            "nova - критическая ошибка",
            &format!("nova аварийно завершилась.\n\nПодробности записаны в файл:\n{}", log_path().display()),
            MB_ICONERROR,
        );
    }));
}

/// Запускать процесс без чёрного окна консоли (Windows).
#[cfg(windows)]
pub fn no_window(cmd: &mut Command) {
    use std::os::windows::process::CommandExt;
    cmd.creation_flags(NO_WINDOW);
}

#[cfg(not(windows))]
pub fn no_window(_cmd: &mut Command) {}

/// Запущены ли мы уже из постоянной папки (тогда копировать себя не нужно).
pub fn running_from_app_dir() -> bool {
    std::env::current_exe().map(|p| same_path(&p, &app_exe())).unwrap_or(false)
}

/// Последние n строк текстового файла (для сообщений об ошибках).
pub fn tail_lines(path: &Path, n: usize) -> String {
    let text = std::fs::read(path)
        .map(|b| String::from_utf8_lossy(&b).to_string())
        .unwrap_or_default();
    let lines: Vec<&str> = text.lines().collect();
    lines[lines.len().saturating_sub(n)..].join("\n")
}

/// Запустить процесс так, чтобы он пережил выход лаунчера (скрытое окно, своя группа процессов).
#[cfg(windows)]
pub fn detached(cmd: &mut Command) {
    use std::os::windows::process::CommandExt;
    cmd.creation_flags(NO_WINDOW | 0x0000_0200); // CREATE_NO_WINDOW | CREATE_NEW_PROCESS_GROUP
}

#[cfg(not(windows))]
pub fn detached(_cmd: &mut Command) {}
