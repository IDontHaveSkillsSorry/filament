//! Elements relies a un bus interne : carte graphique MSI (via le pilote NVIDIA)
//! et RAM Corsair Vengeance RGB PRO (via PawnIO, droits administrateur requis).
use crate::devices::{el, Driver, Res, IDLE};
use crate::model::*;
use std::ffi::{c_char, c_void};
use std::time::Duration;

type Handle = *mut c_void;
#[link(name = "kernel32")]
extern "system" {
    fn LoadLibraryExW(name: *const u16, file: Handle, flags: u32) -> Handle;
    fn GetProcAddress(m: Handle, name: *const c_char) -> *mut c_void;
    fn CreateMutexW(sa: *const c_void, own: i32, name: *const u16) -> Handle;
    fn WaitForSingleObject(h: Handle, ms: u32) -> u32;
    fn ReleaseMutex(h: Handle) -> i32;
    fn CloseHandle(h: Handle) -> i32;
    fn GetSystemDirectoryW(buf: *mut u16, len: u32) -> u32;
    fn GetExitCodeProcess(h: Handle, code: *mut u32) -> i32;
    fn OpenProcess(access: u32, inherit: i32, pid: u32) -> Handle;
}
#[link(name = "shell32")]
extern "system" {
    fn IsUserAnAdmin() -> i32;
    fn ShellExecuteW(w: Handle, op: *const u16, file: *const u16, args: *const u16, dir: *const u16, show: i32) -> isize;
    fn ShellExecuteExW(info: *mut ShellInfo) -> i32;
}
#[repr(C)]
struct ShellInfo {
    size: u32, mask: u32, window: Handle, verb: *const u16, file: *const u16, args: *const u16, dir: *const u16, show: i32,
    inst: Handle, id_list: Handle, class: *const u16, key: Handle, hotkey: u32, icon: Handle, process: Handle,
}
fn wide(s: &str) -> Vec<u16> { s.encode_utf16().chain([0]).collect() }

pub fn is_admin() -> bool { unsafe { IsUserAnAdmin() != 0 } }

/// Ouvre une page dans le navigateur de l'utilisateur.
pub fn open_page(url: &str) -> Res<()> {
    let r = unsafe { ShellExecuteW(std::ptr::null_mut(), wide("open").as_ptr(), wide(url).as_ptr(), std::ptr::null(), std::ptr::null(), 1) };
    if r > 32 { Ok(()) } else { Err("aucun navigateur disponible".into()) }
}

/// Relance l'application avec les droits administrateur (invite Windows).
pub fn relaunch_as_admin() -> Res<()> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let args = format!("--after {}", std::process::id());
    let r = unsafe { ShellExecuteW(std::ptr::null_mut(), wide("runas").as_ptr(), wide(&exe.to_string_lossy()).as_ptr(), wide(&args).as_ptr(), std::ptr::null(), 1) };
    if r > 32 { Ok(()) } else { Err("autorisation Windows refusée".into()) }
}

/// Dossier systeme de Windows, sans passer par l'environnement de l'utilisateur.
pub fn system_dir() -> std::path::PathBuf {
    let mut b = [0u16; 260];
    let n = unsafe { GetSystemDirectoryW(b.as_mut_ptr(), b.len() as u32) } as usize;
    String::from_utf16_lossy(&b[..n.min(b.len())]).into()
}

/// Lance Filament en administrateur (invite Windows), attend sa fin et rend son code de sortie.
pub fn run_as_admin(args: &str) -> Res<u32> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let (verb, file, args) = (wide("runas"), wide(&exe.to_string_lossy()), wide(args));
    unsafe {
        let mut i: ShellInfo = std::mem::zeroed();
        i.size = std::mem::size_of::<ShellInfo>() as u32;
        i.mask = 0x40 | 0x100; // garder le processus, appel synchrone
        (i.verb, i.file, i.args) = (verb.as_ptr(), file.as_ptr(), args.as_ptr());
        if ShellExecuteExW(&mut i) == 0 || i.process.is_null() { return Err("autorisation Windows refusée".into()); }
        let mut code = 1;
        WaitForSingleObject(i.process, u32::MAX);
        GetExitCodeProcess(i.process, &mut code);
        CloseHandle(i.process);
        Ok(code)
    }
}

