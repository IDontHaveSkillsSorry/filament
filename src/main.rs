#![cfg_attr(not(test), windows_subsystem = "windows")]
mod admin;
mod bus;
mod devices;
mod model;
mod universal;

use devices::{Driver, Res};
use model::*;
use serde::Serialize;
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime};
use tauri::menu::{Menu, MenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Manager, RunEvent, State, WebviewUrl, WebviewWindow, WebviewWindowBuilder};

enum Msg { Apply(Vec<Option<Look>>, u8), Quit }
type Errors = Arc<Mutex<BTreeMap<String, String>>>;

struct Worker { tx: Sender<Msg>, ids: Vec<String>, join: JoinHandle<()> }

struct App {
    elements: Mutex<Vec<ElementInfo>>,
    taken: Mutex<universal::Taken>,
    bridge: Mutex<String>,
    openrgb: Mutex<universal::Bridge>,
    scanning: Mutex<()>,
    stopped: AtomicBool,
    admin_start: AtomicBool,
    workers: Mutex<Vec<Worker>>,
    config: Mutex<Config>,
    errors: Errors,
    path: PathBuf,
}

fn work(mut d: Box<dyn Driver>, name: String, rx: Receiver<Msg>, errors: Errors) {
    let start = Instant::now();
    let mut state: Option<(Vec<Option<Look>>, u8)> = None;
    let mut wait: Option<Duration> = None;
    let mut broken = false;
    loop {
        let before = SystemTime::now();
        // Rien a gerer : le thread dort sans jamais se reveiller.
        let msg = match wait {
            None => rx.recv().map_err(|_| RecvTimeoutError::Disconnected),
            Some(w) => rx.recv_timeout(w),
        };
        let mut fresh = false;
        match msg {
            Ok(Msg::Quit) | Err(RecvTimeoutError::Disconnected) => { d.release(); return; }
            Ok(Msg::Apply(l, n)) => {
                state = Some((l, n));
                std::thread::sleep(d.debounce());
                while let Ok(m) = rx.try_recv() {
                    match m { Msg::Apply(l, n) => state = Some((l, n)), Msg::Quit => { d.release(); return; } }
                }
                fresh = true;
            }
            Err(RecvTimeoutError::Timeout) => {
                // Un ecart anormal signale une sortie de veille.
                let slept = before.elapsed().unwrap_or_default() > wait.unwrap_or_default() + Duration::from_secs(10);
                broken |= slept;
            }
        }
        let Some((looks, leds)) = &state else { continue };
        let managed = looks.iter().any(Option::is_some);
        let run = |d: &mut Box<dyn Driver>| -> Res<Duration> {
            if broken { d.reconnect()?; }
            if fresh || broken { d.apply(looks, *leds)?; }
            d.tick(start.elapsed().as_secs_f32())
        };
        match run(&mut d) {
            Ok(next) => {
                if fresh || broken { errors.lock().unwrap().remove(&name); }
                broken = false;
                wait = managed.then_some(next);
            }
            Err(e) => {
                errors.lock().unwrap().insert(name.clone(), e);
                broken = true;
                wait = managed.then_some(Duration::from_secs(3));
            }
        }
    }
}

fn absent(e: &str) -> bool { ["Appareil introuvable", "pilote NVIDIA introuvable", "modèle non pris en charge", "aucune barrette"].iter().any(|a| e.contains(a)) }

