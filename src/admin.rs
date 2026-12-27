//! Demarrage en administrateur, avec accord de l'utilisateur.
//!
//! Deux taches planifiees, creees apres une seule invite Windows, lancent Filament avec les droits
//! administrateur sans redemander. Elles visent une copie dans Program Files : un programme ordinaire
//! ne peut pas la remplacer pour obtenir ces droits.
use crate::bus;
use crate::devices::Res;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;
use std::time::SystemTime;

const NO_WINDOW: u32 = 0x0800_0000;
const HELPER: &str = "--admin-start";

/// Que faire au lancement.
#[derive(Debug, PartialEq)]
pub enum Start { Here, Task { update: bool } }

/// `from_task` evite toute boucle si le compte n'a pas de droits administrateur.
/// A l'ouverture de session (`hidden`), aucune invite ne doit surgir.
fn decide(admin: bool, from_task: bool, hidden: bool, registered: bool, same: bool) -> Start {
    if admin || from_task || !registered { Start::Here } else { Start::Task { update: !same && !hidden } }
}

fn valid_sid(s: &str) -> bool {
    s.strip_prefix("S-1-").is_some_and(|r| r.split('-').all(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit())))
}

fn task_xml(exe: &Path, sid: &str, hidden: bool) -> String {
    let exe = exe.to_string_lossy().replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
    let args = if hidden { "--task --hidden" } else { "--task" };
    format!(r#"<?xml version="1.0" encoding="UTF-16"?>
<Task version="1.2" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">
  <RegistrationInfo><Description>Lance Filament en administrateur.</Description></RegistrationInfo>
  <Principals><Principal id="Author"><UserId>{sid}</UserId><LogonType>InteractiveToken</LogonType><RunLevel>HighestAvailable</RunLevel></Principal></Principals>
  <Settings>
    <MultipleInstancesPolicy>Parallel</MultipleInstancesPolicy>
    <DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>
    <StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>
    <ExecutionTimeLimit>PT0S</ExecutionTimeLimit>
    <Priority>5</Priority>
  </Settings>
  <Actions Context="Author"><Exec><Command>{exe}</Command><Arguments>{args}</Arguments></Exec></Actions>
</Task>
"#)
}

fn same(a: &Path, b: &Path) -> bool { matches!((std::fs::read(a), std::fs::read(b)), (Ok(a), Ok(b)) if a == b) }

/// Copie l'executable. Windows interdit d'ecraser un programme ouvert, mais permet de le renommer.
fn install(src: &Path, dst: &Path) -> Res<()> {
    let new = std::fs::read(src).map_err(|e| e.to_string())?;
    if same(src, dst) { return Ok(()); }
    if let Some(d) = dst.parent() { std::fs::create_dir_all(d).map_err(|e| e.to_string())?; }
    let old = dst.with_extension("old");
    let _ = std::fs::remove_file(&old);
    if dst.exists() { std::fs::rename(dst, &old).map_err(|e| e.to_string())?; }
    if let Err(e) = std::fs::write(dst, new) {
        let _ = std::fs::remove_file(dst);
        let _ = std::fs::rename(&old, dst);
        return Err(e.to_string());
    }
    let _ = std::fs::remove_file(&old);
    Ok(())
}

/// Copie protegee. Le chemin vient du registre de la machine, pas de l'environnement de l'utilisateur.
pub fn installed_exe() -> Res<PathBuf> {
    winreg::RegKey::predef(winreg::enums::HKEY_LOCAL_MACHINE).open_subkey(r"SOFTWARE\Microsoft\Windows\CurrentVersion")
        .and_then(|k| k.get_value::<String, _>("ProgramFilesDir"))
        .map(|d| PathBuf::from(d).join("Filament").join("Filament.exe")).map_err(|e| e.to_string())
}

fn system(tool: &str, args: &[&str]) -> Res<String> {
    let o = Command::new(bus::system_dir().join(tool)).args(args).creation_flags(NO_WINDOW).output().map_err(|e| e.to_string())?;
    if o.status.success() { Ok(String::from_utf8_lossy(&o.stdout).into_owned()) } else { Err(format!("{tool} a échoué")) }
}

fn user_sid() -> Res<String> {
    let out = system("whoami.exe", &["/user", "/fo", "csv", "/nh"])?;
    out.trim().rsplit('"').nth(1).filter(|s| valid_sid(s)).map(String::from).ok_or_else(|| "compte Windows non identifié".into())
}

fn task(sid: &str, hidden: bool) -> String { format!(r"\Filament\{}-{sid}", if hidden { "demarrage" } else { "ouverture" }) }

pub fn registered() -> bool {
    installed_exe().is_ok_and(|e| e.is_file())
        && user_sid().is_ok_and(|s| [false, true].iter().all(|h| system("schtasks.exe", &["/query", "/tn", &task(&s, *h)]).is_ok()))
}

/// Travail reserve a l'administrateur : pose la copie et les taches, ou retire les taches.
fn apply(on: bool, sid: &str) -> Res<()> {
    if !valid_sid(sid) { return Err("compte Windows non valide".into()); }
    let exe = installed_exe()?;
    if on { install(&std::env::current_exe().map_err(|e| e.to_string())?, &exe)?; }
    for hidden in [false, true] {
        let name = task(sid, hidden);
        if on {
            let file = exe.with_file_name("tache.xml");
            let utf16: Vec<u8> = [0xFEFF].into_iter().chain(task_xml(&exe, sid, hidden).encode_utf16()).flat_map(u16::to_le_bytes).collect();
            std::fs::write(&file, utf16).map_err(|e| e.to_string())?;
            let r = system("schtasks.exe", &["/create", "/tn", &name, "/xml", &file.to_string_lossy(), "/f"]);
            let _ = std::fs::remove_file(&file);
            r?;
        } else if system("schtasks.exe", &["/query", "/tn", &name]).is_ok() {
            system("schtasks.exe", &["/delete", "/tn", &name, "/f"])?;
        }
    }
    Ok(())
}

/// Active ou coupe le demarrage en administrateur. Windows demande l'accord si besoin.
pub fn set(on: bool) -> Res<()> {
    let sid = user_sid()?;
    if bus::is_admin() { apply(on, &sid)?; remember(); return Ok(()); }
    match bus::run_as_admin(&format!("{HELPER} {} {sid}", if on { "on" } else { "off" }))? {
        0 => Ok(()),
        _ => Err("Windows n'a pas enregistré le réglage".into()),
    }
}

/// Si ce processus est l'assistant lance par `set`, fait son travail et rend le code de sortie.
pub fn helper(args: &[String]) -> Option<i32> {
    if args.get(1)? != HELPER { return None; }
    let on = match args.get(2).map(String::as_str) { Some("on") => true, Some("off") => false, _ => return Some(2) };
    Some(args.get(3).map_or(2, |sid| apply(on, sid).is_err() as i32))
}

/// Passe la main a la tache administrateur. Vrai si ce processus n'a plus rien a faire.
pub fn hand_over(args: &[String]) -> bool {
    let has = |f: &str| args.iter().any(|a| a == f);
    let (admin, from_task, hidden) = (bus::is_admin(), has("--task"), has("--hidden"));
    if admin || from_task || !registered() { return false; }
    let current = std::env::current_exe().is_ok_and(|me| installed_exe().is_ok_and(|e| same(&me, &e)));
    let Start::Task { update } = decide(admin, from_task, hidden, true, current) else { return false };
    // Mise a jour refusee : la version deja autorisee s'ouvre.
    if update { let _ = set(true); }
    user_sid().and_then(|s| system("schtasks.exe", &["/run", "/tn", &task(&s, hidden)])).is_ok()
}

static STAMP: Mutex<Option<SystemTime>> = Mutex::new(None);
fn stamp() -> Option<SystemTime> { installed_exe().ok()?.metadata().ok()?.modified().ok() }
/// Retient la version de la copie au demarrage.
pub fn remember() { *STAMP.lock().unwrap() = stamp(); }
/// La copie a ete mise a jour depuis : l'instance en cours doit laisser la place.
pub fn replaced() -> bool { bus::is_admin() && stamp().is_some_and(|s| Some(s) != *STAMP.lock().unwrap()) }

/// Relance `exe` une fois ce processus termine, avec les memes droits.
pub fn restart(exe: &Path, args: &[&str]) -> Res<()> {
    Command::new(exe).args(["--after", &std::process::id().to_string()]).args(args).spawn().map(|_| ()).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    const SID: &str = "S-1-5-21-1-2-3-1001";

    #[test]
    fn ordinary_start_goes_through_the_task() {
        assert_eq!(decide(false, false, true, true, true), Start::Task { update: false });
        assert_eq!(decide(false, false, false, true, true), Start::Task { update: false });
    }
    #[test]
    fn never_loops_nor_leaves_without_consent() {
        assert_eq!(decide(false, true, true, true, true), Start::Here); // compte sans droits administrateur
        assert_eq!(decide(true, false, false, true, true), Start::Here);
        assert_eq!(decide(false, false, false, false, false), Start::Here);
    }
    #[test]
    fn new_version_updates_the_copy_but_never_prompts_at_logon() {
        assert_eq!(decide(false, false, false, true, false), Start::Task { update: true });
        assert_eq!(decide(false, false, true, true, false), Start::Task { update: false });
    }
    #[test]
    fn sid_cannot_carry_anything_else() {
        assert!(valid_sid(SID));
        for s in ["", "S-1-", "S-1-5-21</UserId>", "S-1-5 /x", "..\\S-1-5"] { assert!(!valid_sid(s), "{s}"); }
    }
    #[test]
    fn task_is_elevated_and_never_stopped_by_windows() {
        let x = task_xml(Path::new(r"C:\A & B\Filament.exe"), SID, true);
        for part in [
            "<RunLevel>HighestAvailable</RunLevel>", "<UserId>S-1-5-21-1-2-3-1001</UserId>",
            "<ExecutionTimeLimit>PT0S</ExecutionTimeLimit>", "<MultipleInstancesPolicy>Parallel</MultipleInstancesPolicy>",
            "<StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>", "<DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>",
            r"<Command>C:\A &amp; B\Filament.exe</Command>", "<Arguments>--task --hidden</Arguments>",
        ] { assert!(x.contains(part), "{part}"); }
        assert!(task_xml(Path::new("f.exe"), SID, false).contains("<Arguments>--task</Arguments>"));
    }
    #[test]
    fn install_replaces_the_copy() {
        let d: PathBuf = std::env::temp_dir().join(format!("filament-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let (src, dst) = (d.join("new.exe"), d.join("app").join("Filament.exe"));
        for v in ["v1", "v2", "v3"] {
            std::fs::write(&src, v).unwrap();
            install(&src, &dst).unwrap();
            assert_eq!(std::fs::read_to_string(&dst).unwrap(), v);
        }
        install(&dst, &dst).unwrap();
        assert_eq!(std::fs::read_to_string(&dst).unwrap(), "v3");
        assert!(install(&d.join("absent.exe"), &dst).is_err());
        assert_eq!(std::fs::read_to_string(&dst).unwrap(), "v3");
        std::fs::remove_dir_all(&d).unwrap();
    }
}
