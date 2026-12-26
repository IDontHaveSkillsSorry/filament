//! Voies universelles : appareils HID LampArray (standard de Windows) et serveur OpenRGB local.
//! Protocole OpenRGB etabli d'apres Documentation/OpenRGBSDK.md (GPL-2.0-or-later, et GPL-2.0-only pour LampArray).
use crate::devices::{el, Driver, Res, IDLE};
use crate::model::*;
use std::io::{ErrorKind, Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::PathBuf;
use std::process::Child;
use std::time::Duration;

fn err<E: std::fmt::Display>(e: E) -> String { e.to_string() }
const ALL: [Effect; 8] = [Effect::Static, Effect::Breathing, Effect::Wave, Effect::Rainbow, Effect::Cycle, Effect::Sweep, Effect::Blink, Effect::Off];

/// Appareils deja pris en charge par un pilote natif, a ne pas proposer deux fois.
#[derive(Default)]
pub struct Taken { pub hid: Vec<(u16, u16)>, pub gpu: bool, pub ram: bool }

impl Taken {
    /// Un identifiant produit nul designe une copie virtuelle creee par le logiciel du fabricant.
    fn lamp(&self, vid: u16, pid: u16) -> bool { self.hid.iter().any(|h| h.0 == vid && (h.1 == pid || pid == 0)) }
    fn covers(&self, c: &Controller) -> bool {
        let l = c.location.to_lowercase();
        let addr = l.rsplit("address 0x").next().filter(|_| l.contains("address 0x"))
            .and_then(|a| u8::from_str_radix(a.get(..2)?, 16).ok());
        self.hid.iter().any(|(v, p)| l.contains(&format!("vid_{v:04x}&pid_{p:04x}")))
            || (self.ram && c.kind == 1 && matches!(addr, Some(0x58..=0x5F)))
            || (self.gpu && c.kind == 2 && addr == Some(0x68))
    }
}

// ---------------------------------------------------------------- LampArray
pub trait Feature: Send {
    fn get(&self, b: &mut [u8]) -> Res<usize>;
    fn send(&self, b: &[u8]) -> Res<()>;
}
pub struct Hid(hidapi::HidDevice);
impl Feature for Hid {
    fn get(&self, b: &mut [u8]) -> Res<usize> { self.0.get_feature_report(b).map_err(err) }
    fn send(&self, b: &[u8]) -> Res<()> { self.0.send_feature_report(b).map_err(err) }
}

#[derive(Debug, PartialEq, Clone, Copy, Default)]
pub struct LampIds { attrs: u8, request: u8, response: u8, multi: u8, control: u8 }

/// Retrouve le numero de chaque rapport dans le descripteur HID (page 0x59).
fn lamp_ids(d: &[u8]) -> Option<LampIds> {
    let (mut page, mut usage, mut open, mut report) = (0u32, 0u32, 0u32, 0u8);
    let mut ids = LampIds::default();
    let mut note = |usage: u32, report: u8| match usage {
        0x02 => ids.attrs = report,
        0x20 => ids.request = report,
        0x22 => ids.response = report,
        0x50 => ids.multi = report,
        0x70 => ids.control = report,
        _ => {}
    };
    let mut i = 0;
    while i < d.len() {
        let key = d[i];
        let n = [0, 1, 2, 4][(key & 3) as usize];
        let v = d.get(i + 1..i + 1 + n)?.iter().rev().fold(0u32, |a, b| a << 8 | *b as u32);
        match key & 0xFC {
            0x04 => page = v,
            0x08 => usage = v & 0xFFFF,
            0x84 => { report = v as u8; if page == 0x59 && open != 0 { note(open, report); } }
            0xA0 => { open = usage; if page == 0x59 && report != 0 { note(open, report); } }
            0xC0 => { open = 0; report = 0; }
            _ => {}
        }
        i += 1 + n;
    }
    [ids.attrs, ids.request, ids.response, ids.multi, ids.control].iter().all(|v| *v != 0).then_some(ids)
}

type Reopen<F> = Box<dyn Fn() -> Res<F> + Send>;
pub struct LampArray<F> { io: F, ids: LampIds, id: String, device: String, kind: u32, x: Vec<f32>, every: Duration, look: Option<Look>, active: bool, reopen: Reopen<F> }

impl<F: Feature> LampArray<F> {
    fn with(io: F, ids: LampIds, id: String, device: String, reopen: Reopen<F>) -> Res<Self> {
        let u32_at = |b: &[u8], o: usize| u32::from_le_bytes(b[o..o + 4].try_into().unwrap());
        let mut b = [0u8; 256];
        b[0] = ids.attrs;
        if io.get(&mut b)? < 23 { return Err("Description LampArray incomplete".into()); }
        let count = u16::from_le_bytes([b[1], b[2]]);
        if count == 0 || count > 2048 { return Err("Aucune LED annoncee".into()); }
        // Les effets suivent l'axe le plus long de l'appareil.
        let axis = if u32_at(&b, 3) >= u32_at(&b, 7) { 3 } else { 7 };
        let (kind, wait) = (u32_at(&b, 15), u32_at(&b, 19));
        let mut pos = Vec::with_capacity(count as usize);
        for i in 0..count {
            let n = i.to_le_bytes();
            io.send(&[ids.request, n[0], n[1]])?;
            let mut r = [0u8; 256];
            r[0] = ids.response;
            io.get(&mut r)?;
            pos.push(u32_at(&r, axis) as f32);
        }
        let (lo, hi) = pos.iter().fold((f32::MAX, 0f32), |(a, b), v| (a.min(*v), b.max(*v)));
        let x = pos.iter().map(|v| (v - lo) / (hi - lo).max(1.0)).collect();
        let every = Duration::from_micros(wait as u64).clamp(Duration::from_millis(33), Duration::from_millis(500));
        Ok(LampArray { io, ids, id, device, kind, x, every, look: None, active: false, reopen })
    }
}

impl<F: Feature> Driver for LampArray<F> {
    fn elements(&self) -> Vec<ElementInfo> {
        let name = match self.kind {
            1 => "Clavier", 2 => "Souris", 3 => "Manette", 5 => "Ambiance", 7 => "Boîtier", 8 => "Accessoire",
            9 => "Mobilier", 11 => "Casque", 12 => "Micro", 13 => "Enceinte", _ => "Éclairage",
        };
        vec![el(&self.id, &self.device, name, &ALL)]
    }
    fn apply(&mut self, looks: &[Option<Look>], _: u8) -> Res<()> {
        self.look = looks[0].clone();
        if self.look.is_some() != self.active {
            // 0 : l'ordinateur pilote ; 1 : l'appareil reprend son propre eclairage.
            self.io.send(&[self.ids.control, self.active as u8])?;
            self.active = !self.active;
        }
        Ok(())
    }
    fn tick(&mut self, t: f32) -> Res<Duration> {
        let Some(l) = &self.look else { return Ok(IDLE) };
        let last = (self.x.len() - 1) / 8;
        for (k, chunk) in self.x.chunks(8).enumerate() {
            let mut b = [0u8; 51];
            b[..3].copy_from_slice(&[self.ids.multi, chunk.len() as u8, (k == last) as u8]);
            for (j, x) in chunk.iter().enumerate() {
                b[3 + j * 2..5 + j * 2].copy_from_slice(&((k * 8 + j) as u16).to_le_bytes());
                b[19 + j * 4..22 + j * 4].copy_from_slice(&sample(l, *x, t));
                b[22 + j * 4] = 255;
            }
            self.io.send(&b)?;
        }
        Ok(if matches!(l.effect, Effect::Static | Effect::Off) { IDLE } else { self.every })
    }
    fn reconnect(&mut self) -> Res<()> { self.io = (self.reopen)()?; self.active = false; Ok(()) }
    fn release(&mut self) { let _ = self.apply(&[None], 0); }
}

pub fn lamp_arrays(taken: &Taken) -> Vec<LampArray<Hid>> {
    let Ok(api) = hidapi::HidApi::new() else { return vec![] };
    let mut out: Vec<LampArray<Hid>> = vec![];
    for d in api.device_list().filter(|d| d.usage_page() == 0x59 && d.usage() == 1 && !taken.lamp(d.vendor_id(), d.product_id())) {
        let path = d.path().to_owned();
        let open = move || -> Res<Hid> { hidapi::HidApi::new().map_err(err)?.open_path(&path).map(Hid).map_err(err) };
        let found = || -> Res<LampArray<Hid>> {
            let dev = open()?;
            let mut b = [0u8; 4096];
            let n = dev.0.get_report_descriptor(&mut b).map_err(err)?;
            let ids = lamp_ids(&b[..n]).ok_or("Descripteur LampArray incomplet")?;
            let base = format!("lamp|{:04x}:{:04x}|{}", d.vendor_id(), d.product_id(), d.serial_number().unwrap_or(""));
            let id = unique(base, |i| out.iter().any(|o| o.id == *i));
            let name = d.product_string().map(str::trim).filter(|s| !s.is_empty()).unwrap_or("Windows").to_string();
            LampArray::with(dev, ids, id, name, Box::new(open.clone()))
        };
        if let Ok(a) = found() { out.push(a); }
    }
    out
}

/// Deux appareils identiques recoivent un suffixe pour rester distincts.
fn unique(base: String, used: impl Fn(&String) -> bool) -> String {
    let mut id = base.clone();
    let mut n = 2;
    while used(&id) { id = format!("{base}#{n}"); n += 1; }
    id
}

// ---------------------------------------------------------------- OpenRGB
/// Version 3 du protocole : comprise par OpenRGB 0.7 et toutes les versions suivantes.
const PROTOCOL: u32 = 3;
const PER_LED: u32 = 1;
const OWN_COLOR: u32 = 2;
const AUTO_SAVE: u32 = 1 << 9;
const LIST_UPDATED: u32 = 100;
const UPDATE_LEDS: u32 = 1050;
const UPDATE_MODE: u32 = 1101;

#[derive(Clone, Debug, Default)]
pub struct Mode { name: String, flags: u32, color_mode: u32, colors: usize, raw: Vec<u8> }
#[derive(Clone, Debug, Default)]
pub struct Controller { kind: i32, name: String, location: String, serial: String, active: usize, modes: Vec<Mode>, colors: Vec<Rgb> }

struct Cur<'a>(&'a [u8]);
impl<'a> Cur<'a> {
    fn take(&mut self, n: usize) -> Res<&'a [u8]> {
        if n > self.0.len() { return Err("Description OpenRGB incomplete".into()); }
        let (a, b) = self.0.split_at(n);
        self.0 = b;
        Ok(a)
    }
    fn u16(&mut self) -> Res<usize> { Ok(u16::from_le_bytes(self.take(2)?.try_into().unwrap()) as usize) }
    fn u32(&mut self) -> Res<u32> { Ok(u32::from_le_bytes(self.take(4)?.try_into().unwrap())) }
    fn text(&mut self) -> Res<String> {
        let n = self.u16()?;
        Ok(String::from_utf8_lossy(self.take(n)?).trim_end_matches('\0').trim().to_string())
    }
}