impl App {
    fn new(path: PathBuf) -> Self {
        let config: Config = std::fs::read(&path).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        let app = App {
            elements: Default::default(), taken: Default::default(), bridge: Default::default(), openrgb: Default::default(), scanning: Default::default(), stopped: AtomicBool::new(false),
            admin_start: AtomicBool::new(admin::registered()),
            workers: Default::default(), config: Mutex::new(config), errors: Default::default(), path,
        };
        fn boxed<D: Driver + 'static>(r: Res<D>) -> Res<Box<dyn Driver>> { r.map(|d| Box::new(d) as Box<dyn Driver>) }
        for (name, r) in [
            ("MSI B550-A PRO", boxed(devices::Msi::new())),
            ("RTX 3060", boxed(bus::Gpu::new())),
            ("RAM Corsair", boxed(bus::Ram::new())),
            ("Apex Pro TKL", boxed(devices::Apex::new())),
        ] {
            match r {
                Ok(d) => {
                    let mut t = app.taken.lock().unwrap();
                    t.gpu |= name == "RTX 3060";
                    t.ram |= name == "RAM Corsair";
                    drop(t);
                    app.add(d);
                }
                // Un modele absent n'est pas une panne.
                Err(e) => if !absent(&e) { app.errors.lock().unwrap().insert(name.into(), e); },
            }
        }
        for d in devices::Corsair::all() { app.add(Box::new(d)); }
        for d in devices::Logitech::all() { app.add(Box::new(d)); }
        app
    }
    /// Ajoute un appareil et son thread ; ignore ce qui est deja connu.
    fn add(&self, d: Box<dyn Driver>) -> bool {
        let els = d.elements();
        let mut workers = self.workers.lock().unwrap();
        let mut known = self.elements.lock().unwrap();
        if self.stopped.load(Ordering::SeqCst) || els.is_empty() || els.iter().any(|e| known.iter().any(|k| k.id == e.id)) { return false; }
        if let Some(u) = d.usb() { self.taken.lock().unwrap().hid.push(u); }
        let ids: Vec<String> = els.iter().map(|e| e.id.clone()).collect();
        let twins = known.iter().filter(|k| k.device == els[0].device).count();
        let name = if twins == 0 { els[0].device.clone() } else { format!("{} ({})", els[0].device, twins + 1) };
        known.extend(els);
        let (tx, rx) = channel();
        let e = self.errors.clone();
        let join = std::thread::spawn(move || work(d, name, rx, e));
        workers.push(Worker { tx, ids, join });
        true
    }
    /// Cherche les appareils, en laissant a OpenRGB le temps de demarrer si Filament vient de le lancer.
    fn search(&self) {
        for _ in 0..14 {
            if !self.scan() || self.stopped.load(Ordering::SeqCst) { return; }
            std::thread::sleep(Duration::from_millis(1500));
        }
    }
    /// Lance OpenRGB si l'utilisateur l'a demande. Vrai s'il tourne par nos soins.
    fn ensure_openrgb(&self) -> Res<bool> {
        let mut b = self.openrgb.lock().unwrap();
        if b.running() { return Ok(true); }
        if self.stopped.load(Ordering::SeqCst) || !self.config.lock().unwrap().openrgb { return Ok(false); }
        let Some(exe) = universal::installed() else { return Ok(false) };
        b.start(&exe).map(|_| true).map_err(|e| format!("démarrage impossible : {e}"))
    }
    /// Rend leur eclairage aux appareils d'OpenRGB, puis arrete celui que Filament a lance.
    fn close_openrgb(&self) {
        let _one = self.scanning.lock().unwrap();
        let mut b = self.openrgb.lock().unwrap();
        if !b.running() { return; }
        let mut workers = self.workers.lock().unwrap();
        let (gone, keep): (Vec<_>, Vec<_>) = workers.drain(..).partition(|w| w.ids.iter().any(|i| i.starts_with("orgb|")));
        *workers = keep;
        drop(workers);
        for w in gone { let _ = w.tx.send(Msg::Quit); let _ = w.join.join(); }
        self.elements.lock().unwrap().retain(|e| !e.id.starts_with("orgb|"));
        std::thread::sleep(Duration::from_millis(500)); // le temps d'appliquer les dernieres commandes
        b.stop();
        self.bridge.lock().unwrap().clear();
    }
    /// Cherche les appareils des voies universelles sans modifier d'eclairage. Vrai si OpenRGB demarre encore.
    fn scan(&self) -> bool {
        let _one = self.scanning.lock().unwrap();
        let mut found = false;
        let lamps = universal::lamp_arrays(&self.taken.lock().unwrap());
        for d in lamps { found |= self.add(Box::new(d)); }
        let mut pending = false;
        let r = universal::OpenRgb::all(universal::OpenRgb::LOCAL);
        let status = match r {
            Ok(v) => {
                let n = v.len();
                pending = n == 0 && self.openrgb.lock().unwrap().running();
                for d in v {
                    if !d.is_taken(&self.taken.lock().unwrap()) { found |= self.add(Box::new(d)); }
                }
                format!("connecté, {n} appareil{} reconnu{0}.", if n > 1 { "s" } else { "" })
            }
            Err(e) if e.contains("introuvable") => match self.ensure_openrgb() {
                Ok(true) => { pending = true; "démarrage en cours.".into() }
                Ok(false) => String::new(),
                Err(e) => e,
            },
            Err(e) => e,
        };
        *self.bridge.lock().unwrap() = status;
        if found { self.push(); }
        pending
    }
    fn push(&self) {
        let c = self.config.lock().unwrap();
        for w in self.workers.lock().unwrap().iter() {
            let _ = w.tx.send(Msg::Apply(w.ids.iter().map(|i| c.effective(i)).collect(), c.corsair_leds));
        }
    }
    fn save(&self) -> Res<()> {
        let b = serde_json::to_vec_pretty(&*self.config.lock().unwrap()).map_err(|e| e.to_string())?;
        if let Some(p) = self.path.parent() { std::fs::create_dir_all(p).map_err(|e| e.to_string())?; }
        let tmp = self.path.with_extension("tmp");
        std::fs::write(&tmp, b).and_then(|_| std::fs::rename(&tmp, &self.path)).map_err(|e| e.to_string())
    }
    fn stop(&self) {
        self.stopped.store(true, Ordering::SeqCst);
        self.close_openrgb();
        for w in self.workers.lock().unwrap().drain(..) {
            let _ = w.tx.send(Msg::Quit);
            let _ = w.join.join();
        }
    }
}