/// Attend la fin de l'instance precedente apres une relance.
pub fn wait_for(pid: u32) {
    unsafe {
        let h = OpenProcess(0x0010_0000, 0, pid);
        if !h.is_null() { WaitForSingleObject(h, 10_000); CloseHandle(h); }
    }
}

unsafe fn load(path: &str, flags: u32) -> Option<Handle> {
    let h = LoadLibraryExW(wide(path).as_ptr(), std::ptr::null_mut(), flags);
    (!h.is_null()).then_some(h)
}

// ---------------------------------------------------------------- carte graphique
#[repr(C)]
struct NvI2c {
    version: u32, display: u32, ddc: u8, addr: u8, reg: *mut u8, reg_len: u32, data: *mut u8, len: u32,
    speed: u32, speed_khz: u32, port: u8, port_set: u32,
}
type NvXfer = unsafe extern "C" fn(Handle, *mut NvI2c, *mut u32) -> i32;
type NvIds = unsafe extern "C" fn(Handle, *mut u32, *mut u32, *mut u32, *mut u32) -> i32;

const GPU_ADDR: u8 = 0x68;
const GPU_MODE: u8 = 0x22;
/// Registres relus au demarrage puis remis en place quand l'element est libere. Le mode vient en dernier.
const GPU_REGS: [u8; 6] = [0x36, 0x38, 0x30, 0x31, 0x32, GPU_MODE];

pub struct Gpu { gpu: Handle, read: NvXfer, write: NvXfer, original: [u8; 6], touched: bool }
unsafe impl Send for Gpu {}

/// Ecritures (registre, valeur) d'un reglage. Le registre d'enregistrement 0x3F n'est jamais utilise.
pub fn gpu_writes(l: &Look) -> Vec<(u8, u8)> {
    let mode = match l.effect { Effect::Off => 0x01, Effect::Breathing => 0x04, Effect::Blink => 0x02, Effect::Rainbow => 0x08, _ => 0x13 };
    let speed = [4, 2, 1][(l.speed as usize / 34).min(2)];
    let mut w = vec![(0x2E, 0), (0x36, (l.brightness + 10) / 20 * 20)];
    if mode != 0x13 && mode != 0x01 { w.push((0x38, speed)); }
    w.push((GPU_MODE, mode));
    w.extend([(0x30, l.color[0]), (0x31, l.color[1]), (0x32, l.color[2])]);
    w
}

impl Gpu {
    pub fn new() -> Res<Self> {
        unsafe {
            let m = load("nvapi64.dll", 0x800).ok_or("pilote NVIDIA introuvable")?;
            let q = GetProcAddress(m, c"nvapi_QueryInterface".as_ptr());
            if q.is_null() { return Err("pilote NVIDIA incompatible".into()); }
            let q: unsafe extern "C" fn(u32) -> *mut c_void = std::mem::transmute(q);
            let f = |id| { let p = q(id); if p.is_null() { Err("fonction NVIDIA absente".to_string()) } else { Ok(p) } };
            let init: unsafe extern "C" fn() -> i32 = std::mem::transmute(f(0x0150E828)?);
            let list: unsafe extern "C" fn(*mut Handle, *mut i32) -> i32 = std::mem::transmute(f(0xE5AC921F)?);
            let ids: NvIds = std::mem::transmute(f(0x2DDFB66E)?);
            let write: NvXfer = std::mem::transmute(f(0x283AC65A)?);
            let read: NvXfer = std::mem::transmute(f(0x4D7B0709)?);
            let (mut gpus, mut n) = ([std::ptr::null_mut(); 64], 0);
            if init() != 0 || list(gpus.as_mut_ptr(), &mut n) != 0 { return Err("carte graphique NVIDIA illisible".into()); }
            for &gpu in &gpus[..n.clamp(0, 64) as usize] {
                let (mut dev, mut sub, mut rev, mut ext) = (0, 0, 0, 0);
                // RTX 3060 LHR (2504) MSI Gaming X Trio (3903) uniquement.
                if ids(gpu, &mut dev, &mut sub, &mut rev, &mut ext) != 0 || dev != 0x2504_10DE || sub != 0x3903_1462 { continue; }
                let mut g = Gpu { gpu, read, write, original: [0; 6], touched: false };
                for (i, r) in GPU_REGS.iter().enumerate() { g.original[i] = g.get(*r)?; }
                return Ok(g);
            }
            Err("modèle non pris en charge".into())
        }
    }
    fn xfer(&self, f: NvXfer, mut reg: u8, val: &mut u8) -> i32 {
        let mut i = NvI2c {
            version: std::mem::size_of::<NvI2c>() as u32 | 3 << 16, display: 0, ddc: 0, addr: GPU_ADDR << 1, reg: &mut reg, reg_len: 1,
            data: val, len: 1, speed: 0xFFFF, speed_khz: 0, port: 1, port_set: 1,
        };
        let mut unknown = 0;
        unsafe { f(self.gpu, &mut i, &mut unknown) }
    }
    pub fn get(&self, reg: u8) -> Res<u8> {
        let mut v = 0;
        match self.xfer(self.read, reg, &mut v) { 0 => Ok(v), e => Err(format!("lecture refusée par la carte graphique ({e})")) }
    }
    fn set(&self, reg: u8, mut v: u8) -> Res<()> {
        let mut e = 0;
        for _ in 0..4 {
            e = self.xfer(self.write, reg, &mut v);
            if e == 0 { return Ok(()); }
        }
        Err(format!("écriture refusée par la carte graphique ({e})"))
    }
}