fn parse(data: &[u8]) -> Res<Controller> {
    let mut c = Cur(data);
    c.u32()?;
    let kind = c.u32()? as i32;
    let name = c.text()?;
    for _ in 0..3 { c.text()?; } // fabricant, description, version
    let (serial, location) = (c.text()?, c.text()?);
    let modes_n = c.u16()?;
    let active = c.u32()? as usize;
    let mut modes = vec![];
    for _ in 0..modes_n {
        let from = c.0;
        let name = c.text()?;
        c.u32()?;
        let flags = c.u32()?;
        c.take(9 * 4)?;
        let color_mode = c.u32()?;
        let colors = c.u16()?;
        c.take(colors * 4)?;
        modes.push(Mode { name, flags, color_mode, colors, raw: from[..from.len() - c.0.len()].to_vec() });
    }
    for _ in 0..c.u16()? {
        c.text()?;
        c.take(16)?;
        let matrix = c.u16()?;
        c.take(matrix)?;
    }
    for _ in 0..c.u16()? { c.text()?; c.u32()?; }
    let n = c.u16()?;
    let colors = c.take(n * 4)?.chunks(4).map(|v| [v[0], v[1], v[2]]).collect();
    Ok(Controller { kind, name, location, serial, active, modes, colors })
}

fn packet(dev: u32, id: u32, data: &[u8]) -> Vec<u8> {
    let mut b = b"ORGB".to_vec();
    for v in [dev, id, data.len() as u32] { b.extend(v.to_le_bytes()); }
    b.extend(data);
    b
}