const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
/// Liste du Gestionnaire des taches : Windows y note les programmes que l'utilisateur a desactives.
const APPROVED: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run";
fn user_key() -> winreg::RegKey { winreg::RegKey::predef(winreg::enums::HKEY_CURRENT_USER) }
fn autostart() -> bool { starts(&user_key()) }

/// Vrai si Windows lancera vraiment Filament. Un premier octet impair veut dire desactive.
fn starts(root: &winreg::RegKey) -> bool {
    let blocked = root.open_subkey(APPROVED).and_then(|k| k.get_raw_value("Filament")).is_ok_and(|v| v.bytes.first().is_some_and(|b| b & 1 == 1));
    !blocked && root.open_subkey(RUN).and_then(|k| k.get_value::<String, _>("Filament")).is_ok()
}

/// Inscrit ou retire Filament, et efface un ancien blocage de Windows.
fn register(root: &winreg::RegKey, command: Option<&str>) -> std::io::Result<()> {
    let gone = |r: std::io::Result<()>| match r { Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()), r => r };
    let (k, _) = root.create_subkey(RUN)?;
    match command { Some(c) => k.set_value("Filament", &c)?, None => gone(k.delete_value("Filament"))? }
    gone(root.open_subkey_with_flags(APPROVED, winreg::enums::KEY_SET_VALUE).and_then(|k| k.delete_value("Filament")))
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Snapshot { bridge: String, openrgb_installed: bool, elements: Vec<ElementInfo>, config: Config, autostart: bool, admin: bool, admin_start: bool, errors: BTreeMap<String, String> }

#[tauri::command]
fn snapshot(app: State<App>) -> Snapshot {
    Snapshot { bridge: app.bridge.lock().unwrap().clone(), openrgb_installed: universal::installed().is_some(), elements: app.elements.lock().unwrap().clone(), config: app.config.lock().unwrap().clone(), autostart: autostart(), admin: bus::is_admin(), admin_start: app.admin_start.load(Ordering::SeqCst), errors: app.errors.lock().unwrap().clone() }
}