impl Driver for Gpu {
    fn elements(&self) -> Vec<ElementInfo> {
        vec![el("gpu", "RTX 3060", "GPU", &[Effect::Static, Effect::Breathing, Effect::Rainbow, Effect::Blink, Effect::Off])]
    }
    fn apply(&mut self, looks: &[Option<Look>], _: u8) -> Res<()> {
        if let Some(l) = &looks[0] {
            self.touched = true;
            for (r, v) in gpu_writes(l) { self.set(r, v)?; }
        } else if self.touched {
            for (r, v) in GPU_REGS.iter().zip(self.original) { self.set(*r, v)?; }
            self.touched = false;
        }
        Ok(())
    }
    fn reconnect(&mut self) -> Res<()> { Ok(()) }
    fn debounce(&self) -> Duration { Duration::from_millis(60) }
}

// ---------------------------------------------------------------- RAM
const RAM_LEDS: usize = 10;
const PAWNIO: &str = r"C:\Program Files\PawnIO\PawnIOLib.dll";
static PIIX4: &[u8] = include_bytes!("SmbusPIIX4.bin");

type PwOpen = unsafe extern "system" fn(*mut Handle) -> i32;
type PwLoad = unsafe extern "system" fn(Handle, *const u8, usize) -> i32;
type PwExec = unsafe extern "system" fn(Handle, *const c_char, *const u64, usize, *mut u64, usize, *mut usize) -> i32;
type PwClose = unsafe extern "system" fn(Handle) -> i32;

struct Smbus { h: Handle, exec: PwExec, close: PwClose, mutex: Handle }
unsafe impl Send for Smbus {}
impl Drop for Smbus { fn drop(&mut self) { unsafe { (self.close)(self.h); CloseHandle(self.mutex); } } }

/// Seules les adresses d'eclairage Corsair sont autorisees : jamais les puces SPD (0x50 a 0x57).
pub fn ram_address(a: u8) -> bool { (0x58..=0x5F).contains(&a) }