struct Conn { s: TcpStream, buf: Vec<u8>, moved: bool }
impl Conn {
    fn open(a: SocketAddr) -> Res<Self> {
        let s = TcpStream::connect_timeout(&a, Duration::from_millis(400)).map_err(|_| "Serveur OpenRGB introuvable")?;
        s.set_nodelay(true).map_err(err)?;
        s.set_write_timeout(Some(Duration::from_secs(2))).map_err(err)?;
        s.set_read_timeout(Some(Duration::from_secs(2))).map_err(err)?;
        let mut c = Conn { s, buf: vec![], moved: false };
        let v = c.ask(0, 40, &PROTOCOL.to_le_bytes()).ok().and_then(|r| Cur(&r).u32().ok()).unwrap_or(0);
        if v < PROTOCOL { return Err("OpenRGB est trop ancien : version 0.7 ou plus recente requise.".into()); }
        c.send(0, 50, b"Filament\0")?;
        Ok(c)
    }
    fn send(&mut self, dev: u32, id: u32, data: &[u8]) -> Res<()> { self.s.write_all(&packet(dev, id, data)).map_err(err) }
    /// Extrait le premier message complet deja recu.
    fn next(&mut self) -> Res<Option<(u32, u32, Vec<u8>)>> {
        if self.buf.len() < 16 { return Ok(None); }
        let mut c = Cur(&self.buf);
        if c.take(4)? != b"ORGB" { return Err("Reponse OpenRGB inattendue".into()); }
        let (dev, id, n) = (c.u32()?, c.u32()?, c.u32()? as usize);
        if n > 8 << 20 { return Err("Reponse OpenRGB trop longue".into()); }
        if self.buf.len() < 16 + n { return Ok(None); }
        let d = self.buf[16..16 + n].to_vec();
        self.buf.drain(..16 + n);
        self.moved |= id == LIST_UPDATED;
        Ok(Some((dev, id, d)))
    }
    fn fill(&mut self) -> std::io::Result<()> {
        let mut b = [0u8; 8192];
        match self.s.read(&mut b)? {
            0 => Err(ErrorKind::ConnectionAborted.into()),
            n => { self.buf.extend(&b[..n]); Ok(()) }
        }
    }
    fn ask(&mut self, dev: u32, id: u32, data: &[u8]) -> Res<Vec<u8>> {
        self.send(dev, id, data)?;
        loop {
            while let Some((d, i, r)) = self.next()? { if (d, i) == (dev, id) { return Ok(r); } }
            self.fill().map_err(err)?;
        }
    }
    /// Lit sans attendre les annonces du serveur. Une liste modifiee rend les numeros caducs.
    fn check(&mut self) -> Res<()> {
        self.s.set_nonblocking(true).map_err(err)?;
        let r = loop { if let Err(e) = self.fill() { break e; } };
        self.s.set_nonblocking(false).map_err(err)?;
        while self.next()?.is_some() {}
        if r.kind() != ErrorKind::WouldBlock { return Err("Connexion a OpenRGB perdue".into()); }
        if self.moved { return Err("La liste d'appareils OpenRGB a change".into()); }
        Ok(())
    }
    /// Tous les appareils, avec leur numero et un identifiant stable.
    fn list(&mut self) -> Res<Vec<(u32, String, Controller)>> {
        let n = Cur(&self.ask(0, 0, &[])?).u32()?;
        let mut out: Vec<(u32, String, Controller)> = vec![];
        for i in 0..n.min(256) {
            let c = parse(&self.ask(i, 1, &PROTOCOL.to_le_bytes())?)?;
            let id = unique(format!("orgb|{}|{}|{}", c.name, c.location, c.serial), |x| out.iter().any(|o| o.1 == *x));
            out.push((i, id, c));
        }
        Ok(out)
    }
}