#[tauri::command]
fn errors(app: State<App>) -> BTreeMap<String, String> { app.errors.lock().unwrap().clone() }

/// Nombre d'elements connus : l'interface se recharge quand il change.
#[tauri::command]
fn count(app: State<App>) -> usize { app.elements.lock().unwrap().len() }

#[tauri::command]
async fn rescan(handle: AppHandle) -> Res<usize> {
    let app = handle.state::<App>();
    app.search();
    let n = app.elements.lock().unwrap().len();
    Ok(n)
}

/// Active ou coupe la prise en charge etendue. Rend le nombre d'elements.
#[tauri::command]
async fn set_openrgb(handle: AppHandle, on: bool) -> Res<usize> {
    let app = handle.state::<App>();
    app.config.lock().unwrap().openrgb = on;
    app.save()?;
    if on { app.search(); } else { app.close_openrgb(); }
    let n = app.elements.lock().unwrap().len();
    Ok(n)
}

#[tauri::command]
fn get_openrgb() -> Res<()> { bus::open_page("https://openrgb.org/releases.html") }

#[tauri::command]
fn update(app: State<App>, config: Config, save: bool) -> Res<()> {
    {
        let mut c = app.config.lock().unwrap();
        c.power = config.power;
        c.corsair_leds = config.corsair_leds.clamp(1, 204);
        for (k, v) in config.looks {
            if app.elements.lock().unwrap().iter().any(|e| e.id == k) { c.looks.insert(k, v.sane()); }
        }
    }
    app.push();
    if save { app.save()?; }
    Ok(())
}

#[tauri::command]
fn set_autostart(app: State<App>, on: bool) -> Res<()> { write_autostart(on, app.admin_start.load(Ordering::SeqCst)) }

/// En mode administrateur, Windows lance la copie de Program Files, qui passe la main a la tache.
fn write_autostart(on: bool, admin_start: bool) -> Res<()> {
    let command = if on {
        let exe = if admin_start { admin::installed_exe()? } else { std::env::current_exe().map_err(|e| e.to_string())? };
        Some(format!("\"{}\" --hidden", exe.display()))
    } else { None };
    register(&user_key(), command.as_deref()).map_err(|e| e.to_string())
}

#[tauri::command]
async fn elevate(handle: AppHandle) -> Res<()> {
    bus::relaunch_as_admin()?;
    handle.state::<App>().stop();
    handle.exit(0);
    Ok(())
}

/// Toujours demarrer en administrateur. Vrai si Filament redemarre pour l'appliquer.
#[tauri::command]
async fn set_admin_start(handle: AppHandle, on: bool) -> Res<bool> {
    admin::set(on)?;
    let app = handle.state::<App>();
    app.admin_start.store(on, Ordering::SeqCst);
    if on && autostart() { write_autostart(true, true)?; }
    if !on || bus::is_admin() { return Ok(false); }
    admin::restart(&admin::installed_exe()?, &[])?;
    app.stop();
    handle.exit(0);
    Ok(true)
}

/// L'utilisateur a repondu a la proposition : elle ne reviendra pas.
#[tauri::command]
fn admin_asked(app: State<App>) -> Res<()> {
    app.config.lock().unwrap().admin_asked = true;
    app.save()
}

#[tauri::command]
fn ready(window: WebviewWindow) { let _ = window.show(); let _ = window.set_focus(); }

