//! Запись в «Программы и компоненты» (appwiz.cpl) и удаление nova.
//! Запись лежит в HKCU, поэтому права администратора не нужны.
use std::fs;
use std::path::Path;
use std::process::{Command, Stdio};

use crate::sys::{self, mc_dir};

const KEY: &str = r"HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\nova";
const EMPTY_PROFILES: &str = r#"{"profiles":{},"settings":{},"version":3}"#;

/// Экранирование для строки в одинарных кавычках PowerShell.
fn q(s: &str) -> String {
    s.replace('\'', "''")
}

/// Скрипт PowerShell, который создаёт запись об удалении. Двойных кавычек в нём нет,
/// чтобы командная строка не ломалась (кавычки вокруг пути делаются через [char]34).
fn register_script(exe: &Path, dir: &Path, version: &str, size_kb: u64) -> String {
    let key = KEY;
    let e = q(&exe.to_string_lossy());
    let d = q(&dir.to_string_lossy());
    format!(
        "$k='{key}'; New-Item -Path $k -Force | Out-Null; $e='{e}'; $u=[char]34+$e+[char]34; \
         Set-ItemProperty -Path $k -Name DisplayName -Value 'nova'; \
         Set-ItemProperty -Path $k -Name DisplayVersion -Value '{version}'; \
         Set-ItemProperty -Path $k -Name Publisher -Value 'nova'; \
         Set-ItemProperty -Path $k -Name DisplayIcon -Value $e; \
         Set-ItemProperty -Path $k -Name InstallLocation -Value '{d}'; \
         Set-ItemProperty -Path $k -Name UninstallString -Value ($u+' --uninstall'); \
         Set-ItemProperty -Path $k -Name QuietUninstallString -Value ($u+' --uninstall --quiet'); \
         New-ItemProperty -Path $k -Name NoModify -Value 1 -PropertyType DWord -Force | Out-Null; \
         New-ItemProperty -Path $k -Name NoRepair -Value 1 -PropertyType DWord -Force | Out-Null; \
         New-ItemProperty -Path $k -Name EstimatedSize -Value {size_kb} -PropertyType DWord -Force | Out-Null"
    )
}

/// Удаляет запись в реестре, ярлык на рабочем столе и закрывает другие запущенные копии nova
/// (саму игру это не трогает: она работает как java).
fn cleanup_script(own_pid: u32) -> String {
    let key = KEY;
    format!(
        "Get-Process -Name nova -ErrorAction SilentlyContinue | Where-Object {{ $_.Id -ne {own_pid} }} | Stop-Process -Force -ErrorAction SilentlyContinue; \
         Remove-Item -Path '{key}' -Recurse -Force -ErrorAction SilentlyContinue; \
         $d=[Environment]::GetFolderPath('Desktop'); \
         Remove-Item -LiteralPath ($d+'\\nova.lnk') -Force -ErrorAction SilentlyContinue"
    )
}

/// Папку с программой нельзя удалить, пока из неё запущен nova.exe: удаляем уже после выхода.
fn delayed_remove_script(dir: &Path) -> String {
    let d = q(&dir.to_string_lossy());
    format!(
        "for($i=0;$i -lt 15;$i++){{ Start-Sleep -Seconds 1; \
         Remove-Item -LiteralPath '{d}' -Recurse -Force -ErrorAction SilentlyContinue; \
         if(-not (Test-Path -LiteralPath '{d}')){{ break }} }}"
    )
}

fn run_ps(script: &str, detached: bool) -> bool {
    let mut cmd = Command::new("powershell");
    cmd.args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-Command", script])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    if detached {
        sys::detached(&mut cmd);
        cmd.spawn().is_ok()
    } else {
        sys::no_window(&mut cmd);
        cmd.status().map(|s| s.success()).unwrap_or(false)
    }
}

/// Добавляет nova в «Программы и компоненты». Вызывается после копирования в постоянную папку.
pub fn register() -> bool {
    let exe = sys::app_exe();
    let meta = match fs::metadata(&exe) {
        Ok(m) => m,
        Err(_) => return false,
    };
    let ok = run_ps(
        &register_script(&exe, &sys::app_dir(), env!("CARGO_PKG_VERSION"), meta.len() / 1024),
        false,
    );
    sys::log(&format!("запись в «Программы и компоненты»: {}", if ok { "готово" } else { "не удалась" }));
    ok
}