/// Mode de pilotage : (numero, une couleur par LED, animation permise).
fn control_mode(c: &Controller) -> Option<(usize, bool, bool)> {
    for (name, kind) in [("Direct", PER_LED), ("Custom", PER_LED), ("Static", OWN_COLOR), ("Static", PER_LED)] {
        let Some(i) = c.modes.iter().position(|m| m.name == name && m.color_mode == kind) else { continue };
        let m = &c.modes[i];
        if kind == OWN_COLOR && m.colors == 0 { continue; }
        // Seul le mode direct est fait pour des envois repetes ; les autres peuvent user la memoire flash.
        return Some((i, kind == PER_LED, name == "Direct" && m.flags & AUTO_SAVE == 0));
    }
    None
}

pub struct OpenRgb { addr: SocketAddr, conn: Conn, dev: u32, id: String, ctrl: Controller, mode: (usize, bool, bool), look: Option<Look>, active: bool, sent: Option<Look> }

impl OpenRgb {
    pub const LOCAL: SocketAddr = SocketAddr::new(std::net::IpAddr::V4(std::net::Ipv4Addr::LOCALHOST), 6742);
    pub fn all(addr: SocketAddr) -> Res<Vec<OpenRgb>> {
        let mut out = vec![];
        for (dev, id, ctrl) in Conn::open(addr)?.list()? {
            let Some(mode) = control_mode(&ctrl).filter(|_| !ctrl.colors.is_empty()) else { continue };
            out.push(OpenRgb { addr, conn: Conn::open(addr)?, dev, id, ctrl, mode, look: None, active: false, sent: None });
        }
        Ok(out)
    }
    pub fn is_taken(&self, t: &Taken) -> bool { t.covers(&self.ctrl) }
    fn set_mode(&mut self, i: usize, color: Option<Rgb>) -> Res<()> {
        let Some(m) = self.ctrl.modes.get(i) else { return Ok(()) };
        let mut raw = m.raw.clone();
        if let Some(c) = color {
            let at = raw.len() - m.colors * 4;
            for v in raw[at..].chunks_mut(4) { v[..3].copy_from_slice(&c); }
        }
        let mut b = (raw.len() as u32 + 8).to_le_bytes().to_vec();
        b.extend((i as u32).to_le_bytes());
        b.extend(raw);
        self.conn.send(self.dev, UPDATE_MODE, &b)
    }
    fn set_leds(&mut self, colors: impl ExactSizeIterator<Item = Rgb>) -> Res<()> {
        let n = colors.len();
        let mut b = (n as u32 * 4 + 6).to_le_bytes().to_vec();
        b.extend((n as u16).to_le_bytes());
        for c in colors { b.extend([c[0], c[1], c[2], 0]); }
        self.conn.send(self.dev, UPDATE_LEDS, &b)
    }
}