fn show(app: &AppHandle) {
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.unminimize();
        let _ = w.show();
        let _ = w.set_focus();
        return;
    }
    let app = app.clone();
    // La creation depuis un gestionnaire d'evenement bloquerait la boucle Windows.
    std::thread::spawn(move || {
        let _ = WebviewWindowBuilder::new(&app, "main", WebviewUrl::App("index.html".into()))
            .title("Filament")
            .inner_size(1120.0, 740.0)
            .min_inner_size(960.0, 660.0)
            .decorations(false)
            .center()
            .background_color(tauri::window::Color(16, 19, 20, 255))
            .visible(false)
            .build();
    });
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if let Some(code) = admin::helper(&args) { std::process::exit(code); }
    if let Some(pid) = args.iter().position(|a| a == "--after").and_then(|i| args.get(i + 1)?.parse().ok()) { bus::wait_for(pid); }
    if admin::hand_over(&args) { return; }
    admin::remember();
    let app = tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, _, _| {
            if !admin::replaced() { return show(app); }
            // Nouvelle version posee : elle prend le relais.
            let app = app.clone();
            std::thread::spawn(move || {
                if admin::installed_exe().and_then(|e| admin::restart(&e, &["--task"])).is_err() { return show(&app); }
                app.state::<App>().stop();
                app.exit(0);
            });
        }))
        .invoke_handler(tauri::generate_handler![snapshot, errors, count, rescan, set_openrgb, get_openrgb, update, set_autostart, set_admin_start, admin_asked, elevate, ready])
        .setup(|app| {
            let path = app.path().app_config_dir()?.join("config.json");
            let state = App::new(path);
            state.push();
            app.manage(state);
            // OpenRGB peut demarrer apres nous : quelques essais, puis plus aucun reveil.
            let h = app.handle().clone();
            std::thread::spawn(move || for wait in [0, 10, 20, 60] {
                std::thread::sleep(Duration::from_secs(wait));
                h.state::<App>().search();
            });
            let open = MenuItem::with_id(app, "open", "Ouvrir Filament", true, None::<&str>)?;
            let power = MenuItem::with_id(app, "power", "Allumer ou éteindre", true, None::<&str>)?;
            let quit = MenuItem::with_id(app, "quit", "Quitter", true, None::<&str>)?;
            TrayIconBuilder::new()
                .icon(app.default_window_icon().ok_or("icone absente")?.clone())
                .tooltip("Filament")
                .menu(&Menu::with_items(app, &[&open, &power, &quit])?)
                .show_menu_on_left_click(false)
                .on_menu_event(|app, e| match e.id.as_ref() {
                    "open" => show(app),
                    "power" => {
                        let s = app.state::<App>();
                        { let mut c = s.config.lock().unwrap(); c.power = !c.power; }
                        s.push();
                        let _ = s.save();
                    }
                    "quit" => { app.state::<App>().stop(); app.exit(0); }
                    _ => {}
                })
                .on_tray_icon_event(|t, e| {
                    if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = e { show(t.app_handle()); }
                })
                .build(app)?;
            if !std::env::args().any(|a| a == "--hidden") { show(app.handle()); }
            Ok(())
        })
        .build(tauri::generate_context!())
        .expect("demarrage impossible");
    // Fermer la fenetre detruit l'interface ; le moteur reste dans la zone de notification.
    app.run(|_, e| if let RunEvent::ExitRequested { code: None, api, .. } = e { api.prevent_exit(); });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn autostart_sees_and_lifts_a_windows_block() {
        let path = format!(r"Software\FilamentTest{}", std::process::id());
        let (root, _) = user_key().create_subkey(&path).unwrap();
        assert!(!starts(&root));
        register(&root, Some("\"f.exe\" --hidden")).unwrap();
        assert!(starts(&root));
        let (k, _) = root.create_subkey(APPROVED).unwrap();
        let mark = |b: u8| k.set_raw_value("Filament", &winreg::RegValue { bytes: vec![b, 0, 0, 0, 200, 103, 231, 173, 250, 149, 221, 1].into(), vtype: winreg::enums::REG_BINARY }).unwrap();
        mark(2);
        assert!(starts(&root)); // autorise par Windows
        mark(3);
        assert!(!starts(&root)); // desactive dans le Gestionnaire des taches
        register(&root, Some("\"f.exe\" --hidden")).unwrap();
        assert!(starts(&root));
        mark(3);
        register(&root, None).unwrap();
        register(&root, None).unwrap();
        assert!(!starts(&root) && k.get_raw_value("Filament").is_err());
        user_key().delete_subkey_all(&path).unwrap();
    }
}