impl Smbus {
    fn open() -> Res<Self> {
        unsafe {
            if !std::path::Path::new(PAWNIO).exists() { return Err("nécessite le pilote PawnIO, qui n'est pas installé.".into()); }
            if !is_admin() { return Err("nécessite de lancer Filament en administrateur.".into()); }
            let m = load(PAWNIO, 0x100 | 0x800).ok_or("PawnIO ne se charge pas")?;
            let f = |n: &std::ffi::CStr| { let p = GetProcAddress(m, n.as_ptr()); if p.is_null() { Err("version de PawnIO incompatible".to_string()) } else { Ok(p) } };
            let open: PwOpen = std::mem::transmute(f(c"pawnio_open")?);
            let load: PwLoad = std::mem::transmute(f(c"pawnio_load")?);
            let exec: PwExec = std::mem::transmute(f(c"pawnio_execute")?);
            let close: PwClose = std::mem::transmute(f(c"pawnio_close")?);
            let mutex = CreateMutexW(std::ptr::null(), 0, wide(r"Global\Access_SMBUS.HTP.Method").as_ptr());
            if mutex.is_null() { return Err("verrou du bus mémoire indisponible".into()); }
            let mut h = std::ptr::null_mut();
            let r = open(&mut h);
            if r != 0 { CloseHandle(mutex); return Err(format!("PawnIO refuse l'accès ({r:#X})")); }
            let bus = Smbus { h, exec, close, mutex };
            let r = load(h, PIIX4.as_ptr(), PIIX4.len());
            if r != 0 { return Err(format!("module du bus mémoire refusé ({r:#X})")); }
            bus.call(c"ioctl_piix4_port_sel", &[0], &mut [0])?;
            Ok(bus)
        }
    }
    /// Le verrou est partage avec les autres logiciels de supervision (HWiNFO, CPU-Z...).
    fn call(&self, name: &std::ffi::CStr, input: &[u64], out: &mut [u64]) -> Res<()> {
        unsafe {
            let w = WaitForSingleObject(self.mutex, 1000);
            if w != 0 && w != 0x80 { return Err("bus mémoire occupé".into()); }
            let mut n = 0;
            let r = (self.exec)(self.h, name.as_ptr(), input.as_ptr(), input.len(), out.as_mut_ptr(), out.len(), &mut n);
            ReleaseMutex(self.mutex);
            if r == 0 { Ok(()) } else { Err(format!("la RAM ne répond pas ({r:#X})")) }
        }
    }
    fn xfer(&self, addr: u8, read: bool, cmd: u8, kind: u64, data: &[u8]) -> Res<u8> {
        if !ram_address(addr) { return Err("adresse mémoire interdite".into()); }
        let mut raw = [0u8; 40];
        raw[..data.len()].copy_from_slice(data);
        let mut i = [0u64; 9];
        i[..4].copy_from_slice(&[addr as u64, read as u64, cmd as u64, kind]);
        for (k, c) in raw.chunks(8).enumerate() { i[4 + k] = u64::from_le_bytes(c.try_into().unwrap()); }
        let mut o = [0u64; 5];
        self.call(c"ioctl_smbus_xfer", &i, &mut o)?;
        Ok(o[0] as u8)
    }
    fn get(&self, a: u8, reg: u8) -> Res<u8> { self.xfer(a, true, reg, 2, &[]) }
    fn set(&self, a: u8, reg: u8, v: u8) -> Res<()> { self.xfer(a, false, reg, 2, &[v]).map(|_| ()) }
    fn block(&self, a: u8, reg: u8, d: &[u8; 32]) -> Res<()> {
        let mut b = [32u8; 33];
        b[1..].copy_from_slice(d);
        self.xfer(a, false, reg, 5, &b).map(|_| ())
    }
}

fn crc8(d: &[u8]) -> u8 {
    d.iter().fold(0, |c, b| (0..8).fold(c ^ b, |c, _| if c & 0x80 != 0 { c << 1 ^ 7 } else { c << 1 }))
}

/// Micrologiciel recent (version 4) : un seul bloc de 32 octets.
pub fn ram_block(c: &[Rgb; RAM_LEDS]) -> [u8; 32] {
    let mut p = [0u8; 32];
    p[0] = RAM_LEDS as u8;
    for (i, c) in c.iter().enumerate() { p[1 + i * 3..4 + i * 3].copy_from_slice(c); }
    p[31] = crc8(&p[..31]);
    p
}

/// Ancien micrologiciel (version 3) : suite de (registre, valeur), controle final compris.
pub fn ram_legacy(c: &[Rgb; RAM_LEDS]) -> Vec<(u8, u8)> {
    let mut w: Vec<(u8, u8)> = c.iter().flat_map(|c| [(0xB0 | c[2] & 15, c[0]), (0xB0 | c[2] >> 4, c[1])]).collect();
    let flat: Vec<u8> = w.iter().flat_map(|p| [p.0, p.1]).collect();
    w.push((0x28, crc8(&flat)));
    w
}

pub struct Ram { bus: Option<Smbus>, sticks: Vec<(u8, u8)>, looks: Vec<Option<Look>> }

