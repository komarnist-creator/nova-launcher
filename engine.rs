//! Ядро лаунчера: конфиг, загрузки, установка версий и загрузчиков, запуск игры.
use anyhow::{anyhow, bail, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha1::{Digest, Sha1};
use sha2::Sha256;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use crate::loaders;
use crate::sys::{self, mc_dir};

pub const ELY_AUTH: &str = "https://authserver.ely.by";
pub const ELY_API: &str = "https://authserver.ely.by/api/authlib-injector";
const MANIFEST_URL: &str = "https://launchermeta.mojang.com/mc/game/version_manifest_v2.json";
const RUNTIME_URL: &str =
    "https://launchermeta.mojang.com/v1/products/java-runtime/2ec0cc96c44e5a76b9c8b7c39df7210883d12871/all.json";

// ---------------------------------------------------------------- конфиг

#[derive(Serialize, Deserialize, Clone)]
#[serde(default)]
pub struct Config {
    pub mode: String,
    pub nick: String,
    pub ver: String,
    pub loader: String,
    pub ram: Option<u32>,
    pub close_after: bool,
    pub jvm_extra: String,
    pub win_size: String,
    pub ely_client: String,
    pub ely_token: String,
    pub ely_name: String,
    pub ely_uuid: String,
    pub shortcut_ver: u32,
    pub bg_mode: String,
    pub bg_path: String,
    /// спрашивали ли разрешение скопировать nova в постоянную папку и сделать ярлык
    pub install_asked: bool,
    pub self_install: bool,
    /// разрешено ли скачать и поставить Visual C++ Runtime
    pub vc_ok: bool,
    /// общие миры и моды уже скопированы в отдельную сборку
    pub instances_ready: bool,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            mode: "offline".into(),
            nick: "Player".into(),
            ver: String::new(),
            loader: String::new(),
            ram: None,
            close_after: true,
            jvm_extra: String::new(),
            win_size: String::new(),
            ely_client: String::new(),
            ely_token: String::new(),
            ely_name: String::new(),
            ely_uuid: String::new(),
            shortcut_ver: 0,
            bg_mode: "image".into(),
            bg_path: String::new(),
            install_asked: false,
            self_install: false,
            vc_ok: false,
            instances_ready: false,
        }
    }
}

fn cfg_path() -> PathBuf {
    mc_dir().join("nova.json")
}

pub fn load_cfg() -> Config {
    // настройки из старого rustx.json подхватываются автоматически
    fs::read_to_string(cfg_path())
        .or_else(|_| fs::read_to_string(mc_dir().join("rustx.json")))
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

pub fn save_cfg(c: &Config) {
    let _ = fs::create_dir_all(mc_dir());
    if let Ok(s) = serde_json::to_string_pretty(c) {
        let _ = fs::write(cfg_path(), s);
    }
}

// ---------------------------------------------------------------- прогресс

#[derive(Debug)]
pub struct Cancelled;

impl std::fmt::Display for Cancelled {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Отменено")
    }
}

impl std::error::Error for Cancelled {}

pub fn is_cancel(e: &anyhow::Error) -> bool {
    e.downcast_ref::<Cancelled>().is_some()
}

pub struct Progress {
    status: Mutex<String>,
    val: AtomicUsize,
    max: AtomicUsize,
    pub cancel: AtomicBool,
    repaint: Box<dyn Fn() + Send + Sync>,
}

impl Progress {
    pub fn new(repaint: Box<dyn Fn() + Send + Sync>) -> Self {
        Progress {
            status: Mutex::new("Готово".to_string()),
            val: AtomicUsize::new(0),
            max: AtomicUsize::new(1),
            cancel: AtomicBool::new(false),
            repaint,
        }
    }

    pub fn say(&self, t: impl Into<String>) {
        *self.status.lock().unwrap() = t.into();
        (self.repaint)();
    }

    pub fn set(&self, v: usize, m: usize) {
        self.max.store(m.max(1), Ordering::SeqCst);
        self.val.store(v, Ordering::SeqCst);
        (self.repaint)();
    }

    pub fn status(&self) -> String {
        self.status.lock().unwrap().clone()
    }

    pub fn frac(&self) -> f32 {
        let m = self.max.load(Ordering::SeqCst).max(1) as f32;
        (self.val.load(Ordering::SeqCst) as f32 / m).clamp(0.0, 1.0)
    }

    pub fn check(&self) -> Result<()> {
        if self.cancel.load(Ordering::SeqCst) {
            return Err(anyhow::Error::new(Cancelled));
        }
        Ok(())
    }
}

// ---------------------------------------------------------------- HTTP

fn agent() -> &'static ureq::Agent {
    static AGENT: OnceLock<ureq::Agent> = OnceLock::new();
    AGENT.get_or_init(|| {
        ureq::AgentBuilder::new()
            .timeout_connect(Duration::from_secs(20))
            .timeout_read(Duration::from_secs(60))
            .user_agent("nova-launcher/1.0")
            .build()
    })
}

fn http_get(url: &str) -> Result<ureq::Response> {
    agent().get(url).call().map_err(|e| anyhow!("{} -> {}", url, e))
}

pub(crate) fn get_text(url: &str) -> Result<String> {
    let r = http_get(url)?;
    Ok(r.into_string()?)
}

pub(crate) fn get_json(url: &str) -> Result<Value> {
    let r = http_get(url)?;
    Ok(serde_json::from_reader(r.into_reader())?)
}

pub(crate) fn get_bytes(url: &str) -> Result<Vec<u8>> {
    let r = http_get(url)?;
    let mut buf = Vec::new();
    r.into_reader().read_to_end(&mut buf)?;
    Ok(buf)
}

fn post_json(url: &str, data: &Value) -> Result<Value> {
    match agent()
        .post(url)
        .set("Content-Type", "application/json")
        .send_string(&data.to_string())
    {
        Ok(r) => {
            let t = r.into_string()?;
            if t.trim().is_empty() {
                Ok(json!({}))
            } else {
                Ok(serde_json::from_str(&t)?)
            }
        }
        Err(ureq::Error::Status(_, r)) => {
            let t = r.into_string().unwrap_or_default();
            if let Ok(v) = serde_json::from_str::<Value>(&t) {
                let m = v["errorMessage"]
                    .as_str()
                    .or_else(|| v["error"].as_str())
                    .unwrap_or("Ошибка авторизации")
                    .to_string();
                bail!(m);
            }
            bail!("Ошибка сервера")
        }
        Err(e) => bail!("{}", e),
    }
}

fn read_json(path: &Path) -> Result<Value> {
    let s = fs::read_to_string(path).map_err(|e| anyhow!("{}: {}", path.display(), e))?;
    Ok(serde_json::from_str(&s)?)
}

// ---------------------------------------------------------------- загрузка файлов

pub struct Job {
    pub url: String,
    pub path: PathBuf,
    pub sha1: Option<String>,
    pub size: Option<u64>,
}