impl Driver for OpenRgb {
    fn elements(&self) -> Vec<ElementInfo> {
        const NAMES: [&str; 21] = ["Carte mère", "RAM", "GPU", "Refroidissement", "Ruban", "Clavier", "Souris", "Tapis", "Casque", "Support", "Manette",
            "Lampe", "Enceinte", "Virtuel", "Stockage", "Boîtier", "Micro", "Accessoire", "Pavé", "Portable", "Écran"];
        let name = NAMES.get(self.ctrl.kind as usize).copied().unwrap_or("Éclairage");
        vec![el(&self.id, &self.ctrl.name, name, if self.mode.2 { &ALL } else { &[Effect::Static, Effect::Off] })]
    }
    fn apply(&mut self, looks: &[Option<Look>], _: u8) -> Res<()> {
        self.look = looks[0].clone();
        self.sent = None;
        if self.look.is_some() == self.active { return Ok(()); }
        self.conn.check()?;
        if self.active {
            // Retour au mode et aux couleurs trouves au depart.
            let i = self.ctrl.active;
            self.set_mode(i, None)?;
            if self.ctrl.modes.get(i).is_some_and(|m| m.color_mode == PER_LED) { let c = self.ctrl.colors.clone(); self.set_leds(c.into_iter())?; }
        } else if self.mode.1 { self.set_mode(self.mode.0, None)?; }
        self.active = !self.active;
        Ok(())
    }
    fn tick(&mut self, t: f32) -> Res<Duration> {
        let Some(l) = self.look.clone() else { return Ok(IDLE) };
        self.conn.check()?;
        if !self.mode.2 && self.sent.as_ref() == Some(&l) { return Ok(IDLE); }
        if self.mode.1 {
            let n = self.ctrl.colors.len();
            let c: Vec<Rgb> = (0..n).map(|i| sample(&l, i as f32 / (n - 1).max(1) as f32, t)).collect();
            self.set_leds(c.into_iter())?;
        } else { self.set_mode(self.mode.0, Some(l.lit(l.color)))?; }
        let still = matches!(l.effect, Effect::Static | Effect::Off);
        self.sent = Some(l);
        Ok(if still { IDLE } else { Duration::from_millis(50) })
    }
    fn reconnect(&mut self) -> Res<()> {
        let mut c = Conn::open(self.addr)?;
        self.dev = c.list()?.into_iter().find(|x| x.1 == self.id).ok_or("Appareil absent d'OpenRGB")?.0;
        self.conn = c;
        self.active = false;
        Ok(())
    }
    fn release(&mut self) { let _ = self.apply(&[None], 0); }
    fn debounce(&self) -> Duration { Duration::from_millis(if self.mode.2 { 15 } else { 250 }) }
}

// ---------------------------------------------------------------- lancement d'OpenRGB
fn find_exe(dirs: &[PathBuf]) -> Option<PathBuf> { dirs.iter().map(|d| d.join("OpenRGB.exe")).find(|p| p.is_file()) }

/// OpenRGB installe, ou pose a cote de Filament.
pub fn installed() -> Option<PathBuf> {
    let mut dirs = vec![];
    if let Some(d) = std::env::current_exe().ok().and_then(|e| e.parent().map(PathBuf::from)) { dirs.extend([d.join("OpenRGB"), d]); }
    for v in ["ProgramFiles", "ProgramFiles(x86)"] { dirs.extend(std::env::var_os(v).map(|p| PathBuf::from(p).join("OpenRGB"))); }
    find_exe(&dirs)
}