impl Ram {
    pub fn new() -> Res<Self> {
        let bus = Smbus::open()?;
        let mut sticks = vec![];
        for a in 0x58..=0x5F {
            if bus.get(a, 0x43) != Ok(0x1C) { continue; }
            if let Ok(v @ (3 | 4)) = bus.get(a, 0x44) { sticks.push((a, v)); }
        }
        if sticks.is_empty() { return Err("aucune barrette Vengeance RGB PRO trouvée.".into()); }
        let looks = vec![None; sticks.len()];
        Ok(Ram { bus: Some(bus), sticks, looks })
    }
    fn draw(&self, animated_only: bool, t: f32) -> Res<()> {
        let bus = self.bus.as_ref().ok_or("bus mémoire fermé")?;
        for (i, ((a, v), l)) in self.sticks.iter().zip(&self.looks).enumerate() {
            let Some(l) = l else { continue };
            if animated_only && still(l) { continue; }
            // Leger decalage d'une barrette a l'autre pour que la vague traverse l'ensemble.
            let c: [Rgb; RAM_LEDS] = std::array::from_fn(|k| sample(l, k as f32 / RAM_LEDS as f32 + i as f32 * 0.08, t));
            if *v == 4 { bus.block(*a, 0x31, &ram_block(&c))?; continue; }
            bus.set(*a, 0x10, 0x64)?;
            bus.set(*a, 0x28, 0x49)?;
            for (r, v) in ram_legacy(&c) { bus.set(*a, r, v)?; }
        }
        Ok(())
    }
}
fn still(l: &Look) -> bool { matches!(l.effect, Effect::Static | Effect::Off) }

impl Driver for Ram {
    fn elements(&self) -> Vec<ElementInfo> {
        let fx = [Effect::Static, Effect::Breathing, Effect::Wave, Effect::Rainbow, Effect::Cycle, Effect::Sweep, Effect::Blink, Effect::Off];
        self.sticks.iter().enumerate().map(|(i, (a, _))| el(&format!("ram-{a:02x}"), "Vengeance RGB PRO", &format!("RAM {}", i + 1), &fx)).collect()
    }
    fn apply(&mut self, looks: &[Option<Look>], _: u8) -> Res<()> {
        self.looks = looks.to_vec();
        self.draw(false, 0.0)
    }
    fn tick(&mut self, t: f32) -> Res<Duration> {
        if self.looks.iter().flatten().all(still) { return Ok(IDLE); }
        self.draw(true, t)?;
        // L'ancien micrologiciel demande 23 ecritures par barrette : cadence reduite.
        Ok(Duration::from_millis(if self.sticks.iter().any(|s| s.1 == 3) { 200 } else { 60 }))
    }
    fn reconnect(&mut self) -> Res<()> { self.bus = None; self.bus = Some(Smbus::open()?); Ok(()) }
    fn debounce(&self) -> Duration { Duration::from_millis(40) }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn on(e: Effect) -> Look { Look { managed: true, effect: e, color: [10, 0x2B, 0xCD], brightness: 100, speed: 100, ..Default::default() } }
    #[test]
    fn nvapi_struct_matches_driver_layout() {
        assert_eq!(std::mem::size_of::<NvI2c>(), 64);
        assert_eq!(std::mem::offset_of!(NvI2c, data), 32);
        assert_eq!(std::mem::offset_of!(NvI2c, port), 52);
    }
    #[test]
    fn shell_struct_matches_windows_layout() {
        assert_eq!(std::mem::size_of::<ShellInfo>(), 112);
        assert_eq!(std::mem::offset_of!(ShellInfo, process), 104);
    }
    #[test]
    fn gpu_never_saves() {
        for e in [Effect::Static, Effect::Breathing, Effect::Rainbow, Effect::Blink, Effect::Off] {
            assert!(gpu_writes(&on(e)).iter().all(|w| w.0 != 0x3F));
        }
        assert!(!GPU_REGS.contains(&0x3F));
        assert_eq!(gpu_writes(&on(Effect::Static)), [(0x2E, 0), (0x36, 100), (0x22, 0x13), (0x30, 10), (0x31, 0x2B), (0x32, 0xCD)]);
    }
    #[test]
    fn ram_never_reaches_spd() {
        assert!((0u8..=255).filter(|a| ram_address(*a)).eq(0x58..=0x5F));
    }
    #[test]
    fn crc_reference() { assert_eq!(crc8(b"123456789"), 0xF4); }
    #[test]
    fn ram_layouts() {
        let c = [[10, 0x2B, 0xCD]; RAM_LEDS];
        let b = ram_block(&c);
        assert_eq!((b[0], &b[28..31], crc8(&b)), (10, &[10u8, 0x2B, 0xCD][..], 0));
        let l = ram_legacy(&c);
        assert_eq!((l.len(), l[0], l[1], l[20].0), (21, (0xBD, 10), (0xBC, 0x2B), 0x28));
    }
}