fn sha1_file(path: &Path) -> Option<String> {
    let mut f = fs::File::open(path).ok()?;
    let mut h = Sha1::new();
    let mut buf = vec![0u8; 65536];
    loop {
        let n = f.read(&mut buf).ok()?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Some(hex(&h.finalize()))
}

/// Нужно ли (пере)скачивать файл. Размер сверяется всегда, а контрольная сумма - у всего,
/// кроме ресурсов игры (их тысячи, они лежат по хешу в имени, хватает проверки размера).
fn need(job: &Job) -> bool {
    let meta = match fs::metadata(&job.path) {
        Ok(m) => m,
        Err(_) => return true,
    };
    match job.size {
        Some(s) if meta.len() != s => return true,
        None if meta.len() == 0 => return true,
        _ => {}
    }
    if let Some(want) = &job.sha1 {
        if !job.path.starts_with(mc_dir().join("assets")) {
            return match sha1_file(&job.path) {
                Some(got) => !got.eq_ignore_ascii_case(want),
                None => true,
            };
        }
    }
    false
}

/// Контрольная сумма, которую рядом с файлом публикует maven (файл.sha1).
pub(crate) fn remote_sha1(url: &str) -> Option<String> {
    let t = get_text(&format!("{url}.sha1")).ok()?;
    let h = t.split_whitespace().next()?.to_lowercase();
    if h.len() == 40 && h.chars().all(|c| c.is_ascii_hexdigit()) {
        Some(h)
    } else {
        None
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{:02x}", b)).collect()
}

fn fetch_once(job: &Job, tmp: &Path) -> Result<()> {
    let resp = http_get(&job.url)?;
    let mut r = resp.into_reader();
    let mut f = fs::File::create(tmp)?;
    let mut h = Sha1::new();
    let mut buf = [0u8; 65536];
    loop {
        let n = r.read(&mut buf)?;
        if n == 0 {
            break;
        }
        f.write_all(&buf[..n])?;
        h.update(&buf[..n]);
    }
    drop(f);
    if let Some(s) = &job.sha1 {
        let got = hex(&h.finalize());
        if !got.eq_ignore_ascii_case(s) {
            bail!("Контрольная сумма не совпала: {}", job.url);
        }
    }
    Ok(())
}

fn fetch(job: &Job) -> Result<()> {
    if let Some(p) = job.path.parent() {
        fs::create_dir_all(p)?;
    }
    let mut tmp_name = job.path.file_name().map(|s| s.to_os_string()).unwrap_or_default();
    tmp_name.push(".part");
    let tmp = job.path.with_file_name(tmp_name);
    let mut last = anyhow!("загрузка не удалась");
    for _ in 0..3 {
        match fetch_once(job, &tmp) {
            Ok(()) => {
                fs::rename(&tmp, &job.path)?;
                return Ok(());
            }
            Err(e) => last = e,
        }
    }
    let _ = fs::remove_file(&tmp);
    Err(last)
}

/// Параллельная загрузка (8 потоков). Уже скачанные файлы пропускаются.
pub(crate) fn download_all(jobs: Vec<Job>, p: &Progress) -> Result<()> {
    let mut seen: HashSet<PathBuf> = HashSet::new();
    let jobs: Vec<Job> = jobs
        .into_iter()
        .filter(|j| seen.insert(j.path.clone()))
        .filter(need)
        .collect();
    let total = jobs.len();
    if total == 0 {
        return Ok(());
    }
    p.set(0, total);
    let queue = Mutex::new(jobs.into_iter());
    let err: Mutex<Option<anyhow::Error>> = Mutex::new(None);
    let done = AtomicUsize::new(0);
    let workers = 8.min(total);
    std::thread::scope(|s| {
        for _ in 0..workers {
            s.spawn(|| loop {
                if p.cancel.load(Ordering::SeqCst) || err.lock().unwrap().is_some() {
                    break;
                }
                let job = { queue.lock().unwrap().next() };
                let job = match job {
                    Some(j) => j,
                    None => break,
                };
                match fetch(&job) {
                    Ok(()) => {
                        let d = done.fetch_add(1, Ordering::SeqCst) + 1;
                        p.set(d, total);
                    }
                    Err(e) => {
                        *err.lock().unwrap() = Some(e);
                        break;
                    }
                }
            });
        }
    });
    p.check()?;
    if let Some(e) = err.into_inner().unwrap() {
        return Err(e);
    }
    Ok(())
}

// ---------------------------------------------------------------- версии

fn versions_cache() -> PathBuf {
    mc_dir().join("nova_versions.json")
}

/// Список без интернета: сохранённый с прошлого раза плюс скачанные ванильные версии.
pub fn local_versions() -> Vec<String> {
    let mut list: Vec<String> = fs::read_to_string(versions_cache())
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default();
    for id in installed_versions() {
        let release = read_json(&version_json_path(&id))
            .map(|j| j["type"] == "release" && j["inheritsFrom"].is_null())
            .unwrap_or(false);
        if release && !list.contains(&id) {
            list.push(id);
        }
    }
    list.sort_by_key(|v| std::cmp::Reverse(version_key(v)));
    list
}

fn version_key(v: &str) -> Vec<u32> {
    v.split('.').map(|x| x.parse().unwrap_or(0)).collect()
}

pub fn release_versions() -> Result<Vec<String>> {
    let v = get_json(MANIFEST_URL)?;
    let list: Vec<String> = v["versions"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter(|x| x["type"] == "release")
                .filter_map(|x| x["id"].as_str().map(String::from))
                .collect()
        })
        .unwrap_or_default();
    if !list.is_empty() {
        let _ = fs::create_dir_all(mc_dir());
        let _ = fs::write(versions_cache(), serde_json::to_string(&list)?);
    }
    Ok(list)
}

pub(crate) fn versions_dir(id: &str) -> PathBuf {
    mc_dir().join("versions").join(id)
}

pub(crate) fn version_json_path(id: &str) -> PathBuf {
    versions_dir(id).join(format!("{id}.json"))
}

pub fn installed_versions() -> Vec<String> {
    let mut v = Vec::new();
    if let Ok(rd) = fs::read_dir(mc_dir().join("versions")) {
        for e in rd.flatten() {
            let id = e.file_name().to_string_lossy().to_string();
            if e.path().join(format!("{id}.json")).exists() {
                v.push(id);
            }
        }
    }
    v.sort();
    v
}

fn flag_path(mc: &str, loader: &str) -> PathBuf {
    mc_dir().join(format!(".nova_incomplete_{mc}_{loader}"))
}

/// Флаг из старых версий (когда лаунчер назывался rustx).
fn legacy_flag_path(mc: &str, loader: &str) -> PathBuf {
    mc_dir().join(format!(".rustx_incomplete_{mc}_{loader}"))
}

pub fn find_loader_id(mc: &str, loader: &str) -> Option<String> {
    let ids = installed_versions();
    let tail = format!("-{mc}");
    match loader {
        "Fabric" => ids
            .into_iter()
            .rev()
            .find(|i| i.starts_with("fabric-loader") && i.ends_with(&tail)),
        "Quilt" => ids
            .into_iter()
            .rev()
            .find(|i| i.starts_with("quilt-loader") && i.ends_with(&tail)),
        "Forge" => ids
            .into_iter()
            .rev()
            .find(|i| {
                let l = i.to_lowercase();
                l.contains("forge") && !l.starts_with("neoforge") && i.starts_with(&format!("{mc}-"))
            }),
        "OptiFine" => ids
            .into_iter()
            .rev()
            .find(|i| i.starts_with(&format!("{mc}-OptiFine_"))),
        "NeoForge" => ids.into_iter().rev().find(|i| {
            i.starts_with("neoforge-")
                && read_json(&version_json_path(i))
                    .map(|j| j["inheritsFrom"].as_str() == Some(mc))
                    .unwrap_or(false)
        }),
        _ => Some(mc.to_string()),
    }
}

pub fn is_installed(mc: &str, loader: &str) -> bool {
    if flag_path(mc, loader).exists() || legacy_flag_path(mc, loader).exists() {
        return false;
    }
    let ids = installed_versions();
    if !ids.iter().any(|i| i == mc) {
        return false;
    }
    find_loader_id(mc, loader).is_some()
}

fn ensure_vanilla_json(mc: &str, p: &Progress) -> Result<()> {
    let path = version_json_path(mc);
    if path.exists() {
        return Ok(());
    }
    p.say("Получение списка версий...");
    let m = get_json(MANIFEST_URL)?;
    let ent = m["versions"]
        .as_array()
        .and_then(|a| a.iter().find(|x| x["id"] == mc))
        .ok_or_else(|| anyhow!("Версия {} не найдена", mc))?;
    let url = ent["url"].as_str().ok_or_else(|| anyhow!("У версии нет адреса"))?;
    let txt = get_text(url)?;
    fs::create_dir_all(versions_dir(mc))?;
    fs::write(&path, txt)?;
    Ok(())
}

/// JSON версии с учётом inheritsFrom (Fabric/Quilt/Forge наследуют ванильную).
pub(crate) fn load_merged(id: &str) -> Result<Value> {
    let mut v = read_json(&version_json_path(id))?;
    let parent = v["inheritsFrom"].as_str().map(String::from);
    match parent {
        Some(pid) => {
            let p = load_merged(&pid)?;
            Ok(merge(p, v))
        }
        None => {
            v["_jar_id"] = json!(id);
            Ok(v)
        }
    }
}

fn merge(parent: Value, child: Value) -> Value {
    let mut out = parent.clone();
    if let (Some(obj), Some(cobj)) = (out.as_object_mut(), child.as_object()) {
        for (k, val) in cobj {
            match k.as_str() {
                "libraries" => {
                    let mut libs = val.as_array().cloned().unwrap_or_default();
                    libs.extend(parent["libraries"].as_array().cloned().unwrap_or_default());
                    obj.insert(k.clone(), Value::Array(libs));
                }
                "arguments" => {
                    let mut args = parent["arguments"].clone();
                    if !args.is_object() {
                        args = json!({});
                    }
                    for key in ["game", "jvm"] {
                        let mut a = args[key].as_array().cloned().unwrap_or_default();
                        a.extend(val[key].as_array().cloned().unwrap_or_default());
                        args[key] = Value::Array(a);
                    }
                    obj.insert(k.clone(), args);
                }
                "inheritsFrom" => {}
                _ => {
                    obj.insert(k.clone(), val.clone());
                }
            }
        }
    }
    out
}

// ---------------------------------------------------------------- библиотеки и правила

fn rule_applies(r: &Value) -> bool {
    if let Some(os) = r.get("os") {
        if let Some(n) = os["name"].as_str() {
            if n != sys::OS_NAME {
                return false;
            }
        }
        if let Some(a) = os["arch"].as_str() {
            if a != sys::OS_ARCH {
                return false;
            }
        }
    }
    if let Some(f) = r.get("features").and_then(|f| f.as_object()) {
        // демо-режим и своё разрешение не включаем: правило с включённой фичей не подходит
        for (_, want) in f {
            if want.as_bool().unwrap_or(false) {
                return false;
            }
        }
    }
    true
}

fn rules_ok(rules: &Value) -> bool {
    let arr = match rules.as_array() {
        Some(a) => a,
        None => return true,
    };
    if arr.is_empty() {
        return true;
    }
    let mut allowed = false;
    for r in arr {
        if rule_applies(r) {
            allowed = r["action"] == "allow";
        }
    }
    allowed
}

fn maven_path(name: &str) -> Option<String> {
    let (coord, ext) = match name.split_once('@') {
        Some((c, e)) => (c, e),
        None => (name, "jar"),
    };
    let p: Vec<&str> = coord.split(':').collect();
    if p.len() < 3 {
        return None;
    }
    let g = p[0].replace('.', "/");
    let (a, v) = (p[1], p[2]);
    let file = if p.len() > 3 {
        format!("{a}-{v}-{}.{ext}", p[3])
    } else {
        format!("{a}-{v}.{ext}")
    };
    Some(format!("{g}/{a}/{v}/{file}"))
}

fn dedupe_key(name: &str) -> String {
    let p: Vec<&str> = name.split(':').collect();
    if p.len() >= 2 {
        let cls = if p.len() > 3 { p[3] } else { "" };
        format!("{}:{}:{}", p[0], p[1], cls)
    } else {
        name.to_string()
    }
}

struct LibPlan {
    classpath: Vec<PathBuf>,
    jobs: Vec<Job>,
    natives: Vec<(PathBuf, Vec<String>)>,
}

fn plan_libs(v: &Value) -> LibPlan {
    let libs_dir = mc_dir().join("libraries");
    let mut plan = LibPlan { classpath: Vec::new(), jobs: Vec::new(), natives: Vec::new() };
    let mut seen: HashSet<String> = HashSet::new();
    let empty: Vec<Value> = Vec::new();
    let list = v["libraries"].as_array().unwrap_or(&empty);
    for lib in list {
        if !rules_ok(&lib["rules"]) {
            continue;
        }
        let name = lib["name"].as_str().unwrap_or("");
        let dl = &lib["downloads"];
        let art = &dl["artifact"];

        let mut entry: Option<(String, String, Option<String>, Option<u64>)> = None;
        if art.is_object() {
            let rel = art["path"].as_str().map(String::from).or_else(|| maven_path(name));
            if let Some(rel) = rel {
                entry = Some((
                    rel,
                    art["url"].as_str().unwrap_or("").to_string(),
                    art["sha1"].as_str().map(String::from),
                    art["size"].as_u64(),
                ));
            }
        } else if dl.is_null() {
            // стиль Fabric/Quilt: только имя и базовый адрес maven
            if let Some(rel) = maven_path(name) {
                let base = lib["url"].as_str().unwrap_or("https://libraries.minecraft.net/");
                let base = if base.ends_with('/') { base.to_string() } else { format!("{base}/") };
                entry = Some((
                    rel.clone(),
                    format!("{base}{rel}"),
                    lib["sha1"].as_str().map(String::from),
                    lib["size"].as_u64(),
                ));
            }
        }
        if let Some((rel, url, sha1, size)) = entry {
            if seen.insert(dedupe_key(name)) {
                let path = libs_dir.join(&rel);
                plan.classpath.push(path.clone());
                if !url.is_empty() {
                    plan.jobs.push(Job { url, path, sha1, size });
                }
            }
        }

        // старый стиль natives: отдельный архив, который распаковывается в папку natives
        if let Some(nat) = lib["natives"][sys::OS_NAME].as_str() {
            let arch = if cfg!(target_pointer_width = "64") { "64" } else { "32" };
            let cls = nat.replace("${arch}", arch);
            let c = &dl["classifiers"][cls.as_str()];
            if let Some(rel) = c["path"].as_str() {
                let path = libs_dir.join(rel);
                if let Some(url) = c["url"].as_str() {
                    if !url.is_empty() {
                        plan.jobs.push(Job {
                            url: url.to_string(),
                            path: path.clone(),
                            sha1: c["sha1"].as_str().map(String::from),
                            size: c["size"].as_u64(),
                        });
                    }
                }
                let excl: Vec<String> = lib["extract"]["exclude"]
                    .as_array()
                    .map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect())
                    .unwrap_or_default();
                plan.natives.push((path, excl));
            }
        }
    }
    plan
}