/// Оставляет настройки (версия, загрузчик, ник, память, режим папок), но убирает вход Ely.by
/// и отметки об установке, чтобы после переустановки лаунчер снова предложил ярлык.
fn keep_settings(mc: &Path) {
    let path = mc.join("nova.json");
    let text = fs::read_to_string(&path).or_else(|_| fs::read_to_string(mc.join("rustx.json")));
    let mut v: serde_json::Value = match text.ok().and_then(|t| serde_json::from_str(&t).ok()) {
        Some(v) => v,
        None => return,
    };
    if let Some(o) = v.as_object_mut() {
        for k in ["ely_client", "ely_token", "ely_name", "ely_uuid"] {
            o.insert(k.to_string(), serde_json::Value::String(String::new()));
        }
        if o.get("mode").and_then(|m| m.as_str()) == Some("ely") {
            o.insert("mode".to_string(), serde_json::Value::String("offline".to_string()));
        }
        o.insert("shortcut_ver".to_string(), serde_json::json!(0));
        for k in ["install_asked", "self_install"] {
            o.insert(k.to_string(), serde_json::Value::Bool(false));
        }
    }
    if let Ok(s) = serde_json::to_string_pretty(&v) {
        let _ = fs::write(&path, s);
    }
}

/// Файлы самого лаунчера в .minecraft (настройки, authlib-injector, временные папки, флаги).
/// С keep_settings настройки остаются (без входа Ely.by), чтобы данные игры подхватились после переустановки.
fn remove_launcher_files(mc: &Path, keep: bool) {
    if keep {
        keep_settings(mc);
    } else {
        let _ = fs::remove_file(mc.join("nova.json"));
    }
    for f in ["rustx.json", "authlib-injector.jar", "authlib-injector.part"] {
        let _ = fs::remove_file(mc.join(f));
    }
    let _ = fs::remove_dir_all(mc.join("nova_tmp"));
    if let Ok(rd) = fs::read_dir(mc) {
        for e in rd.flatten() {
            let n = e.file_name().to_string_lossy().to_string();
            if n.starts_with(".nova_incomplete_") || n.starts_with(".rustx_incomplete_") {
                let _ = fs::remove_file(e.path());
            }
        }
    }
}

/// Данные игры: версии, библиотеки, ресурсы, Java и инстансы (миры и моды!).
/// Корень .minecraft убирается, только если после этого он пуст.
fn remove_game_data(mc: &Path) {
    for d in ["versions", "libraries", "assets", "runtime", "instances"] {
        let _ = fs::remove_dir_all(mc.join(d));
    }
    // launcher_profiles.json создаём мы для установщиков Forge; чужой (от другого лаунчера) не трогаем
    let lp = mc.join("launcher_profiles.json");
    if fs::read_to_string(&lp).map(|t| t.trim() == EMPTY_PROFILES).unwrap_or(false) {
        let _ = fs::remove_file(&lp);
    }
    let _ = fs::remove_dir(mc);
}

