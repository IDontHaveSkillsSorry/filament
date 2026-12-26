//! Pilotes HID. Protocoles etablis d'apres les sources du projet OpenRGB
//! (GPL-2.0-or-later, https://gitlab.com/CalcProgrammer1/OpenRGB).
use crate::model::*;
use hidapi::{HidApi, HidDevice};
use std::time::Duration;

pub type Res<T> = Result<T, String>;
fn err<E: std::fmt::Display>(e: E) -> String { e.to_string() }

pub trait Driver: Send {
    fn elements(&self) -> Vec<ElementInfo>;
    /// Un Look par element, dans l'ordre de elements(). None = ne pas toucher.
    fn apply(&mut self, looks: &[Option<Look>], corsair_leds: u8) -> Res<()>;
    /// Appele periodiquement ; renvoie le delai avant le prochain appel.
    fn tick(&mut self, _t: f32) -> Res<Duration> { Ok(IDLE) }
    fn reconnect(&mut self) -> Res<()>;
    /// Rend la main au materiel en quittant.
    fn release(&mut self) {}
    fn debounce(&self) -> Duration { Duration::from_millis(15) }
    /// Identifiants USB pris en charge, pour ecarter les doublons des voies universelles.
    fn usb(&self) -> Option<(u16, u16)> { None }
}

pub const IDLE: Duration = Duration::from_secs(20);

fn open(vid: u16, pid: u16, want: impl Fn(&hidapi::DeviceInfo) -> bool) -> Res<HidDevice> {
    let api = HidApi::new().map_err(err)?;
    let info = api.device_list()
        .find(|d| d.vendor_id() == vid && d.product_id() == pid && want(d))
        .ok_or("Appareil introuvable")?;
    info.open_device(&api).map_err(err)
}

pub fn el(id: &str, device: &str, name: &str, effects: &[Effect]) -> ElementInfo {
    ElementInfo { id: id.into(), device: device.into(), name: name.into(), effects: effects.to_vec() }
}

// ---------------------------------------------------------------- MSI
const MSI_LEN: usize = 185;
const MSI_ONBOARD: usize = 74;
const MSI_SAVE: usize = 184;
/// Connecteur JCORSAIR, absent de cette carte. Le controleur relit cet octet avec +4 :
/// le renvoyer tel quel le ferait grimper a chaque reglage. SignalRGB y envoie 0.
const MSI_CORSAIR_COUNT: usize = 62;
/// Decalages des zones : LED de carte, JRGB1, JRAINBOW1, JRAINBOW2.
const MSI_ZONES: [usize; 4] = [MSI_ONBOARD, 1, 31, 42];

pub struct Msi { dev: HidDevice, original: [u8; MSI_LEN], touched: bool }

/// Le micrologiciel 0.2 de cette carte est plus ancien que ceux acceptes par OpenRGB, mais SignalRGB
/// la pilote avec ce meme rapport 0x52. La taille exacte est verifiee a chaque lecture et
/// l'octet d'enregistrement reste toujours a zero.
fn msi_open() -> Res<HidDevice> { open(0x1462, 0x7C56, |d| d.usage_page() == 1) }

fn msi_read(dev: &HidDevice) -> Res<[u8; MSI_LEN]> {
    let mut b = [0u8; 200];
    b[0] = 0x52;
    let n = dev.get_feature_report(&mut b).map_err(err)?;
    if !(MSI_LEN..=MSI_LEN + 1).contains(&n) { return Err(format!("Paquet MSI inattendu ({n} octets)")); }
    let mut out = [0u8; MSI_LEN];
    out.copy_from_slice(&b[..MSI_LEN]);
    out[0] = 0x52;
    out[MSI_SAVE] = 0;
    out[MSI_CORSAIR_COUNT] = 0;
    Ok(out)
}