fn extract_natives(list: &[(PathBuf, Vec<String>)], dir: &Path) -> Result<()> {
    fs::create_dir_all(dir)?;
    for (jar, excl) in list {
        let f = match fs::File::open(jar) {
            Ok(f) => f,
            Err(_) => continue,
        };
        let mut z = zip::ZipArchive::new(f)?;
        for i in 0..z.len() {
            let mut e = z.by_index(i)?;
            if e.is_dir() {
                continue;
            }
            let name = e.name().to_string();
            if excl.iter().any(|x| name.starts_with(x.as_str())) {
                continue;
            }
            let rel = match e.enclosed_name() {
                Some(r) => r,
                None => continue,
            };
            let out = dir.join(rel);
            if out.exists() {
                continue;
            }
            if let Some(par) = out.parent() {
                fs::create_dir_all(par)?;
            }
            let mut o = fs::File::create(&out)?;
            std::io::copy(&mut e, &mut o)?;
        }
    }
    Ok(())
}

fn log_config_path(v: &Value) -> Option<PathBuf> {
    let id = v["logging"]["client"]["file"]["id"].as_str()?;
    Some(mc_dir().join("assets").join("log_configs").join(id))
}

/// Аргументы Java против Log4Shell.
fn log4j_args(v: &Value) -> Vec<String> {
    // для 1.17-1.18; остальным версиям не мешает
    let mut out = vec!["-Dlog4j2.formatMsgNoLookups=true".to_string()];
    if let (Some(path), Some(arg)) = (log_config_path(v), v["logging"]["client"]["argument"].as_str()) {
        out.push(arg.replace("${path}", &path.to_string_lossy()));
    }
    out
}

