#![cfg_attr(not(test), windows_subsystem = "windows")]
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
    scanning: Mutex<()>,
    stopped: AtomicBool,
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
            elements: Default::default(), taken: Default::default(), bridge: Default::default(), scanning: Default::default(), stopped: AtomicBool::new(false),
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
    /// Cherche les appareils des voies universelles. Lecture seule : aucun eclairage n'est modifie.
    fn scan(&self) {
        let _one = self.scanning.lock().unwrap();
        let mut found = false;
        let lamps = universal::lamp_arrays(&self.taken.lock().unwrap());
        for d in lamps { found |= self.add(Box::new(d)); }
        let r = universal::OpenRgb::all(universal::OpenRgb::LOCAL);
        let status = match r {
            Ok(v) => {
                let n = v.len();
                for d in v {
                    if !d.is_taken(&self.taken.lock().unwrap()) { found |= self.add(Box::new(d)); }
                }
                format!("connecté, {n} appareil{} reconnu{0}.", if n > 1 { "s" } else { "" })
            }
            Err(e) if e.contains("introuvable") => String::new(),
            Err(e) => e,
        };
        *self.bridge.lock().unwrap() = status;
        if found { self.push(); }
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
        for w in self.workers.lock().unwrap().drain(..) {
            let _ = w.tx.send(Msg::Quit);
            let _ = w.join.join();
        }
    }
}

const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
fn autostart() -> bool {
    winreg::RegKey::predef(winreg::enums::HKEY_CURRENT_USER).open_subkey(RUN)
        .and_then(|k| k.get_value::<String, _>("Filament")).is_ok()
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Snapshot { bridge: String, elements: Vec<ElementInfo>, config: Config, autostart: bool, admin: bool, errors: BTreeMap<String, String> }

#[tauri::command]
fn snapshot(app: State<App>) -> Snapshot {
    Snapshot { bridge: app.bridge.lock().unwrap().clone(), elements: app.elements.lock().unwrap().clone(), config: app.config.lock().unwrap().clone(), autostart: autostart(), admin: bus::is_admin(), errors: app.errors.lock().unwrap().clone() }
}

#[tauri::command]
fn errors(app: State<App>) -> BTreeMap<String, String> { app.errors.lock().unwrap().clone() }

/// Nombre d'elements connus : l'interface se recharge quand il change.
#[tauri::command]
fn count(app: State<App>) -> usize { app.elements.lock().unwrap().len() }

#[tauri::command]
async fn rescan(handle: AppHandle) -> Res<usize> {
    let app = handle.state::<App>();
    app.scan();
    let n = app.elements.lock().unwrap().len();
    Ok(n)
}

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
fn set_autostart(on: bool) -> Res<()> {
    let (k, _) = winreg::RegKey::predef(winreg::enums::HKEY_CURRENT_USER).create_subkey(RUN).map_err(|e| e.to_string())?;
    if on {
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        k.set_value("Filament", &format!("\"{}\" --hidden", exe.display())).map_err(|e| e.to_string())
    } else if autostart() {
        k.delete_value("Filament").map_err(|e| e.to_string())
    } else { Ok(()) }
}

#[tauri::command]
async fn elevate(handle: AppHandle) -> Res<()> {
    bus::relaunch_as_admin()?;
    handle.state::<App>().stop();
    handle.exit(0);
    Ok(())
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
    if let Some(pid) = args.iter().position(|a| a == "--after").and_then(|i| args.get(i + 1)?.parse().ok()) { bus::wait_for(pid); }
    let app = tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, _, _| show(app)))
        .invoke_handler(tauri::generate_handler![snapshot, errors, count, rescan, update, set_autostart, elevate, ready])
        .setup(|app| {
            let path = app.path().app_config_dir()?.join("config.json");
            let state = App::new(path);
            state.push();
            app.manage(state);
            // OpenRGB peut demarrer apres nous : quelques essais, puis plus aucun reveil.
            let h = app.handle().clone();
            std::thread::spawn(move || for wait in [0, 10, 20, 60] {
                std::thread::sleep(Duration::from_secs(wait));
                h.state::<App>().scan();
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