/// Desolidarise les zones synchronisees sans changer leur apparence.
fn msi_desync(p: &mut [u8; MSI_LEN]) {
    let ob: [u8; 10] = p[MSI_ONBOARD..MSI_ONBOARD + 10].try_into().unwrap();
    let copy = |p: &mut [u8; MSI_LEN], z: usize| {
        p[z..z + 8].copy_from_slice(&ob[..8]);
        p[z + 4] &= 0x7F;
        p[z + 8] = (p[z + 8] & 0x7F) | (ob[8] & 0x80);
    };
    if ob[4] & 0x80 != 0 { copy(p, 1); }
    if ob[8] & 0x02 != 0 { copy(p, 31); }
    if ob[8] & 0x04 != 0 { copy(p, 42); }
    p[MSI_ONBOARD + 4] &= 0x7F;
    p[MSI_ONBOARD + 8] &= !0x06;
}

fn msi_zone(p: &mut [u8; MSI_LEN], z: usize, l: &Look) {
    p[z] = match l.effect { Effect::Off => 0, Effect::Breathing => 2, Effect::Blink => 3, _ => 1 };
    p[z + 1..z + 4].copy_from_slice(&l.color);
    let speed = (l.speed / 34).min(2);
    p[z + 4] = (((l.brightness as u16 + 5) / 10) as u8) << 2 | speed;
    p[z + 5..z + 8].copy_from_slice(&l.color);
    p[z + 8] |= 0x80;
    p[z + 9] = 0;
}

pub fn msi_packet(original: &[u8; MSI_LEN], looks: &[Option<Look>]) -> [u8; MSI_LEN] {
    let mut p = *original;
    if looks.iter().all(Option::is_none) { return p; }
    msi_desync(&mut p);
    for (i, z) in MSI_ZONES.iter().enumerate() {
        if let Some(Some(l)) = looks.get(i) {
            msi_zone(&mut p, *z, l);
            if i == 0 {
                p[MSI_ONBOARD + 8] |= 0x01;
                for k in 1..=6 { msi_zone(&mut p, MSI_ONBOARD + 10 * k, l); }
            }
        }
    }
    p[MSI_SAVE] = 0; // jamais d'ecriture en memoire flash
    p
}

impl Msi {
    pub fn new() -> Res<Self> {
        let dev = msi_open()?;
        let original = msi_read(&dev)?;
        Ok(Msi { dev, original, touched: false })
    }
}

impl Driver for Msi {
    fn elements(&self) -> Vec<ElementInfo> {
        let fx = [Effect::Static, Effect::Breathing, Effect::Blink, Effect::Off];
        [("msi-board", "Carte"), ("msi-jrgb", "JRGB"), ("msi-rb1", "ARGB 1"), ("msi-rb2", "ARGB 2")]
            .iter().map(|(i, n)| el(i, "MSI B550-A PRO", n, &fx)).collect()
    }
    fn apply(&mut self, looks: &[Option<Look>], _: u8) -> Res<()> {
        let any = looks.iter().any(Option::is_some);
        if !any && !self.touched { return Ok(()); }
        // Mystic Light envoie l'etat courant puis le nouveau.
        let cur = msi_read(&self.dev)?;
        self.dev.send_feature_report(&cur).map_err(err)?;
        self.dev.send_feature_report(&msi_packet(&self.original, looks)).map_err(err)?;
        self.touched = any;
        Ok(())
    }
    fn usb(&self) -> Option<(u16, u16)> { Some((0x1462, 0x7C56)) }
    fn reconnect(&mut self) -> Res<()> { self.dev = msi_open()?; Ok(()) }
    fn release(&mut self) { let _ = self.apply(&vec![None; MSI_ZONES.len()], 0); }
    fn debounce(&self) -> Duration { Duration::from_millis(160) }
}