/// Куда старой версии нужны ресурсы под настоящими именами (None - не нужны).
fn legacy_assets_dir(idx: &Value, id: &str, mc: &Path, game: &Path) -> Option<PathBuf> {
    if idx["map_to_resources"] == true {
        Some(game.join("resources"))
    } else if idx["virtual"] == true {
        Some(mc.join("assets").join("virtual").join(id))
    } else {
        None
    }
}

/// 1.7.2 и старее не умеют читать ресурсы по хешам: раскладываем копии по именам.
fn copy_legacy_assets(idx: &Value, id: &str, mc: &Path, game: &Path) -> Result<()> {
    let (dir, objs) = match (legacy_assets_dir(idx, id, mc, game), idx["objects"].as_object()) {
        (Some(d), Some(o)) => (d, o),
        _ => return Ok(()),
    };
    for (name, o) in objs {
        let hash = match o["hash"].as_str() {
            Some(h) if h.len() >= 2 => h,
            _ => continue,
        };
        // имена из интернета не должны выводить за пределы папки
        let safe = Path::new(name).components().all(|c| matches!(c, std::path::Component::Normal(_)));
        if !safe {
            continue;
        }
        let out = dir.join(name);
        if fs::metadata(&out).map(|m| Some(m.len()) == o["size"].as_u64()).unwrap_or(false) {
            continue;
        }
        if let Some(par) = out.parent() {
            fs::create_dir_all(par)?;
        }
        fs::copy(mc.join("assets").join("objects").join(&hash[..2]).join(hash), &out)?;
    }
    Ok(())
}

/// Скачивает клиент, библиотеки и ресурсы версии, распаковывает natives.
fn install_game_files(vid: &str, p: &Progress) -> Result<()> {
    let v = load_merged(vid)?;
    let jar_id = v["_jar_id"].as_str().unwrap_or(vid).to_string();
    let plan = plan_libs(&v);
    let mut jobs = plan.jobs;
    let client = &v["downloads"]["client"];
    if let Some(url) = client["url"].as_str() {
        jobs.push(Job {
            url: url.to_string(),
            path: versions_dir(&jar_id).join(format!("{jar_id}.jar")),
            sha1: client["sha1"].as_str().map(String::from),
            size: client["size"].as_u64(),
        });
    }
    // конфиг log4j от Mojang: закрывает Log4Shell на старых версиях
    let log_file = &v["logging"]["client"]["file"];
    if let (Some(path), Some(url)) = (log_config_path(&v), log_file["url"].as_str()) {
        jobs.push(Job {
            url: url.to_string(),
            path,
            sha1: log_file["sha1"].as_str().map(String::from),
            size: log_file["size"].as_u64(),
        });
    }
    p.say("Загрузка библиотек...");
    download_all(jobs, p)?;
    p.check()?;

    let ai = &v["assetIndex"];
    if let (Some(id), Some(url)) = (ai["id"].as_str(), ai["url"].as_str()) {
        let idx_path = mc_dir().join("assets").join("indexes").join(format!("{id}.json"));
        download_all(
            vec![Job {
                url: url.to_string(),
                path: idx_path.clone(),
                sha1: ai["sha1"].as_str().map(String::from),
                size: ai["size"].as_u64(),
            }],
            p,
        )?;
        let idx = read_json(&idx_path)?;
        let mut aj: Vec<Job> = Vec::new();
        let mut seen: HashSet<String> = HashSet::new();
        if let Some(objs) = idx["objects"].as_object() {
            for (_, o) in objs {
                if let Some(h) = o["hash"].as_str() {
                    if h.len() < 2 || !seen.insert(h.to_string()) {
                        continue;
                    }
                    let pre = &h[..2];
                    aj.push(Job {
                        url: format!("https://resources.download.minecraft.net/{pre}/{h}"),
                        path: mc_dir().join("assets").join("objects").join(pre).join(h),
                        sha1: Some(h.to_string()),
                        size: o["size"].as_u64(),
                    });
                }
            }
        }
        p.say("Загрузка ресурсов...");
        download_all(aj, p)?;
    }
    p.check()?;
    extract_natives(&plan.natives, &versions_dir(vid).join("natives"))?;
    Ok(())
}

// ---------------------------------------------------------------- Java от Mojang

fn install_runtime(comp: &str, plat: &str, root: &Path, p: &Progress) -> Result<()> {
    let all = get_json(RUNTIME_URL)?;
    let ent = &all[plat][comp][0];
    let murl = ent["manifest"]["url"]
        .as_str()
        .ok_or_else(|| anyhow!("Java {} недоступна для {}", comp, plat))?;
    let man = get_json(murl)?;
    let files = man["files"].as_object().ok_or_else(|| anyhow!("Плохой манифест Java"))?;
    let mut jobs: Vec<Job> = Vec::new();
    for (rel, f) in files {
        match f["type"].as_str() {
            Some("directory") => {
                fs::create_dir_all(root.join(rel))?;
            }
            Some("file") => {
                let raw = &f["downloads"]["raw"];
                if let Some(url) = raw["url"].as_str() {
                    jobs.push(Job {
                        url: url.to_string(),
                        path: root.join(rel),
                        sha1: raw["sha1"].as_str().map(String::from),
                        size: raw["size"].as_u64(),
                    });
                }
            }
            _ => {}
        }
    }
    download_all(jobs, p)
}

/// Возвращает (javaw для игры, java для установщиков).
fn ensure_java(v: &Value, p: &Progress) -> Result<(PathBuf, PathBuf)> {
    let comp = v["javaVersion"]["component"].as_str().unwrap_or("jre-legacy").to_string();
    let plat = sys::RUNTIME_PLATFORM;
    let root = mc_dir().join("runtime").join(&comp).join(plat).join(&comp);
    let exe = root.join("bin").join(if cfg!(windows) { "java.exe" } else { "java" });
    let marker = root.join(".nova_ok");
    if !marker.exists() && !root.join(".rustx_ok").exists() {
        p.say("Загрузка Java...");
        match install_runtime(&comp, plat, &root, p) {
            Ok(()) => {
                let _ = fs::write(&marker, b"ok");
            }
            Err(e) => {
                if is_cancel(&e) || !exe.exists() {
                    return Err(e);
                }
            }
        }
    }
    let gui = if cfg!(windows) {
        let w = root.join("bin").join("javaw.exe");
        if w.exists() { w } else { exe.clone() }
    } else {
        exe.clone()
    };
    Ok((gui, exe))
}

// ---------------------------------------------------------------- загрузчики

// ---------------------------------------------------------------- VC++ runtime (Windows)

/// Есть ли в системе Visual C++ runtime (нужен нативным библиотекам игры).
#[cfg(windows)]
fn vc_runtime_present() -> bool {
    let root = std::env::var_os("SystemRoot")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("C:\\Windows"));
    let sys32 = root.join("System32");
    ["vcruntime140.dll", "vcruntime140_1.dll", "msvcp140.dll"]
        .iter()
        .all(|d| sys32.join(d).exists())
}