/// Запуск `nova.exe --uninstall [--quiet]` (кнопка «Удалить» в appwiz.cpl). С --quiet вопросов нет,
/// данные игры остаются.
pub fn run(quiet: bool) {
    let mc = mc_dir();
    if !quiet {
        let ask = sys::message_box(
            "Удаление nova",
            "Удалить nova с этого компьютера?\n\nБудут удалены программа и ярлык. Открытое окно nova закроется.",
            sys::MB_YESNO | sys::MB_ICONQUESTION,
        );
        if ask != sys::IDYES {
            return;
        }
    }
    let data = !quiet
        && sys::message_box(
            "Удаление nova",
            &format!(
                "Удалить заодно и данные игры?\n\n{}\n\nЭто версии, библиотеки, ресурсы, Java и папка instances, где лежат миры и моды всех ваших сборок. Миры удаляются безвозвратно.\n\nЕсли миры нужны, нажмите «Нет»: миры, моды и настройки лаунчера (версия, загрузчик, ник, память) сохранятся и подхватятся после установки nova заново.",
                mc.display()
            ),
            sys::MB_YESNO | sys::MB_ICONWARNING | sys::MB_DEFBUTTON2,
        ) == sys::IDYES;

    run_ps(&cleanup_script(std::process::id()), false);
    remove_launcher_files(&mc, !data);
    if data {
        remove_game_data(&mc);
    }
    let app = sys::app_dir();
    if app.file_name().map(|n| n == "nova").unwrap_or(false) {
        run_ps(&delayed_remove_script(&app), true);
    }
    if !quiet {
        let text = if data {
            "nova и данные игры удалены.".to_string()
        } else {
            format!("nova удалена. Данные игры остались в папке {}", mc.display())
        };
        sys::message_box("Удаление nova", &text, sys::MB_ICONINFO);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn register_script_is_safe_for_the_command_line() {
        let exe = PathBuf::from(r"C:\Users\O'Brien\AppData\Local\nova\nova.exe");
        let s = register_script(&exe, exe.parent().unwrap(), "1.3.0", 5120);
        assert!(s.contains("UninstallString"));
        assert!(s.contains("QuietUninstallString"));
        assert!(s.contains("--uninstall --quiet"));
        assert!(s.contains("O''Brien"), "апостроф должен удваиваться");
        assert!(s.contains("EstimatedSize -Value 5120"));
        assert!(!s.contains('"'), "двойные кавычки ломают командную строку");
    }

    #[test]
    fn cleanup_spares_own_process() {
        let s = cleanup_script(4242);
        assert!(s.contains("$_.Id -ne 4242"));
        assert!(s.contains(r"\nova.lnk"));
        assert!(!s.contains('"'));
    }

    #[test]
    fn game_data_removal_keeps_foreign_files() {
        let mc = std::env::temp_dir().join("nova_test_uninstall");
        let _ = fs::remove_dir_all(&mc);
        for d in ["versions/1.20.1", "libraries/a", "assets/x", "runtime/j", "instances/1.20.1-Fabric/saves", "saves/old_world"] {
            fs::create_dir_all(mc.join(d)).unwrap();
        }
        fs::write(mc.join("nova.json"), "{}").unwrap();
        fs::write(mc.join("rustx.json"), "{}").unwrap();
        fs::write(mc.join(".nova_incomplete_1.20.1_Forge"), "").unwrap();
        fs::write(mc.join("launcher_profiles.json"), EMPTY_PROFILES).unwrap();

        remove_launcher_files(&mc, false);
        assert!(!mc.join("nova.json").exists() && !mc.join("rustx.json").exists());
        assert!(!mc.join(".nova_incomplete_1.20.1_Forge").exists());
        assert!(mc.join("versions").exists(), "данные игры без согласия не трогаем");

        remove_game_data(&mc);
        for d in ["versions", "libraries", "assets", "runtime", "instances"] {
            assert!(!mc.join(d).exists(), "{d}");
        }
        assert!(!mc.join("launcher_profiles.json").exists());
        assert!(mc.join("saves/old_world").exists(), "старые миры из общей папки остаются");
        let _ = fs::remove_dir_all(&mc);
    }

    #[test]
    fn keeping_data_keeps_settings_but_drops_ely_login() {
        let mc = std::env::temp_dir().join("nova_test_uninstall3");
        let _ = fs::remove_dir_all(&mc);
        fs::create_dir_all(&mc).unwrap();
        fs::write(
            mc.join("nova.json"),
            r#"{"mode":"ely","nick":"Steve","ver":"1.20.1","loader":"Fabric","separate":true,"ely_token":"secret","ely_name":"Steve","install_asked":true,"shortcut_ver":5}"#,
        )
        .unwrap();
        remove_launcher_files(&mc, true);
        let v: serde_json::Value = serde_json::from_str(&fs::read_to_string(mc.join("nova.json")).unwrap()).unwrap();
        assert_eq!(v["ver"], "1.20.1");
        assert_eq!(v["loader"], "Fabric");
        assert_eq!(v["nick"], "Steve");
        assert_eq!(v["separate"], true);
        assert_eq!(v["mode"], "offline");
        assert_eq!(v["ely_token"], "");
        assert_eq!(v["install_asked"], false);
        assert_eq!(v["shortcut_ver"], 0);
        let _ = fs::remove_dir_all(&mc);
    }

    #[test]
    fn foreign_launcher_profiles_survive() {
        let mc = std::env::temp_dir().join("nova_test_uninstall2");
        let _ = fs::remove_dir_all(&mc);
        fs::create_dir_all(&mc).unwrap();
        fs::write(mc.join("launcher_profiles.json"), r#"{"profiles":{"mine":{}}}"#).unwrap();
        remove_game_data(&mc);
        assert!(mc.join("launcher_profiles.json").exists());
        let _ = fs::remove_dir_all(&mc);
    }
}