// ---------------------------------------------------------------- Corsair
/// Boitiers partageant le meme protocole : identifiant, nom, nombre de canaux.
const CORSAIR: [(u16, &str, usize); 7] = [
    (0x0C0B, "Lighting Node PRO", 2), (0x0C1A, "Lighting Node CORE", 1), (0x0C10, "Commander PRO", 2), (0x0C1E, "Corsair LS100", 1),
    (0x0C23, "Corsair LT100", 2), (0x1D00, "Obsidian 1000D", 2), (0x1D04, "SPEC-OMEGA RGB", 2),
];
pub struct Corsair { dev: HidDevice, model: (u16, &'static str, usize), last: Vec<Option<Look>>, leds: u8 }

fn corsair_elements((pid, name, channels): (u16, &str, usize)) -> Vec<ElementInfo> {
    let fx = [Effect::Static, Effect::Breathing, Effect::Wave, Effect::Rainbow, Effect::Cycle, Effect::Sweep, Effect::Blink, Effect::Off];
    (1..=channels).map(|c| {
        let id = if pid == 0x0C0B { format!("corsair-{c}") } else { format!("corsair-{pid:04x}-{c}") };
        el(&id, name, &if channels == 1 { "Canal".into() } else { format!("Canal {c}") }, &fx)
    }).collect()
}

fn corsair_effect(ch: u8, leds: u8, l: &Look) -> [u8; 65] {
    let mut b = [0u8; 65];
    let mode = match l.effect {
        Effect::Rainbow => 0x00, Effect::Breathing => 0x02, Effect::Wave => 0x03,
        Effect::Sweep => 0x06, Effect::Blink => 0x08, Effect::Cycle => 0x0A, _ => 0x04,
    };
    b[1] = 0x35;
    b[2] = ch;
    b[4] = leds;
    b[5] = mode;
    b[6] = 2 - (l.speed / 34).min(2);
    b[7] = 1;
    let off = l.effect == Effect::Off;
    let two = matches!(l.effect, Effect::Wave | Effect::Sweep);
    let c1 = if off { [0; 3] } else { l.color };
    let c2 = if off || matches!(l.effect, Effect::Breathing | Effect::Blink) { [0; 3] } else if two { l.color2 } else { l.color };
    b[0x0A..0x0D].copy_from_slice(&c1);
    b[0x0D..0x10].copy_from_slice(&c2);
    b
}

impl Corsair {
    pub fn all() -> Vec<Self> {
        CORSAIR.into_iter().filter_map(|m| Some(Corsair { dev: open(0x1B1C, m.0, |_| true).ok()?, model: m, last: vec![None; m.2], leds: 0 })).collect()
    }
    fn send(&self, b: &[u8; 65]) -> Res<()> {
        self.dev.write(b).map_err(err)?;
        let mut r = [0u8; 17];
        self.dev.read_timeout(&mut r, 15).map_err(err)?;
        Ok(())
    }
    fn cmd(&self, a: u8, b: u8, c: u8) -> Res<()> {
        let mut p = [0u8; 65];
        p[1] = a; p[2] = b; p[3] = c;
        self.send(&p)
    }
}

impl Driver for Corsair {
    fn elements(&self) -> Vec<ElementInfo> { corsair_elements(self.model) }
    fn usb(&self) -> Option<(u16, u16)> { Some((0x1B1C, self.model.0)) }
    fn apply(&mut self, looks: &[Option<Look>], leds: u8) -> Res<()> {
        let mut dirty = false;
        for ch in 0..self.model.2 {
            if looks[ch] == self.last[ch] && leds == self.leds { continue; }
            if let Some(l) = &looks[ch] {
                let c = ch as u8;
                self.cmd(0x37, c, 0)?;
                self.cmd(0x34, c, 0)?;
                self.cmd(0x38, c, 1)?;
                self.cmd(0x39, c, l.brightness)?;
                self.send(&corsair_effect(c, leds, l))?;
                dirty = true;
            }
            self.last[ch] = looks[ch].clone();
        }
        self.leds = leds;
        if dirty { self.cmd(0x33, 0xFF, 0)?; }
        Ok(())
    }
    /// Sans rappel sous 20 s, le boitier repasse sur son effet arc-en-ciel.
    fn tick(&mut self, _: f32) -> Res<Duration> {
        if self.last.iter().any(Option::is_some) { self.cmd(0x33, 0xFF, 0)?; }
        Ok(Duration::from_secs(8))
    }
    fn reconnect(&mut self) -> Res<()> { self.dev = open(0x1B1C, self.model.0, |_| true)?; self.last.fill(None); Ok(()) }
    fn debounce(&self) -> Duration { Duration::from_millis(40) }
}

// ---------------------------------------------------------------- Logitech
const SW: u8 = 0x0B; // identifiant logiciel, pour distinguer nos reponses de celles de G HUB

const G502: u16 = 0xC08B;
fn logi_ids(pid: u16, product: &str, zone: u8) -> (String, String) {
    if pid == G502 { return (format!("g502-{zone}"), "G502 HERO".into()); }
    let short = product.trim().trim_start_matches("Logitech ").trim_end_matches(" Gaming Mouse").trim();
    (format!("logi-{pid:04x}-{zone}"), if short.is_empty() { "Logitech".into() } else { short.into() })
}
struct Led { zone: u8, name: String, fx: Vec<(u8, u16)> }
pub struct Logitech { dev: HidDevice, pid: u16, name: String, feature: u8, leds: Vec<Led>, active: bool }

fn fap(dev: &HidDevice, feature: u8, func: u8, data: &[u8]) -> Res<[u8; 16]> {
    let mut b = [0u8; 20];
    b[..4].copy_from_slice(&[0x11, 0xFF, feature, func | SW]);
    b[4..4 + data.len()].copy_from_slice(data);
    dev.write(&b).map_err(err)?;
    for _ in 0..24 {
        let mut r = [0u8; 64];
        let n = dev.read_timeout(&mut r, 150).map_err(err)?;
        if n == 0 { break; }
        if r[2] == 0xFF && r[3] == feature && r[4] == (func | SW) { return Err(format!("L'appareil a refuse la commande (code {})", r[5])); }
        if r[2] == feature && r[3] == (func | SW) { return Ok(r[4..20].try_into().unwrap()); }
    }
    Err("L'appareil Logitech ne repond pas".into())
}

fn logi_effect(zone: u8, idx: u8, code: u16, l: &Look) -> [u8; 13] {
    let mut d = [0u8; 13];
    d[0] = zone;
    d[1] = idx;
    let ms = ((l.period() * 1000.0) as u16).to_be_bytes();
    let bright = l.brightness.max(1);
    match code {
        0x0003 => { d[7..9].copy_from_slice(&ms); d[9] = bright; }
        0x000A => { d[2..5].copy_from_slice(&l.color); d[5..7].copy_from_slice(&ms); d[8] = bright; }
        _ => d[2..5].copy_from_slice(&l.lit(l.color)),
    }
    d
}

impl Logitech {
    fn open(pid: u16) -> Res<HidDevice> { open(0x046D, pid, |d| d.usage_page() == 0xFF00 && d.usage() == 2) }
    /// Tout appareil Logitech filaire qui annonce lui-meme la fonction d'eclairage 0x8070.
    pub fn all() -> Vec<Self> {
        let Ok(api) = HidApi::new() else { return vec![] };
        let mut seen = vec![];
        api.device_list().filter(|d| d.vendor_id() == 0x046D && d.usage_page() == 0xFF00 && d.usage() == 2).filter_map(|d| {
            let pid = d.product_id();
            if seen.contains(&pid) { return None; }
            seen.push(pid);
            Self::new(pid, d.product_string().unwrap_or("Logitech")).ok()
        }).collect()
    }
    fn new(pid: u16, name: &str) -> Res<Self> {
        let dev = Self::open(pid)?;
        let feature = fap(&dev, 0, 0x00, &[0x80, 0x70])?[0];
        if feature == 0 { return Err("Eclairage non reconnu".into()); }
        let count = fap(&dev, feature, 0x00, &[])?[0].min(8);
        let mut leds = vec![];
        for i in 0..count {
            let r = fap(&dev, feature, 0x10, &[i])?;
            let name = match (r[1] as u16) << 8 | r[2] as u16 { 1 if pid == G502 => "DPI".into(), 2 => "Logo".into(), _ => format!("Zone {}", i + 1) };
            let mut fx = vec![];
            for k in 0..r[3].min(16) {
                let e = fap(&dev, feature, 0x20, &[i, k])?;
                fx.push((k, (e[2] as u16) << 8 | e[3] as u16));
            }
            leds.push(Led { zone: i, name, fx });
        }
        if leds.is_empty() { return Err("Aucune LED annoncee".into()); }
        Ok(Logitech { dev, pid, name: name.into(), feature, leds, active: false })
    }
}

impl Driver for Logitech {
    fn elements(&self) -> Vec<ElementInfo> {
        self.leds.iter().map(|l| {
            let has = |c| l.fx.iter().any(|f| f.1 == c);
            let mut fx = vec![Effect::Static];
            if has(0x0A) { fx.push(Effect::Breathing); }
            if has(0x03) { fx.push(Effect::Cycle); }
            fx.push(Effect::Off);
            let (id, device) = logi_ids(self.pid, &self.name, l.zone);
            el(&id, &device, &l.name, &fx)
        }).collect()
    }
    fn apply(&mut self, looks: &[Option<Look>], _: u8) -> Res<()> {
        let any = looks.iter().any(Option::is_some);
        if any != self.active {
            fap(&self.dev, self.feature, 0x80, &[any as u8, any as u8])?;
            self.active = any;
        }
        for (led, look) in self.leds.iter().zip(looks) {
            let Some(l) = look else { continue };
            let want = match l.effect { Effect::Breathing => 0x0A, Effect::Cycle => 0x03, _ => 0x01 };
            let (idx, code) = led.fx.iter().find(|f| f.1 == want).or_else(|| led.fx.iter().find(|f| f.1 == 1)).copied()
                .ok_or("Effet absent de l'appareil")?;
            fap(&self.dev, self.feature, 0x30, &logi_effect(led.zone, idx, code, l))?;
        }
        Ok(())
    }
    fn reconnect(&mut self) -> Res<()> { self.dev = Self::open(self.pid)?; self.active = false; Ok(()) }
    fn usb(&self) -> Option<(u16, u16)> { Some((0x046D, self.pid)) }
    fn release(&mut self) { if self.active { let _ = fap(&self.dev, self.feature, 0x80, &[0, 0]); } }
}

// ---------------------------------------------------------------- SteelSeries
const APEX_LEN: usize = 643;
const ROWS: [&[(u8, f32)]; 6] = [
    &[(0x29, 0.0), (0x3A, 2.0), (0x3B, 3.0), (0x3C, 4.0), (0x3D, 5.0), (0x3E, 6.5), (0x3F, 7.5), (0x40, 8.5), (0x41, 9.5), (0x42, 11.0), (0x43, 12.0), (0x44, 13.0), (0x45, 14.0), (0x46, 15.3), (0x47, 16.3), (0x48, 17.3)],
    &[(0x35, 0.0), (0x1E, 1.0), (0x1F, 2.0), (0x20, 3.0), (0x21, 4.0), (0x22, 5.0), (0x23, 6.0), (0x24, 7.0), (0x25, 8.0), (0x26, 9.0), (0x27, 10.0), (0x2D, 11.0), (0x2E, 12.0), (0x89, 13.0), (0x2A, 13.5), (0x49, 15.3), (0x4A, 16.3), (0x4B, 17.3)],
    &[(0x2B, 0.3), (0x14, 1.5), (0x1A, 2.5), (0x08, 3.5), (0x15, 4.5), (0x17, 5.5), (0x1C, 6.5), (0x18, 7.5), (0x0C, 8.5), (0x12, 9.5), (0x13, 10.5), (0x2F, 11.5), (0x30, 12.5), (0x31, 13.6), (0x4C, 15.3), (0x4D, 16.3), (0x4E, 17.3)],
    &[(0x39, 0.4), (0x04, 1.8), (0x16, 2.8), (0x07, 3.8), (0x09, 4.8), (0x0A, 5.8), (0x0B, 6.8), (0x0D, 7.8), (0x0E, 8.8), (0x0F, 9.8), (0x33, 10.8), (0x34, 11.8), (0x32, 12.8), (0x28, 13.6)],
    &[(0xE1, 0.2), (0x64, 1.3), (0x1D, 2.3), (0x1B, 3.3), (0x06, 4.3), (0x19, 5.3), (0x05, 6.3), (0x11, 7.3), (0x10, 8.3), (0x36, 9.3), (0x37, 10.3), (0x38, 11.3), (0x87, 12.3), (0xE5, 13.2), (0x52, 16.3)],
    &[(0xE0, 0.1), (0xE3, 1.4), (0xE2, 2.6), (0x8B, 3.6), (0x2C, 6.3), (0x8A, 8.6), (0x88, 9.4), (0xE6, 10.1), (0xE7, 11.3), (0xF0, 12.5), (0xE4, 13.7), (0x50, 15.3), (0x51, 16.3), (0x4F, 17.3)],
];

pub fn apex_packet(l: &Look, t: f32) -> [u8; APEX_LEN] {
    let mut b = [0u8; APEX_LEN];
    b[1] = 0x40;
    let mut n = 0;
    for (code, x) in ROWS.iter().flat_map(|r| r.iter()) {
        let o = 3 + n * 4;
        b[o] = *code;
        b[o + 1..o + 4].copy_from_slice(&sample(l, x / 17.3, t));
        n += 1;
    }
    b[2] = n as u8;
    b
}

pub struct Apex { dev: HidDevice, look: Option<Look>, active: bool }

impl Apex {
    fn open() -> Res<HidDevice> { open(0x1038, 0x1642, |d| d.interface_number() == 1) }
    pub fn new() -> Res<Self> { Ok(Apex { dev: Self::open()?, look: None, active: false }) }
}

impl Driver for Apex {
    fn elements(&self) -> Vec<ElementInfo> {
        vec![el("apex", "Apex Pro TKL", "Clavier", &[Effect::Static, Effect::Breathing, Effect::Wave, Effect::Rainbow, Effect::Cycle, Effect::Sweep, Effect::Blink, Effect::Off])]
    }
    fn apply(&mut self, looks: &[Option<Look>], _: u8) -> Res<()> {
        self.look = looks[0].clone();
        let mut b = [0u8; 65];
        if self.look.is_some() && !self.active {
            b[1] = 0x4B;
            self.dev.send_feature_report(&b).map_err(err)?;
            self.active = true;
        } else if self.look.is_none() && self.active {
            b[1] = 0x41; // retour au profil enregistre dans le clavier
            self.dev.write(&b).map_err(err)?;
            self.active = false;
        }
        Ok(())
    }
    fn tick(&mut self, t: f32) -> Res<Duration> {
        let Some(l) = &self.look else { return Ok(IDLE) };
        self.dev.send_feature_report(&apex_packet(l, t)).map_err(err)?;
        Ok(if matches!(l.effect, Effect::Static | Effect::Off) { IDLE } else { Duration::from_millis(33) })
    }
    fn reconnect(&mut self) -> Res<()> { self.dev = Self::open()?; self.active = false; Ok(()) }
    fn usb(&self) -> Option<(u16, u16)> { Some((0x1038, 0x1642)) }
    fn release(&mut self) { let _ = self.apply(&[None], 0); }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn on(e: Effect) -> Look { Look { managed: true, effect: e, color: [10, 20, 30], color2: [1, 2, 3], brightness: 100, speed: 100 } }
    fn board() -> [u8; MSI_LEN] {
        let mut o: [u8; MSI_LEN] = std::array::from_fn(|i| i as u8);
        o[0] = 0x52;
        o[MSI_ONBOARD + 4] = 0x28;
        o[MSI_ONBOARD + 8] = 0x81;
        o[MSI_SAVE] = 1;
        o
    }
    #[test]
    fn msi_untouched_zones_keep_their_bytes() {
        let o = board();
        let p = msi_packet(&o, &[None, Some(on(Effect::Static)), None, None]);
        assert_eq!(p[1..4], [1, 10, 20]);
        assert_eq!(p[11..MSI_SAVE], o[11..MSI_SAVE]);
    }
    #[test]
    fn msi_never_saves_to_flash() {
        for i in 0..4 {
            let mut l = vec![None; 4];
            l[i] = Some(on(Effect::Breathing));
            assert_eq!(msi_packet(&board(), &l)[MSI_SAVE], 0);
        }
    }
    #[test]
    fn msi_desync_keeps_appearance() {
        let mut o = board();
        o[MSI_ONBOARD + 8] |= 0x02;
        let p = msi_packet(&o, &[Some(on(Effect::Off)), None, None, None]);
        assert_eq!(p[31..35], o[MSI_ONBOARD..MSI_ONBOARD + 4]);
        assert_eq!(p[MSI_ONBOARD + 8] & 0x06, 0);
        assert_eq!(p[31 + 10], o[31 + 10]); // nombre de LED conserve
    }
    #[test]
    fn msi_board_covers_six_leds() {
        let p = msi_packet(&board(), &[Some(on(Effect::Static)), None, None, None]);
        for k in 0..=6 { assert_eq!(p[MSI_ONBOARD + 10 * k + 1..MSI_ONBOARD + 10 * k + 4], [10, 20, 30]); }
        assert_eq!(p[MSI_ONBOARD + 4], 10 << 2 | 2);
    }
    #[test]
    fn corsair_layout() {
        let b = corsair_effect(1, 60, &on(Effect::Wave));
        assert_eq!(b[..9], [0, 0x35, 1, 0, 60, 3, 0, 1, 0]);
        assert_eq!(b[10..16], [10, 20, 30, 1, 2, 3]);
        assert_eq!(corsair_effect(0, 60, &on(Effect::Off))[10..16], [0; 6]);
    }
    #[test]
    fn corsair_models_keep_existing_ids() {
        let ids = |i: usize| corsair_elements(CORSAIR[i]).into_iter().map(|e| e.id).collect::<Vec<_>>();
        assert_eq!(ids(0), ["corsair-1", "corsair-2"]);
        assert_eq!(ids(1), ["corsair-0c1a-1"]);
    }
    #[test]
    fn logitech_models_keep_existing_ids() {
        assert_eq!(logi_ids(0xC08B, "G502 HERO Gaming Mouse", 1), ("g502-1".into(), "G502 HERO".into()));
        assert_eq!(logi_ids(0xC083, "G403 Prodigy Gaming Mouse", 0), ("logi-c083-0".into(), "G403 Prodigy".into()));
    }
    #[test]
    fn logitech_layout() {
        assert_eq!(logi_effect(1, 4, 1, &on(Effect::Static))[..5], [1, 4, 10, 20, 30]);
        let c = logi_effect(0, 2, 3, &on(Effect::Cycle));
        assert_eq!(c[7..10], [0x05, 0xDC, 100]); // 1500 ms
    }
    #[test]
    fn apex_layout() {
        let b = apex_packet(&on(Effect::Static), 0.0);
        let n = b[2] as usize;
        assert_eq!(b[1], 0x40);
        assert!(3 + n * 4 <= APEX_LEN);
        assert!((0..n).all(|i| b[4 + i * 4..7 + i * 4] == [10, 20, 30]));
        let mut codes: Vec<u8> = (0..n).map(|i| b[3 + i * 4]).collect();
        codes.sort();
        codes.dedup();
        assert_eq!(codes.len(), n);
    }
}

/// Sonde materielle, sans changement d'eclairage : cargo test probe -- --ignored --nocapture
#[cfg(test)]
#[test]
#[ignore]
fn probe() {
    fn show(n: &str, r: Res<Vec<ElementInfo>>) {
        match r { Ok(e) => e.iter().for_each(|e| println!("{n}: {} {} {:?}", e.id, e.name, e.effects)), Err(e) => println!("{n}: ERREUR {e}") }
    }
    if let Ok(d) = open(0x1462, 0x7C56, |d| d.usage_page() == 1) {
        for c in [0xB0u8, 0xB6] {
            let mut q = [0xCCu8; 64];
            q[0] = 1; q[1] = c;
            let mut r = [0u8; 64];
            println!("MSI {c:02X}: {:?} {:?} {:02X?}", d.write(&q), d.read_timeout(&mut r, 500), &r[..12]);
        }
        println!("MSI etat: {:02X?}", msi_read(&d));
    }
    show("MSI", Msi::new().map(|d| { println!("MSI etat: {:02X?}", d.original); d.elements() }));
    show("GPU", crate::bus::Gpu::new().map(|d| { for r in [0x22u8, 0x30, 0x31, 0x32, 0x36, 0x38] { println!("GPU {r:02X} = {:02X?}", d.get(r)); } d.elements() }));
    show("RAM", crate::bus::Ram::new().map(|d| d.elements()));
    for d in Corsair::all() { show("Corsair", Ok(d.elements())); }
    show("Apex", Apex::new().map(|d| d.elements()));
    for d in Logitech::all() { show("Logitech", Ok(d.elements())); }
    for d in crate::universal::lamp_arrays(&Default::default()) { show("LampArray", Ok(d.elements())); }
    let t = crate::universal::Taken { hid: vec![(0x046D, G502)], ..Default::default() };
    println!("LampArray sans doublon : {}", crate::universal::lamp_arrays(&t).len());
}

/// Essai reel : bleu 3 s, puis restitution.
#[cfg(test)]
fn try_live<D: Driver>(name: &str, d: Res<D>) {
    let mut d = d.expect(name);
    let l = Look { managed: true, effect: Effect::Wave, color: [0, 90, 255], color2: [0, 214, 168], brightness: 80, speed: 70 };
    let n = d.elements().len();
    d.apply(&vec![Some(l); n], 60).expect("apply");
    let t = std::time::Instant::now();
    let mut frames = 0;
    while t.elapsed().as_secs() < 3 {
        let w = d.tick(t.elapsed().as_secs_f32()).expect("tick");
        frames += 1;
        std::thread::sleep(w.min(Duration::from_secs(1)));
    }
    d.apply(&vec![None; n], 60).expect("rendre la main");
    d.release();
    println!("{name}: OK, {n} element(s), {frames} envois");
}
#[cfg(test)] #[test] #[ignore] fn live_apex() { try_live("Apex", Apex::new()); }
#[cfg(test)] #[test] #[ignore] fn live_g502() { try_live("G502", Logitech::all().into_iter().next().ok_or("absente".into())); }
#[cfg(test)] #[test] #[ignore] fn live_corsair() { try_live("Corsair", Corsair::all().into_iter().next().ok_or("absent".into())); }
#[cfg(test)] #[test] #[ignore] fn live_gpu() {
    let g = crate::bus::Gpu::new().expect("GPU");
    let read = |g: &crate::bus::Gpu| [0x36u8, 0x38, 0x30, 0x31, 0x32, 0x22].map(|r| g.get(r).unwrap());
    let before = read(&g);
    try_live("GPU", Ok(g));
    let after = read(&crate::bus::Gpu::new().unwrap());
    println!("GPU avant {before:02X?} apres {after:02X?}");
    assert_eq!(before, after);
}
#[cfg(test)] #[test] #[ignore] fn live_ram() { try_live("RAM", crate::bus::Ram::new()); }
/// Chaque zone est reglee, relue, puis l'etat de depart est remis et compare.
#[cfg(test)] #[test] #[ignore] fn live_msi() {
    let mut d = Msi::new().expect("MSI");
    let before = d.original;
    let l = Look { managed: true, effect: Effect::Static, color: [0, 90, 255], brightness: 80, ..Default::default() };
    d.apply(&vec![Some(l); 4], 60).expect("apply");
    let on = msi_read(&d.dev).expect("relecture");
    std::thread::sleep(Duration::from_secs(3));
    d.release();
    let after = msi_read(&d.dev).expect("relecture finale");
    println!("avant  {before:02X?}\nallume {on:02X?}\napres  {after:02X?}");
    for z in MSI_ZONES { assert_eq!(on[z..z + 4], [1, 0, 90, 255], "zone {z}"); }
    assert_eq!(before, after);
    let mut raw = [0u8; 200];
    raw[0] = 0x52;
    d.dev.get_feature_report(&mut raw).unwrap();
    assert_eq!(raw[MSI_CORSAIR_COUNT], 4, "octet JCORSAIR stable");
}
#[cfg(test)] #[test] #[ignore] fn live_lamp() { try_live("LampArray", crate::universal::lamp_arrays(&Default::default()).into_iter().next().ok_or("absent".into())); }