/// Нужно ли ставить Visual C++ Runtime (интерфейс спрашивает разрешение до установки).
#[cfg(windows)]
pub fn vc_missing() -> bool {
    !vc_runtime_present()
}

#[cfg(not(windows))]
pub fn vc_missing() -> bool {
    false
}

/// Если VC++ runtime нет - сам качает официальный vc_redist.x64.exe с Microsoft
/// и ставит его тихо (Windows один раз спросит разрешение администратора).
#[cfg(windows)]
fn ensure_vc_runtime(p: &Progress) -> Result<()> {
    if vc_runtime_present() {
        return Ok(());
    }
    p.say("Загрузка Visual C++ Runtime...");
    let dir = sys::app_dir().join("redist");
    fs::create_dir_all(&dir)?;
    let exe = dir.join("vc_redist.x64.exe");
    let _ = fs::remove_file(&exe);
    download_all(
        vec![Job {
            url: "https://aka.ms/vs/17/release/vc_redist.x64.exe".to_string(),
            path: exe.clone(),
            sha1: None,
            size: None,
        }],
        p,
    )?;
    p.check()?;
    p.say("Установка Visual C++ Runtime (подтверди окно Windows)...");
    sys::log("Visual C++ Runtime: проверка подписи и установка");
    let ps = format!(
        "$f='{}'; $s=Get-AuthenticodeSignature -FilePath $f; \
         if($s.Status -ne 'Valid' -or $s.SignerCertificate.Subject -notmatch 'O=Microsoft Corporation'){{ exit 9001 }}; \
         $p = Start-Process -FilePath $f -ArgumentList '/install','/quiet','/norestart' -Verb RunAs -Wait -PassThru; exit $p.ExitCode",
        exe.display().to_string().replace('\'', "''")
    );
    let mut cmd = Command::new("powershell");
    cmd.args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-Command", &ps])
        .stdin(Stdio::null());
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(sys::NO_WINDOW);
    }
    let code = cmd
        .status()
        .map_err(|e| anyhow!("Не удалось запустить установку Visual C++ Runtime: {}", e))?
        .code()
        .unwrap_or(-1);
    let _ = fs::remove_file(&exe);
    if code == 9001 {
        bail!("Скачанный файл Visual C++ Runtime не имеет подписи Microsoft. Установка отменена, поставь вручную: https://aka.ms/vs/17/release/vc_redist.x64.exe");
    }
    // 0 - успех, 3010 - успех, нужна перезагрузка, 1638 - уже стоит более новая версия
    if code != 0 && code != 3010 && code != 1638 {
        bail!("Установка Visual C++ Runtime не удалась (код {}). Подтверди запрос администратора или поставь вручную: https://aka.ms/vs/17/release/vc_redist.x64.exe", code);
    }
    Ok(())
}

#[cfg(not(windows))]
fn ensure_vc_runtime(_p: &Progress) -> Result<()> {
    Ok(())
}

/// Удаляет файлы версии и загрузчика (не миры и не моды), чтобы поставить их заново.
pub fn remove_version_files(mc: &str, loader: &str) -> Result<()> {
    fs::create_dir_all(mc_dir())?;
    fs::write(flag_path(mc, loader), b"")?;
    let mut ids = vec![mc.to_string()];
    if loader != "Vanilla" {
        while let Some(id) = find_loader_id(mc, loader) {
            fs::remove_dir_all(versions_dir(&id))?;
        }
    }
    if let Ok(v) = load_merged(mc) {
        // без отметки Java перепроверится и докачает недостающее
        let comp = v["javaVersion"]["component"].as_str().unwrap_or("jre-legacy");
        let root = mc_dir().join("runtime").join(comp).join(sys::RUNTIME_PLATFORM).join(comp);
        let _ = fs::remove_file(root.join(".nova_ok"));
        let _ = fs::remove_file(root.join(".rustx_ok"));
    }
    for id in ids.drain(..) {
        if versions_dir(&id).exists() {
            fs::remove_dir_all(versions_dir(&id))?;
        }
    }
    Ok(())
}

/// Ставит версию, Java и загрузчик. Возвращает (id версии для запуска, javaw).
pub fn prepare(mc: &str, loader: &str, p: &Progress) -> Result<(String, PathBuf)> {
    let flag = flag_path(mc, loader);
    // прошлую установку прервали: установщик нужно запустить заново
    let broken = flag.exists();
    if !is_installed(mc, loader) {
        fs::create_dir_all(mc_dir())?;
        fs::write(&flag, b"")?;
    }
    p.check()?;
    ensure_vc_runtime(p)?;
    p.check()?;
    ensure_vanilla_json(mc, p)?;
    let vanilla = load_merged(mc)?;
    let (java_gui, java_cli) = ensure_java(&vanilla, p)?;
    p.check()?;
    install_game_files(mc, p)?;

    let vid = match loader {
        "Fabric" => {
            if find_loader_id(mc, "Fabric").is_none() {
                p.say("Установка Fabric...");
                loaders::meta_install("https://meta.fabricmc.net/v2/versions/loader", mc, true, "Fabric")?;
            }
            find_loader_id(mc, "Fabric").ok_or_else(|| anyhow!("Не удалось установить Fabric"))?
        }
        "Quilt" => {
            if find_loader_id(mc, "Quilt").is_none() {
                p.say("Установка Quilt...");
                loaders::meta_install("https://meta.quiltmc.org/v3/versions/loader", mc, false, "Quilt")?;
            }
            find_loader_id(mc, "Quilt").ok_or_else(|| anyhow!("Не удалось установить Quilt"))?
        }
        "Forge" => {
            if broken || find_loader_id(mc, "Forge").is_none() {
                loaders::install_forge(mc, &java_cli, p)?;
            }
            find_loader_id(mc, "Forge").ok_or_else(|| anyhow!("Не удалось установить Forge"))?
        }
        "NeoForge" => {
            if broken || find_loader_id(mc, "NeoForge").is_none() {
                loaders::install_neoforge(mc, &java_cli, p)?;
            }
            find_loader_id(mc, "NeoForge").ok_or_else(|| anyhow!("Не удалось установить NeoForge"))?
        }
        "OptiFine" => {
            if find_loader_id(mc, "OptiFine").is_none() {
                loaders::install_optifine(mc, &java_cli, p)?;
            }
            find_loader_id(mc, "OptiFine").ok_or_else(|| anyhow!("Не удалось установить OptiFine"))?
        }
        _ => mc.to_string(),
    };
    p.check()?;
    if vid != mc {
        install_game_files(&vid, p)?;
    }
    let _ = fs::remove_file(&flag);
    let _ = fs::remove_file(legacy_flag_path(mc, loader));
    Ok((vid, java_gui))
}

// ---------------------------------------------------------------- запуск

pub struct Launch {
    pub username: String,
    pub uuid: String,
    pub token: String,
    pub user_jvm: Vec<String>,
    pub game_dir: PathBuf,
}

/// Папка сборки: свои миры, моды и настройки для каждой пары "версия + загрузчик".
/// Лежит в .minecraft и не зависит от лаунчера, поэтому переживает его удаление.
pub fn instance_dir(mc: &Path, ver: &str, loader: &str) -> PathBuf {
    mc.join("instances").join(format!("{ver}-{loader}"))
}

fn copy_tree(from: &Path, to: &Path) -> std::io::Result<()> {
    let meta = match fs::metadata(from) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e),
    };
    if meta.is_dir() {
        fs::create_dir_all(to)?;
        for e in fs::read_dir(from)? {
            let e = e?;
            copy_tree(&e.path(), &to.join(e.file_name()))?;
        }
    } else {
        fs::copy(from, to)?;
    }
    Ok(())
}