/// OpenRGB lance par Filament. Un OpenRGB ouvert par l'utilisateur n'est jamais arrete.
#[derive(Default)]
pub struct Bridge { child: Option<Child> }
impl Bridge {
    pub fn start(&mut self, exe: &std::path::Path) -> Res<()> {
        self.launch(exe, &["--server", "--server-host", "127.0.0.1", "--server-port", "6742", "--noautoconnect"])
    }
    fn launch(&mut self, exe: &std::path::Path, args: &[&str]) -> Res<()> {
        use std::os::windows::process::CommandExt;
        const NO_WINDOW: u32 = 0x0800_0000;
        if self.running() { return Ok(()); }
        self.child = Some(std::process::Command::new(exe).args(args).creation_flags(NO_WINDOW).spawn().map_err(err)?);
        Ok(())
    }
    pub fn running(&mut self) -> bool { self.child.as_mut().is_some_and(|c| matches!(c.try_wait(), Ok(None))) }
    pub fn stop(&mut self) {
        if let Some(mut c) = self.child.take() { let _ = c.kill(); let _ = c.wait(); }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;
    use std::sync::{Arc, Mutex};

    fn on(e: Effect) -> Look { Look { managed: true, effect: e, color: [10, 20, 30], color2: [1, 2, 3], brightness: 100, speed: 100 } }

    // ---------------- LampArray
    const DESC: &[u8] = &[
        0x05, 0x59, 0x09, 0x01, 0xA1, 0x01,
        0x85, 0x11, 0x09, 0x02, 0xA1, 0x02, 0x09, 0x03, 0x27, 0xFF, 0xFF, 0x85, 0x7F, 0xB1, 0x03, 0xC0,
        0x85, 0x12, 0x09, 0x20, 0xA1, 0x02, 0xC0, 0x85, 0x13, 0x09, 0x22, 0xA1, 0x02, 0xC0,
        0x09, 0x50, 0xA1, 0x02, 0x85, 0x14, 0xC0, 0x85, 0x15, 0x09, 0x60, 0xA1, 0x02, 0xC0,
        0x85, 0x16, 0x09, 0x70, 0xA1, 0x02, 0xC0, 0xC0];
    const IDS: LampIds = LampIds { attrs: 0x11, request: 0x12, response: 0x13, multi: 0x14, control: 0x16 };

    #[derive(Clone)]
    struct Fake { sent: Arc<Mutex<Vec<Vec<u8>>>>, lamps: u16 }
    impl Feature for Fake {
        fn get(&self, b: &mut [u8]) -> Res<usize> {
            if b[0] == IDS.attrs {
                b[1..3].copy_from_slice(&self.lamps.to_le_bytes());
                b[3..7].copy_from_slice(&900u32.to_le_bytes());
                b[7..11].copy_from_slice(&100u32.to_le_bytes());
                b[15..19].copy_from_slice(&1u32.to_le_bytes());
            } else {
                let id = self.sent.lock().unwrap().last().unwrap()[1];
                b[1] = id;
                b[3..7].copy_from_slice(&(id as u32 * 100).to_le_bytes());
            }
            Ok(29)
        }
        fn send(&self, b: &[u8]) -> Res<()> { self.sent.lock().unwrap().push(b.to_vec()); Ok(()) }
    }
    fn lamp(n: u16) -> (LampArray<Fake>, Arc<Mutex<Vec<Vec<u8>>>>) {
        let f = Fake { sent: Default::default(), lamps: n };
        let (g, s) = (f.clone(), f.sent.clone());
        let d = LampArray::with(f, IDS, "lamp-x".into(), "Clavier Test".into(), Box::new(move || Ok(g.clone()))).unwrap();
        s.lock().unwrap().clear();
        (d, s)
    }
    #[test]
    fn lamp_report_ids_come_from_the_descriptor() { assert_eq!(lamp_ids(DESC), Some(IDS)); }
    #[test]
    fn lamp_rejects_incomplete_descriptor() { assert_eq!(lamp_ids(&DESC[..30]), None); }
    #[test]
    fn lamp_is_named_after_its_kind() {
        let e = lamp(10).0.elements();
        assert_eq!((e[0].id.as_str(), e[0].device.as_str(), e[0].name.as_str()), ("lamp-x", "Clavier Test", "Clavier"));
    }
    #[test]
    fn lamp_unmanaged_receives_nothing() {
        let (mut d, s) = lamp(10);
        d.apply(&[None], 60).unwrap();
        d.tick(1.0).unwrap();
        d.release();
        assert!(s.lock().unwrap().is_empty());
    }
    #[test]
    fn lamp_frame_covers_every_lamp_then_gives_control_back() {
        let (mut d, s) = lamp(10);
        d.apply(&[Some(on(Effect::Static))], 60).unwrap();
        d.tick(0.0).unwrap();
        d.release();
        let s = s.lock().unwrap();
        assert_eq!(s[0], [0x16, 0]);
        assert_eq!((s[1].len(), &s[1][..5]), (51, &[0x14, 8, 0, 0, 0][..]));
        assert_eq!(s[1][19..23], [10, 20, 30, 255]);
        assert_eq!(s[2][..7], [0x14, 2, 1, 8, 0, 9, 0]); // dernier envoi : trame complete
        assert_eq!(s[3], [0x16, 1]);
        assert_eq!(s.len(), 4);
    }
    #[test]
    fn lamp_effect_follows_physical_position() {
        let (mut d, s) = lamp(8);
        d.apply(&[Some(on(Effect::Rainbow))], 60).unwrap();
        d.tick(0.0).unwrap();
        let s = s.lock().unwrap();
        assert_ne!(s[1][19..22], s[1][31..34]);
    }

    // ---------------- lancement d'OpenRGB
    #[test]
    fn openrgb_is_found_in_the_first_folder_that_has_it() {
        let d = std::env::temp_dir().join(format!("filament-essai-{}", std::process::id()));
        let (a, b) = (d.join("a"), d.join("b"));
        std::fs::create_dir_all(&a).unwrap();
        std::fs::create_dir_all(&b).unwrap();
        assert_eq!(find_exe(&[a.clone(), b.clone()]), None);
        std::fs::write(b.join("OpenRGB.exe"), b"").unwrap();
        let r = find_exe(&[a, b.clone()]);
        std::fs::remove_dir_all(&d).unwrap();
        assert_eq!(r, Some(b.join("OpenRGB.exe")));
    }
    #[test]
    fn openrgb_started_by_us_is_stopped_by_us() {
        let mut b = Bridge::default();
        assert!(!b.running());
        b.launch(std::path::Path::new(r"C:\Windows\System32\ping.exe"), &["-n", "30", "127.0.0.1"]).unwrap();
        assert!(b.running());
        b.stop();
        assert!(!b.running());
    }
    #[test]
    fn openrgb_launch_failure_is_reported() {
        assert!(Bridge::default().launch(std::path::Path::new(r"C:\absent\OpenRGB.exe"), &[]).is_err());
    }

    // ---------------- doublons
    #[test]
    fn natively_driven_devices_are_not_listed_twice() {
        let t = Taken { hid: vec![(0x046D, 0xC08B)], gpu: true, ram: true };
        let c = |kind, l: &str| Controller { kind, location: l.into(), ..Default::default() };
        assert!(t.covers(&c(6, r"HID: \\?\HID#VID_046D&PID_C08B&MI_01#8&1")));
        assert!(!t.covers(&c(6, r"HID: \\?\HID#VID_046D&PID_C332&MI_01#8&1")));
        assert!(t.covers(&c(1, "I2C: AMD, address 0x58")));
        assert!(!t.covers(&c(1, "I2C: AMD, address 0x27")));
        assert!(t.covers(&c(2, "I2C: NVidia NvAPI, address 0x68")));
        assert!(!Taken::default().covers(&c(1, "I2C: AMD, address 0x58")));
        assert!(t.lamp(0x046D, 0xC08B));
        assert!(t.lamp(0x046D, 0)); // copie virtuelle creee par G HUB
        assert!(!t.lamp(0x1532, 0));
    }

    // ---------------- OpenRGB
    fn st(s: &str) -> Vec<u8> { let mut b = (s.len() as u16 + 1).to_le_bytes().to_vec(); b.extend(s.bytes()); b.push(0); b }
    fn mode(name: &str, value: i32, flags: u32, cm: u32, colors: &[Rgb]) -> Vec<u8> {
        let mut b = st(name);
        b.extend(value.to_le_bytes());
        for v in [flags, 0, 5, 0, 100, 1, 1, 2, 77, 0, cm] { b.extend(v.to_le_bytes()); }
        b.extend((colors.len() as u16).to_le_bytes());
        for c in colors { b.extend([c[0], c[1], c[2], 0]); }
        b
    }
    fn controller(name: &str, modes: &[Vec<u8>], active: i32, leds: usize) -> Vec<u8> {
        let mut b = 5i32.to_le_bytes().to_vec();
        for s in [name, "Marque", "desc", "1.0", "SER", r"HID: \\?\hid#vid_1532&pid_0241"] { b.extend(st(s)); }
        b.extend((modes.len() as u16).to_le_bytes());
        b.extend(active.to_le_bytes());
        for m in modes { b.extend(m); }
        b.extend(2u16.to_le_bytes());
        for (z, matrix) in [("Touches", true), ("Logo", false)] {
            b.extend(st(z));
            for v in [2u32, 1, 1, 1] { b.extend(v.to_le_bytes()); }
            if matrix { b.extend(12u16.to_le_bytes()); for v in [1u32, 1, 0] { b.extend(v.to_le_bytes()); } } else { b.extend(0u16.to_le_bytes()); }
        }
        b.extend((leds as u16).to_le_bytes());
        for i in 0..leds { b.extend(st(&format!("LED {i}"))); b.extend((i as u32).to_le_bytes()); }
        b.extend((leds as u16).to_le_bytes());
        for i in 0..leds { b.extend([i as u8, 7, 9, 0]); }
        let mut out = (b.len() as u32 + 4).to_le_bytes().to_vec();
        out.extend(b);
        out
    }
    type Log = Arc<Mutex<Vec<(u32, u32, Vec<u8>)>>>;
    /// Faux serveur : repond comme OpenRGB en protocole 3 et note les commandes d'eclairage recues.
    fn server(list: Vec<Vec<u8>>, version: u32) -> (SocketAddr, Log, Arc<Mutex<Vec<TcpStream>>>, Arc<Mutex<Vec<Vec<u8>>>>) {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let (addr, log, socks, list) = (l.local_addr().unwrap(), Log::default(), Arc::new(Mutex::new(vec![])), Arc::new(Mutex::new(list)));
        let (lg, so, li) = (log.clone(), socks.clone(), list.clone());
        std::thread::spawn(move || for s in l.incoming() {
            let mut s = s.unwrap();
            so.lock().unwrap().push(s.try_clone().unwrap());
            let (lg, li) = (lg.clone(), li.clone());
            std::thread::spawn(move || loop {
                let mut h = [0u8; 16];
                if s.read_exact(&mut h).is_err() { return; }
                assert_eq!(&h[..4], b"ORGB");
                let u = |o: usize| u32::from_le_bytes(h[o..o + 4].try_into().unwrap());
                let (dev, id) = (u(4), u(8));
                let mut d = vec![0u8; u(12) as usize];
                s.read_exact(&mut d).unwrap();
                let reply = match id {
                    40 => Some(version.to_le_bytes().to_vec()),
                    0 => Some((li.lock().unwrap().len() as u32).to_le_bytes().to_vec()),
                    1 => { assert_eq!(d, 3u32.to_le_bytes()); Some(li.lock().unwrap()[dev as usize].clone()) }
                    50 => None,
                    _ => { lg.lock().unwrap().push((id, dev, d)); None }
                };
                if let Some(r) = reply { s.write_all(&packet_of(dev, id, &r)).unwrap(); }
            });
        });
        (addr, log, socks, list)
    }
    fn packet_of(dev: u32, id: u32, d: &[u8]) -> Vec<u8> {
        let mut b = b"ORGB".to_vec();
        for v in [dev, id, d.len() as u32] { b.extend(v.to_le_bytes()); }
        b.extend(d);
        b
    }
    fn settle(log: &Log, n: usize) -> Vec<(u32, u32, Vec<u8>)> {
        for _ in 0..100 { if log.lock().unwrap().len() >= n { break; } std::thread::sleep(Duration::from_millis(10)); }
        std::thread::sleep(Duration::from_millis(40));
        log.lock().unwrap().clone()
    }
    fn full() -> Vec<Vec<u8>> { vec![mode("Vague", 4, 0, 1, &[]), mode("Static", 2, 1 << 6, 2, &[[1, 1, 1]]), mode("Direct", 0, 1 << 5, 1, &[])] }

    #[test]
    fn openrgb_description_is_read_to_the_end() {
        let c = parse(&controller("Clavier X", &full(), 0, 3)).unwrap();
        assert_eq!((c.kind, c.name.as_str(), c.serial.as_str(), c.active), (5, "Clavier X", "SER", 0));
        assert_eq!(c.modes.iter().map(|m| m.name.as_str()).collect::<Vec<_>>(), ["Vague", "Static", "Direct"]);
        assert_eq!(c.colors, [[0, 7, 9], [1, 7, 9], [2, 7, 9]]);
    }
    #[test]
    fn openrgb_truncated_description_is_an_error() {
        let b = controller("Clavier X", &full(), 0, 3);
        for n in [0, 3, 40, b.len() - 1] { assert!(parse(&b[..n]).is_err(), "{n}"); }
    }
    #[test]
    fn openrgb_unmanaged_receives_nothing() {
        let (a, log, ..) = server(vec![controller("Clavier X", &full(), 0, 3)], 6);
        let mut d = OpenRgb::all(a).unwrap().remove(0);
        d.apply(&[None], 60).unwrap();
        d.tick(0.0).unwrap();
        d.release();
        assert!(settle(&log, 0).is_empty());
    }
    #[test]
    fn openrgb_direct_mode_then_colours_then_restore() {
        let (a, log, ..) = server(vec![controller("Autre", &full(), 0, 1), controller("Clavier X", &full(), 0, 2)], 4);
        let mut d = OpenRgb::all(a).unwrap().remove(1);
        assert_eq!((d.elements()[0].device.as_str(), d.elements()[0].name.as_str(), d.elements()[0].effects.len()), ("Clavier X", "Clavier", 8));
        d.apply(&[Some(on(Effect::Static))], 60).unwrap();
        d.tick(0.0).unwrap();
        d.release();
        let g = settle(&log, 4);
        assert_eq!(g.iter().map(|x| (x.0, x.1)).collect::<Vec<_>>(), [(1101, 1), (1050, 1), (1101, 1), (1050, 1)]);
        assert_eq!(g[0].2[4..8], 2i32.to_le_bytes());
        assert_eq!(g[0].2[8..], full()[2]);
        assert_eq!(g[1].2, [14, 0, 0, 0, 2, 0, 10, 20, 30, 0, 10, 20, 30, 0]);
        assert_eq!(g[2].2[8..], full()[0]);
        assert_eq!(g[3].2[6..], [0, 7, 9, 0, 1, 7, 9, 0]);
        for x in &g { assert_eq!(x.2[..4], (x.2.len() as u32).to_le_bytes()); }
    }
    #[test]
    fn openrgb_static_only_device_uses_the_mode_colour() {
        let (a, log, ..) = server(vec![controller("Carte", &full()[..2], 0, 2)], 5);
        let mut d = OpenRgb::all(a).unwrap().remove(0);
        assert_eq!(d.elements()[0].effects, [Effect::Static, Effect::Off]);
        d.apply(&[Some(on(Effect::Static))], 60).unwrap();
        d.tick(0.0).unwrap();
        let g = settle(&log, 1);
        assert_eq!(g.len(), 1);
        assert!(g[0].2.ends_with(&[1, 0, 10, 20, 30, 0]));
    }
    #[test]
    fn openrgb_modes_saved_to_flash_are_never_animated() {
        let m = vec![mode("Direct", 0, 1 << 5 | 1 << 9, 1, &[])];
        let (a, ..) = server(vec![controller("Ruban", &m, 0, 2)], 5);
        assert_eq!(OpenRgb::all(a).unwrap()[0].elements()[0].effects, [Effect::Static, Effect::Off]);
    }
    #[test]
    fn openrgb_uncontrollable_devices_are_skipped() {
        let (a, ..) = server(vec![controller("Sans LED", &full(), 0, 0), controller("Sans mode", &full()[..1], 0, 2)], 5);
        assert!(OpenRgb::all(a).unwrap().is_empty());
    }
    #[test]
    fn openrgb_identical_devices_get_distinct_ids() {
        let c = controller("Barrette", &full(), 0, 1);
        let (a, ..) = server(vec![c.clone(), c], 5);
        let v = OpenRgb::all(a).unwrap();
        assert_ne!(v[0].elements()[0].id, v[1].elements()[0].id);
    }
    #[test]
    fn openrgb_device_is_found_again_when_the_list_moves() {
        let (x, y) = (controller("Clavier X", &full(), 0, 1), controller("Nouveau", &full(), 0, 1));
        let (a, log, socks, list) = server(vec![x.clone()], 5);
        let mut d = OpenRgb::all(a).unwrap().remove(0);
        d.apply(&[Some(on(Effect::Static))], 60).unwrap();
        *list.lock().unwrap() = vec![y, x];
        for s in socks.lock().unwrap().iter_mut() { let _ = s.write_all(&packet_of(0, 100, &[])); }
        std::thread::sleep(Duration::from_millis(50));
        assert!(d.tick(0.0).is_err()); // l'ancien numero designerait un autre appareil
        settle(&log, 1);
        log.lock().unwrap().clear();
        d.reconnect().unwrap();
        d.apply(&[Some(on(Effect::Static))], 60).unwrap();
        d.tick(0.0).unwrap();
        assert!(settle(&log, 2).iter().all(|x| x.1 == 1));
    }
    #[test]
    fn openrgb_too_old_is_refused() {
        let (a, ..) = server(vec![], 2);
        assert!(OpenRgb::all(a).err().unwrap().contains("ancien"));
    }
}
