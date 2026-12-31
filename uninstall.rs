//! Уборка служебных файлов при удалении. Саму программу, ярлыки и запись
//! в «Программы и компоненты» удаляет установщик (installer.iss).
use std::fs;
use std::path::Path;

use crate::sys::mc_dir;

pub fn cleanup() {
    remove_launcher_files(&mc_dir());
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

/// Убирает только служебные файлы лаунчера в .minecraft. Данные игры не трогаются никогда,
/// настройки остаются (без входа Ely.by).
fn remove_launcher_files(mc: &Path) {
    keep_settings(mc);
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uninstall_never_touches_game_data() {
        let mc = std::env::temp_dir().join("nova_test_uninstall");
        let _ = fs::remove_dir_all(&mc);
        let dirs = ["versions", "libraries", "assets", "runtime", "instances", "saves"];
        for d in dirs {
            fs::create_dir_all(mc.join(d)).unwrap();
        }
        remove_launcher_files(&mc);
        for d in dirs {
            assert!(mc.join(d).exists(), "{d}");
        }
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
        remove_launcher_files(&mc);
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
}