/// Один раз после обновления: копирует то, что лежало в общей папке, в сборку,
/// в которую играли последней. Оригиналы не трогаются.
pub fn adopt_common_files(mc: &Path, ver: &str, loader: &str) -> std::io::Result<()> {
    let dst = instance_dir(mc, ver, loader);
    if ver.is_empty() || loader.is_empty() || dst.exists() {
        return Ok(());
    }
    // сначала во временную папку: прерванное копирование не должно выглядеть готовым
    let tmp = mc.join("instances").join(".copying");
    let _ = fs::remove_dir_all(&tmp);
    fs::create_dir_all(&tmp)?;
    for name in ["saves", "mods", "config", "resourcepacks", "shaderpacks", "screenshots", "options.txt", "servers.dat"] {
        copy_tree(&mc.join(name), &tmp.join(name))?;
    }
    fs::rename(&tmp, &dst)
}

/// Создаёт папку игры (.minecraft) и обычные подпапки.
pub fn ensure_game_dir(dir: &Path) {
    for d in ["mods", "resourcepacks", "shaderpacks", "config", "saves", "screenshots"] {
        let _ = fs::create_dir_all(dir.join(d));
    }
}

fn subst(s: &str, vars: &HashMap<&str, String>) -> String {
    let mut r = s.to_string();
    for (k, v) in vars {
        r = r.replace(&format!("${{{}}}", k), v);
    }
    r
}

