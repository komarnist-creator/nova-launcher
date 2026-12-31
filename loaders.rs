//! Установка загрузчиков: Fabric, Quilt, Forge, NeoForge, OptiFine.
use anyhow::{anyhow, bail, Result};
use serde_json::{json, Value};
use std::fs;
use std::path::Path;
use std::process::{Command, Output, Stdio};

use crate::engine::{
    download_all, get_json, get_text, load_merged, remote_sha1, version_json_path, versions_dir, Job, Progress,
};
use crate::sys::{self, mc_dir};

// ---------------------------------------------------------------- общее

/// Последние строки вывода упавшего установщика (stderr, а если пусто - stdout).
fn failure_tail(out: &Output) -> String {
    let mut text = String::from_utf8_lossy(&out.stderr).to_string();
    if text.trim().is_empty() {
        text = String::from_utf8_lossy(&out.stdout).to_string();
    }
    let lines: Vec<&str> = text.lines().collect();
    lines[lines.len().saturating_sub(6)..].join("\n")
}

/// Установщики Forge и NeoForge ждут, что в .minecraft уже есть launcher_profiles.json.
fn ensure_profiles() -> Result<()> {
    let profiles = mc_dir().join("launcher_profiles.json");
    if !profiles.exists() {
        fs::write(&profiles, r#"{"profiles":{},"settings":{},"version":3}"#)?;
    }
    Ok(())
}

/// Общая часть Forge и NeoForge: скачать установщик (с проверкой sha1 с maven) и запустить его.
fn run_installer(name: &str, url: String, file: &str, java_cli: &Path, p: &Progress) -> Result<()> {
    let tmp_dir = mc_dir().join("nova_tmp");
    let inst = tmp_dir.join(file);
    p.say(format!("Загрузка установщика {name}..."));
    let sha1 = remote_sha1(&url);
    if sha1.is_none() {
        sys::log(&format!("{name}: контрольная сумма установщика недоступна, проверка пропущена"));
    }
    download_all(vec![Job { url, path: inst.clone(), sha1, size: None }], p)?;
    p.check()?;
    ensure_profiles()?;

    p.say(format!("Установка {name} (может занять пару минут)..."));
    p.set(0, 1);
    let mut cmd = Command::new(java_cli);
    cmd.arg("-jar")
        .arg(&inst)
        .arg("--installClient")
        .arg(mc_dir())
        .current_dir(mc_dir())
        .stdin(Stdio::null());
    sys::no_window(&mut cmd);
    // вывод в файл, а не в pipe: пока ждём и проверяем отмену, буфер не должен переполниться
    let out_path = tmp_dir.join("installer.log");
    let out = fs::File::create(&out_path)?;
    cmd.stderr(Stdio::from(out.try_clone()?)).stdout(Stdio::from(out));
    let mut child = cmd
        .spawn()
        .map_err(|e| anyhow!("Не удалось запустить установщик {}: {}", name, e))?;
    let status = loop {
        if let Some(st) = child.try_wait()? {
            break st;
        }
        if let Err(cancelled) = p.check() {
            let _ = child.kill();
            let _ = child.wait();
            let _ = fs::remove_dir_all(&tmp_dir);
            return Err(cancelled);
        }
        std::thread::sleep(std::time::Duration::from_millis(200));
    };
    let tail = sys::tail_lines(&out_path, 6);
    let _ = fs::remove_dir_all(&tmp_dir);
    if !status.success() {
        sys::log(&format!("{name}: установщик завершился с ошибкой: {tail}"));
        bail!("Установщик {} завершился с ошибкой:\n{}", name, tail);
    }
    Ok(())
}

// ---------------------------------------------------------------- Fabric / Quilt

pub fn meta_install(base: &str, mc: &str, by_flag: bool, name: &str) -> Result<()> {
    let list = get_json(&format!("{base}/{mc}"))?;
    let arr = list
        .as_array()
        .filter(|a| !a.is_empty())
        .ok_or_else(|| anyhow!("Для версии {} нет {}", mc, name))?;
    let pick = arr
        .iter()
        .find(|x| {
            if by_flag {
                x["loader"]["stable"] == true
            } else {
                !x["loader"]["version"].as_str().unwrap_or("-").contains('-')
            }
        })
        .unwrap_or(&arr[0]);
    let lv = pick["loader"]["version"]
        .as_str()
        .ok_or_else(|| anyhow!("Нет версии загрузчика {}", name))?;
    let txt = get_text(&format!("{base}/{mc}/{lv}/profile/json"))?;
    let j: Value = serde_json::from_str(&txt)?;
    let id = j["id"].as_str().ok_or_else(|| anyhow!("Плохой профиль {}", name))?.to_string();
    fs::create_dir_all(versions_dir(&id))?;
    fs::write(version_json_path(&id), txt)?;
    Ok(())
}


// ---------------------------------------------------------------- Forge

pub fn install_forge(mc: &str, java_cli: &Path, p: &Progress) -> Result<()> {
    p.say("Поиск Forge...");
    let promos = get_json("https://files.minecraftforge.net/net/minecraftforge/forge/promotions_slim.json")?;
    let pr = &promos["promos"];
    let fv = pr[format!("{mc}-latest").as_str()]
        .as_str()
        .or_else(|| pr[format!("{mc}-recommended").as_str()].as_str())
        .ok_or_else(|| anyhow!("Для версии {} нет Forge", mc))?
        .to_string();
    let full = format!("{mc}-{fv}");
    let url = format!("https://maven.minecraftforge.net/net/minecraftforge/forge/{full}/forge-{full}-installer.jar");
    run_installer("Forge", url, &format!("forge-{full}-installer.jar"), java_cli, p)
}

// ---------------------------------------------------------------- NeoForge

/// Префикс версии NeoForge для версии Minecraft: 1.21.1 -> "21.1.", 26.1.2 -> "26.1.2."
fn neoforge_prefix(mc: &str) -> Option<String> {
    let parts: Vec<&str> = mc.split('.').collect();
    match parts.as_slice() {
        ["1", minor] => Some(format!("{minor}.0.")),
        ["1", minor, patch] => Some(format!("{minor}.{patch}.")),
        [major, rest @ ..] if major.parse::<u32>().map(|m| m >= 26).unwrap_or(false) => {
            Some(format!("{}.", std::iter::once(*major).chain(rest.iter().copied()).collect::<Vec<_>>().join(".")))
        }
        _ => None,
    }
}


pub fn install_neoforge(mc: &str, java_cli: &Path, p: &Progress) -> Result<()> {
    p.say("Поиск NeoForge...");
    if mc == "1.20.1" {
        bail!("Для 1.20.1 NeoForge не поддерживается, используй Forge");
    }
    let prefix = neoforge_prefix(mc).ok_or_else(|| anyhow!("Для версии {} нет NeoForge", mc))?;
    let list = get_json("https://maven.neoforged.net/api/maven/versions/releases/net/neoforged/neoforge")?;
    let all: Vec<String> = list["versions"]
        .as_array()
        .map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect())
        .unwrap_or_default();
    let matching: Vec<&String> = all.iter().filter(|v| v.starts_with(&prefix)).collect();
    let fv = matching
        .iter()
        .rev()
        .find(|v| !v.contains('-'))
        .or_else(|| matching.last())
        .ok_or_else(|| anyhow!("Для версии {} нет NeoForge", mc))?
        .to_string();
    let url = format!("https://maven.neoforged.net/releases/net/neoforged/neoforge/{fv}/neoforge-{fv}-installer.jar");
    run_installer("NeoForge", url, &format!("neoforge-{fv}-installer.jar"), java_cli, p)
}