fn expand_args(list: &Value, vars: &HashMap<&str, String>) -> Vec<String> {
    let mut out = Vec::new();
    if let Some(arr) = list.as_array() {
        for a in arr {
            if let Some(s) = a.as_str() {
                out.push(subst(s, vars));
            } else if a.is_object() {
                if !rules_ok(&a["rules"]) {
                    continue;
                }
                match &a["value"] {
                    Value::String(s) => out.push(subst(s, vars)),
                    Value::Array(vs) => {
                        for x in vs {
                            if let Some(s) = x.as_str() {
                                out.push(subst(s, vars));
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
    }
    out
}

fn build_command(vid: &str, l: &Launch) -> Result<Vec<String>> {
    let v = load_merged(vid)?;
    let plan = plan_libs(&v);
    let jar_id = v["_jar_id"].as_str().unwrap_or(vid).to_string();
    let jar = versions_dir(&jar_id).join(format!("{jar_id}.jar"));
    let mut cp: Vec<String> = plan.classpath.iter().map(|p| p.to_string_lossy().to_string()).collect();
    cp.push(jar.to_string_lossy().to_string());
    let sep = if cfg!(windows) { ";" } else { ":" };
    let classpath = cp.join(sep);
    let natives = versions_dir(vid).join("natives");
    let mc = mc_dir();

    let mut vars: HashMap<&str, String> = HashMap::new();
    vars.insert("auth_player_name", l.username.clone());
    vars.insert("version_name", vid.to_string());
    vars.insert("game_directory", l.game_dir.to_string_lossy().to_string());
    vars.insert("assets_root", mc.join("assets").to_string_lossy().to_string());
    vars.insert("assets_index_name", v["assetIndex"]["id"].as_str().unwrap_or("legacy").to_string());
    vars.insert("auth_uuid", l.uuid.clone());
    vars.insert("auth_access_token", l.token.clone());
    vars.insert("auth_session", l.token.clone());
    vars.insert("clientid", String::new());
    vars.insert("auth_xuid", String::new());
    vars.insert("user_type", "mojang".to_string());
    vars.insert("version_type", v["type"].as_str().unwrap_or("release").to_string());
    vars.insert("user_properties", "{}".to_string());
    vars.insert("natives_directory", natives.to_string_lossy().to_string());
    vars.insert("launcher_name", "nova".to_string());
    vars.insert("launcher_version", "1.0".to_string());
    vars.insert("classpath", classpath.clone());
    vars.insert("classpath_separator", sep.to_string());
    vars.insert("library_directory", mc.join("libraries").to_string_lossy().to_string());
    let index_id = v["assetIndex"]["id"].as_str().unwrap_or("legacy");
    let game_assets = read_json(&mc.join("assets").join("indexes").join(format!("{index_id}.json")))
        .ok()
        .and_then(|idx| legacy_assets_dir(&idx, index_id, &mc, &l.game_dir))
        .unwrap_or_else(|| mc.join("assets").join("virtual").join("legacy"));
    vars.insert("game_assets", game_assets.to_string_lossy().to_string());

    let mut jvm = expand_args(&v["arguments"]["jvm"], &vars);
    let game: Vec<String> = if v["arguments"]["game"].is_array() {
        expand_args(&v["arguments"]["game"], &vars)
    } else if let Some(s) = v["minecraftArguments"].as_str() {
        s.split_whitespace().map(|a| subst(a, &vars)).collect()
    } else {
        Vec::new()
    };
    if !jvm.iter().any(|a| a == "-cp" || a == "-classpath") {
        jvm.push("-cp".to_string());
        jvm.push(classpath);
    }
    if !jvm.iter().any(|a| a.starts_with("-Djava.library.path")) {
        jvm.push(format!("-Djava.library.path={}", natives.display()));
    }
    let main_class = v["mainClass"].as_str().ok_or_else(|| anyhow!("В версии нет mainClass"))?.to_string();

    let mut args = l.user_jvm.clone();
    args.extend(log4j_args(&v));
    args.extend(jvm);
    args.push(main_class);
    args.extend(game);
    Ok(args)
}

fn spawn_game(java: &Path, args: &[String], dir: &Path, flags: u32) -> std::io::Result<std::process::Child> {
    // вывод игры пишем в файл: если она упадёт на старте, причина не потеряется
    let log = fs::File::create(dir.join("nova_game.log"))?;
    let log_err = log.try_clone()?;
    let mut cmd = Command::new(java);
    cmd.args(args)
        .current_dir(dir)
        .stdin(Stdio::null())
        .stdout(Stdio::from(log))
        .stderr(Stdio::from(log_err));
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(flags);
    }
    #[cfg(not(windows))]
    {
        let _ = flags;
    }
    cmd.spawn()
}

/// Полный цикл «ИГРАТЬ»: установка (если нужна), настройки, аккаунт, запуск.
pub fn run_game(
    cfg: &mut Config,
    mode: &str,
    nick: &str,
    mc: &str,
    loader: &str,
    ram: u32,
    p: &Progress,
) -> Result<(std::process::Child, PathBuf)> {
    let (vid, java) = prepare(mc, loader, p)?;
    let gdir = instance_dir(&mc_dir(), mc, loader);
    ensure_game_dir(&gdir);
    let index_id = load_merged(&vid)?["assetIndex"]["id"].as_str().unwrap_or("legacy").to_string();
    let index_path = mc_dir().join("assets").join("indexes").join(format!("{index_id}.json"));
    if let Ok(idx) = read_json(&index_path) {
        copy_legacy_assets(&idx, &index_id, &mc_dir(), &gdir)?;
    }

    let mut jvm = vec![format!("-Xmx{ram}M"), format!("-Xms{}M", ram.min(2048))];
    jvm.extend(jvm_flags());

    let (name, uuid, token) = if mode == "ely" {
        p.say("Проверка Ely.by...");
        ely_refresh(cfg)?;
        let inj = ensure_injector()?;
        jvm.push(format!("-javaagent:{}={}", inj.display(), ELY_API));
        (cfg.ely_name.clone(), cfg.ely_uuid.clone(), cfg.ely_token.clone())
    } else {
        let n = nick.trim().to_string();
        let u = offline_uuid(&n);
        (n, u, "0".to_string())
    };
    jvm.extend(split_args(&cfg.jvm_extra));

    let launch = Launch { username: name, uuid, token, user_jvm: jvm, game_dir: gdir.clone() };
    let args = build_command(&vid, &launch)?;
    p.say("Запуск игры...");
    p.set(0, 1);
    let flags = sys::NO_WINDOW | 0x0000_8000; // CREATE_NO_WINDOW | CREATE_BREAKAWAY_FROM_JOB
    let mut child = spawn_game(&java, &args, &gdir, flags)
        .or_else(|_| spawn_game(&java, &args, &gdir, sys::NO_WINDOW))
        .map_err(|e| anyhow!("Не удалось запустить игру: {}", e))?;
    sys::log(&format!("Игра запущена: {mc} {loader}, папка {}", gdir.display()));

    watch_start(&mut child, &gdir, 5)?;
    Ok((child, gdir))
}

/// Переводит частые причины падения на человеческий язык.
pub fn crash_hint(log: &str) -> Option<&'static str> {
    let has = |list: &[&str]| list.iter().any(|x| log.contains(x));
    if has(&["OutOfMemoryError"]) {
        Some("Игре не хватило памяти. Увеличьте её в настройках.")
    } else if has(&["Could not reserve enough space", "insufficient memory for the Java"]) {
        Some("Компьютер не смог выделить столько памяти. Уменьшите её в настройках.")
    } else if has(&["Unrecognized VM option", "Unrecognized option:"]) {
        Some("Java не понимает аргумент. Очистите «Дополнительные аргументы Java» в настройках.")
    } else if has(&["ModResolutionException", "Incompatible mods found", "Missing or unsupported mandatory dependencies"]) {
        Some("Моды не подходят: не та версия или не хватает нужного мода.")
    } else if has(&["UnsupportedClassVersionError"]) {
        Some("Какой-то мод сделан для другой версии. Проверьте папку модов.")
    } else if has(&["Pixel format not accelerated", "GLFW error 65542"]) {
        Some("Проблема с видеодрайвером. Обновите драйвер видеокарты.")
    } else {
        None
    }
}

/// Текст ошибки для упавшей игры.
pub fn crash_message(gdir: &Path, code: Option<i32>) -> String {
    let game_log = gdir.join("nova_game.log");
    let mut all = sys::tail_lines(&game_log, 300);
    if all.trim().is_empty() {
        all = sys::tail_lines(&gdir.join("logs").join("latest.log"), 300);
    }
    let code = code.map(|c| c.to_string()).unwrap_or_else(|| "?".to_string());
    let lines: Vec<&str> = all.lines().collect();
    let tail = lines[lines.len().saturating_sub(12)..].join("\n");
    let why = crash_hint(&all).map(|h| format!("{h}\n\n")).unwrap_or_default();
    format!("Игра закрылась с ошибкой (код {code}).\n\n{why}{tail}\n\nПолный лог: {}", game_log.display())
}

/// Несколько секунд следим за только что запущенной игрой: если она сразу упала (плохие аргументы
/// Java, сломанная установка), возвращаем причину из лога, а не молча закрываем лаунчер.
fn watch_start(child: &mut std::process::Child, gdir: &Path, secs: u64) -> Result<()> {
    let t0 = Instant::now();
    while t0.elapsed() < Duration::from_secs(secs) {
        if let Ok(Some(st)) = child.try_wait() {
            if !st.success() {
                sys::log(&format!("Игра сразу закрылась, код {:?}", st.code()));
                bail!(crash_message(gdir, st.code()));
            }
            break;
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    Ok(())
}

// ---------------------------------------------------------------- аккаунты

fn random_hex() -> String {
    let mut h = Sha1::new();
    h.update(format!("{:?}{}", std::time::SystemTime::now(), std::process::id()).as_bytes());
    hex(&h.finalize()[..16])
}

pub fn ely_login(login: &str, password: &str, cfg: &mut Config) -> Result<()> {
    let client = if cfg.ely_client.is_empty() { random_hex() } else { cfg.ely_client.clone() };
    let data = post_json(
        &format!("{ELY_AUTH}/auth/authenticate"),
        &json!({
            "username": login,
            "password": password,
            "clientToken": client,
            "requestUser": true
        }),
    )?;
    let prof = &data["selectedProfile"];
    match (data["accessToken"].as_str(), prof["name"].as_str(), prof["id"].as_str()) {
        (Some(t), Some(n), Some(i)) => {
            cfg.ely_client = client;
            cfg.ely_token = t.to_string();
            cfg.ely_name = n.to_string();
            cfg.ely_uuid = i.to_string();
            save_cfg(cfg);
            Ok(())
        }
        _ => bail!("У этого аккаунта Ely.by нет профиля Minecraft"),
    }
}

pub fn ely_refresh(cfg: &mut Config) -> Result<()> {
    let data = post_json(
        &format!("{ELY_AUTH}/auth/refresh"),
        &json!({"accessToken": cfg.ely_token, "clientToken": cfg.ely_client}),
    )?;
    if let Some(t) = data["accessToken"].as_str() {
        cfg.ely_token = t.to_string();
        save_cfg(cfg);
    }
    Ok(())
}

fn ensure_injector() -> Result<PathBuf> {
    let path = mc_dir().join("authlib-injector.jar");
    if path.exists() {
        return Ok(path);
    }
    let info = get_json("https://authlib-injector.yushi.moe/artifact/latest.json")?;
    let url = info["download_url"].as_str().ok_or_else(|| anyhow!("Нет ссылки на authlib-injector"))?;
    let bytes = get_bytes(url)?;
    match info["checksums"]["sha256"].as_str() {
        Some(want) => {
            if !hex(&Sha256::digest(&bytes)).eq_ignore_ascii_case(want) {
                bail!("Контрольная сумма authlib-injector не совпала");
            }
        }
        None => sys::log("authlib-injector: sha256 не указан, проверка пропущена"),
    }
    let tmp = path.with_extension("part");
    fs::write(&tmp, &bytes)?;
    fs::rename(&tmp, &path)?;
    Ok(path)
}

pub fn nick_ok(n: &str) -> bool {
    (3..=16).contains(&n.len()) && n.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

pub fn offline_uuid(name: &str) -> String {
    let mut h = md5::compute(format!("OfflinePlayer:{name}").as_bytes()).0;
    h[6] = (h[6] & 0x0f) | 0x30;
    h[8] = (h[8] & 0x3f) | 0x80;
    let s = hex(&h);
    format!("{}-{}-{}-{}-{}", &s[0..8], &s[8..12], &s[12..16], &s[16..20], &s[20..32])
}

/// Лицо скина с Ely.by: 32x32 RGBA.
pub fn fetch_avatar(name: &str) -> Option<Vec<u8>> {
    let bytes = get_bytes(&format!("https://skinsystem.ely.by/skins/{name}.png")).ok()?;
    let img = image::load_from_memory(&bytes).ok()?.to_rgba8();
    if img.width() < 16 || img.height() < 16 {
        return None;
    }
    let mut out = Vec::with_capacity(32 * 32 * 4);
    for y in 0..32u32 {
        for x in 0..32u32 {
            let px = img.get_pixel(8 + x / 4, 8 + y / 4);
            out.extend_from_slice(&px.0);
        }
    }
    Some(out)
}

// ---------------------------------------------------------------- память, флаги, настройки игры

/// (мин, макс разумного объёма игре в МБ, всего ОЗУ в МБ)
pub fn ram_advice() -> (u32, u32, u32) {
    let total = sys::ram_info().map(|r| r.0 as u32).unwrap_or(4096);
    let (lo, hi) = if total <= 4500 {
        (2560, 3072)
    } else if total <= 6500 {
        (3072, 4096)
    } else if total <= 9000 {
        (4096, 5120)
    } else {
        (4096, 6144)
    };
    (lo, hi, total)
}

/// При первом запуске игре даётся 2 ГБ; дальше действует то, что выбрано в настройках.
pub fn default_ram() -> u32 {
    2048
}

fn jvm_flags() -> Vec<String> {
    let cpus = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4);
    let par = (cpus / 2).clamp(2, 8);
    vec![
        "-XX:+UseG1GC".to_string(),
        "-XX:+UnlockExperimentalVMOptions".to_string(),
        "-XX:G1NewSizePercent=20".to_string(),
        "-XX:G1ReservePercent=20".to_string(),
        "-XX:MaxGCPauseMillis=30".to_string(),
        "-XX:+DisableExplicitGC".to_string(),
        format!("-XX:ParallelGCThreads={par}"),
        format!("-XX:ConcGCThreads={}", (par / 4).max(1)),
        "-Djava.net.preferIPv4Stack=true".to_string(),
    ]
}

pub fn split_args(s: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut quote: Option<char> = None;
    let mut has = false;
    for c in s.chars() {
        match quote {
            Some(q) => {
                if c == q {
                    quote = None;
                } else {
                    cur.push(c);
                }
            }
            None => {
                if c == '"' || c == '\'' {
                    quote = Some(c);
                    has = true;
                } else if c.is_whitespace() {
                    if has || !cur.is_empty() {
                        out.push(std::mem::take(&mut cur));
                        has = false;
                    }
                } else {
                    cur.push(c);
                }
            }
        }
    }
    if has || !cur.is_empty() {
        out.push(cur);
    }
    out
}

/// Корни, где лежат logs и crash-reports: сам .minecraft и все инстансы.
fn log_roots() -> Vec<PathBuf> {
    let mut v = vec![mc_dir()];
    if let Ok(rd) = fs::read_dir(mc_dir().join("instances")) {
        for e in rd.flatten() {
            if e.path().is_dir() {
                v.push(e.path());
            }
        }
    }
    v
}

fn walk_size(p: &Path) -> u64 {
    let mut total = 0;
    if let Ok(rd) = fs::read_dir(p) {
        for e in rd.flatten() {
            let path = e.path();
            if path.is_dir() {
                total += walk_size(&path);
            } else if let Ok(m) = e.metadata() {
                total += m.len();
            }
        }
    }
    total
}

pub fn dir_size(sub: &str) -> u64 {
    log_roots().iter().map(|r| walk_size(&r.join(sub))).sum()
}

pub fn clear_logs() {
    for root in log_roots() {
        for d in ["logs", "crash-reports"] {
            let p = root.join(d);
            if p.exists() {
                let _ = fs::remove_dir_all(&p);
                let _ = fs::create_dir_all(&p);
            }
        }
    }
}

// ---------------------------------------------------------------- тесты

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn offline_uuid_is_like_java() {
        // UUID.nameUUIDFromBytes("OfflinePlayer:Notch") в Java
        assert_eq!(offline_uuid("Notch"), "b50ad385-829d-3141-a216-7e7d7539ba7f");
    }

    #[test]
    fn split_args_handles_quotes() {
        assert_eq!(split_args(r#"-Xss1M "-Dname=a b" -Dx='c d'"#), vec!["-Xss1M", "-Dname=a b", "-Dx=c d"]);
        assert!(split_args("   ").is_empty());
    }

    #[test]
    fn maven_names() {
        assert_eq!(
            maven_path("net.fabricmc:fabric-loader:0.15.0").as_deref(),
            Some("net/fabricmc/fabric-loader/0.15.0/fabric-loader-0.15.0.jar")
        );
        assert_eq!(
            maven_path("org.lwjgl:lwjgl:3.3.3:natives-windows").as_deref(),
            Some("org/lwjgl/lwjgl/3.3.3/lwjgl-3.3.3-natives-windows.jar")
        );
        assert_eq!(dedupe_key("a.b:c:1.0"), "a.b:c:");
    }

    #[test]
    fn merge_puts_child_libs_first() {
        let parent = json!({"libraries":[{"name":"p:p:1"}], "mainClass":"A", "arguments":{"game":["--a"],"jvm":["-x"]}});
        let child = json!({"libraries":[{"name":"c:c:1"}], "mainClass":"B", "inheritsFrom":"1.20.1", "arguments":{"game":["--b"]}});
        let m = merge(parent, child);
        assert_eq!(m["libraries"][0]["name"], "c:c:1");
        assert_eq!(m["libraries"][1]["name"], "p:p:1");
        assert_eq!(m["mainClass"], "B");
        assert_eq!(m["arguments"]["game"], json!(["--a", "--b"]));
        assert!(m.get("inheritsFrom").is_none());
    }

    #[test]
    fn need_checks_size_and_hash() {
        let path = std::env::temp_dir().join("nova_test_need.bin");
        fs::write(&path, b"hello").unwrap();
        let good = "aaf4c61ddcc5e8a2dabede0f3b482cd9aea9434d"; // sha1("hello")
        let job = |sha1: Option<&str>, size: Option<u64>| Job {
            url: String::new(),
            path: path.clone(),
            sha1: sha1.map(String::from),
            size,
        };
        assert!(!need(&job(Some(good), Some(5))));
        assert!(need(&job(Some("0000000000000000000000000000000000000000"), Some(5)))); // тот же размер, другой хеш
        assert!(need(&job(Some(good), Some(6))));
        assert!(need(&job(None, Some(9))));
        let _ = fs::remove_file(&path);
        assert!(need(&job(None, None))); // файла нет
    }

    #[cfg(unix)]
    fn fake_java(dir: &Path, body: &str) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let p = dir.join("fake_java.sh");
        fs::write(&p, format!("#!/bin/sh\n{body}\n")).unwrap();
        fs::set_permissions(&p, fs::Permissions::from_mode(0o755)).unwrap();
        p
    }

    #[cfg(unix)]
    #[test]
    fn early_crash_is_reported_with_log_tail() {
        let dir = std::env::temp_dir().join("nova_test_crash");
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let java = fake_java(&dir, "echo 'boom: bad JVM option' >&2\nexit 3");
        let mut child = spawn_game(&java, &[], &dir, 0).unwrap();
        let err = watch_start(&mut child, &dir, 5).unwrap_err().to_string();
        assert!(err.contains("код 3"), "{err}");
        assert!(err.contains("boom: bad JVM option"), "{err}");
        let _ = fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn running_game_is_not_an_error() {
        let dir = std::env::temp_dir().join("nova_test_ok");
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let java = fake_java(&dir, "sleep 3");
        let mut child = spawn_game(&java, &[], &dir, 0).unwrap();
        assert!(watch_start(&mut child, &dir, 1).is_ok());
        let _ = child.kill();
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn common_files_are_copied_once_and_kept() {
        let mc = std::env::temp_dir().join("nova_test_adopt");
        let _ = fs::remove_dir_all(&mc);
        fs::create_dir_all(mc.join("saves/World")).unwrap();
        fs::write(mc.join("saves/World/level.dat"), b"x").unwrap();
        fs::write(mc.join("options.txt"), b"o").unwrap();
        adopt_common_files(&mc, "1.20.1", "Fabric").unwrap();
        let inst = instance_dir(&mc, "1.20.1", "Fabric");
        assert!(inst.join("saves/World/level.dat").exists());
        assert!(inst.join("options.txt").exists());
        assert!(mc.join("saves/World/level.dat").exists(), "оригинал на месте");
        fs::write(inst.join("options.txt"), b"new").unwrap();
        adopt_common_files(&mc, "1.20.1", "Fabric").unwrap();
        assert_eq!(fs::read(inst.join("options.txt")).unwrap(), b"new");
        let _ = fs::remove_dir_all(&mc);
    }

}