// ---------------------------------------------------------------- OptiFine

/// OptiFine: ставится как отдельный профиль (по схеме официального установщика):
/// скачиваем jar, патчим ванильный клиент через optifine.Patcher, пишем JSON версии.
pub fn install_optifine(mc: &str, java_cli: &Path, p: &Progress) -> Result<()> {
    p.say("Поиск OptiFine...");
    let list = get_json("https://bmclapi2.bangbang93.com/optifine/versionList")?;
    // (не пре-релиз, ключ патча, тип, патч)
    let mut cands: Vec<(bool, (char, u32), String, String)> = Vec::new();
    if let Some(arr) = list.as_array() {
        for e in arr {
            if e["mcversion"].as_str() != Some(mc) {
                continue;
            }
            let (ty, patch) = match (e["type"].as_str(), e["patch"].as_str()) {
                (Some(t), Some(pa)) => (t.to_string(), pa.to_string()),
                _ => continue,
            };
            let low = patch.to_lowercase();
            let stable = !(low.contains("pre") || low.contains("beta") || low.contains("alpha"));
            let letter = patch.chars().next().unwrap_or('A').to_ascii_uppercase();
            let num: u32 = patch.chars().skip(1).take_while(|c| c.is_ascii_digit()).collect::<String>().parse().unwrap_or(0);
            cands.push((stable, (letter, num), ty, patch));
        }
    }
    cands.sort_by(|a, b| (a.0, a.1).cmp(&(b.0, b.1)));
    let (_, _, ty, patch) = cands.pop().ok_or_else(|| anyhow!("Для версии {} нет OptiFine", mc))?;
    let ver = format!("{mc}_{ty}_{patch}");
    let id = format!("{mc}-OptiFine_{ty}_{patch}");

    let tmp_dir = mc_dir().join("nova_tmp");
    let inst = tmp_dir.join(format!("OptiFine_{ver}.jar"));
    p.say("Загрузка OptiFine...");
    download_all(
        vec![Job {
            url: format!("https://bmclapi2.bangbang93.com/optifine/{mc}/{ty}/{patch}"),
            path: inst.clone(),
            sha1: None,
            size: None,
        }],
        p,
    )?;
    p.check()?;

    // у зеркала нет контрольных сумм, поэтому хотя бы убеждаемся, что это настоящий установщик OptiFine
    let looks_ok = match fs::File::open(&inst).ok().and_then(|f| zip::ZipArchive::new(f).ok()) {
        Some(mut z) => {
            let r = z.by_name("optifine/Patcher.class").is_ok();
            r
        }
        None => false,
    };
    if !looks_ok {
        let _ = fs::remove_dir_all(&tmp_dir);
        bail!("Скачанный файл не похож на установщик OptiFine. Попробуй позже.");
    }

    let libs = mc_dir().join("libraries");
    let out_jar = libs.join("optifine").join("OptiFine").join(&ver).join(format!("OptiFine-{ver}.jar"));
    fs::create_dir_all(out_jar.parent().unwrap())?;
    let vanilla_jar = versions_dir(mc).join(format!("{mc}.jar"));

    p.say("Установка OptiFine...");
    p.set(0, 1);
    let mut cmd = Command::new(java_cli);
    cmd.arg("-cp")
        .arg(&inst)
        .arg("optifine.Patcher")
        .arg(&vanilla_jar)
        .arg(&inst)
        .arg(&out_jar)
        .current_dir(mc_dir())
        .stdin(Stdio::null());
    sys::no_window(&mut cmd);
    let out = cmd.output().map_err(|e| anyhow!("Не удалось запустить установщик OptiFine: {}", e))?;
    if !out.status.success() || !out_jar.exists() {
        let _ = fs::remove_dir_all(&tmp_dir);
        let tail = failure_tail(&out);
        bail!("Установщик OptiFine завершился с ошибкой:\n{}", tail);
    }

    // launchwrapper-of лежит внутри jar OptiFine (новые версии); у старых берём обычный launchwrapper 1.12
    let mut lw_ver: Option<String> = None;
    {
        let f = fs::File::open(&inst)?;
        let mut z = zip::ZipArchive::new(f)?;
        for i in 0..z.len() {
            let mut e = z.by_index(i)?;
            let name = e.name().to_string();
            if let Some(v) = name.strip_prefix("launchwrapper-of-").and_then(|r| r.strip_suffix(".jar")) {
                let dir = libs.join("optifine").join("launchwrapper-of").join(v);
                fs::create_dir_all(&dir)?;
                let mut o = fs::File::create(dir.join(format!("launchwrapper-of-{v}.jar")))?;
                std::io::copy(&mut e, &mut o)?;
                lw_ver = Some(v.to_string());
                break;
            }
        }
    }
    let _ = fs::remove_dir_all(&tmp_dir);

    let lw_lib = match &lw_ver {
        Some(v) => json!({"name": format!("optifine:launchwrapper-of:{v}")}),
        None => json!({"name": "net.minecraft:launchwrapper:1.12"}),
    };
    let vanilla = load_merged(mc)?;
    let mut j = json!({
        "id": id,
        "inheritsFrom": mc,
        "type": "release",
        "mainClass": "net.minecraft.launchwrapper.Launch",
        "libraries": [ {"name": format!("optifine:OptiFine:{ver}")}, lw_lib ],
    });
    if let Some(ma) = vanilla["minecraftArguments"].as_str() {
        j["minecraftArguments"] = json!(format!("{ma} --tweakClass optifine.OptiFineTweaker"));
    } else {
        j["arguments"] = json!({"game": ["--tweakClass", "optifine.OptiFineTweaker"]});
    }
    fs::create_dir_all(versions_dir(&id))?;
    fs::write(version_json_path(&id), serde_json::to_string_pretty(&j)?)?;
    Ok(())
}


#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn neoforge_prefixes() {
        assert_eq!(neoforge_prefix("1.21.1").as_deref(), Some("21.1."));
        assert_eq!(neoforge_prefix("1.21").as_deref(), Some("21.0."));
        assert_eq!(neoforge_prefix("26.1.2").as_deref(), Some("26.1.2."));
        assert_eq!(neoforge_prefix("abc"), None);
    }
}
