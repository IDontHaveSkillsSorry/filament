use serde::{Deserialize, Serialize};
use std::collections::HashMap;

pub type Rgb = [u8; 3];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Effect { Static, Breathing, Blink, Wave, Rainbow, Cycle, Sweep, Off }

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Look {
    /// false : aucune commande n'est envoyee a cet element.
    pub managed: bool,
    pub color: Rgb,
    pub color2: Rgb,
    pub effect: Effect,
    pub brightness: u8,
    pub speed: u8,
}

impl Default for Look {
    fn default() -> Self {
        Look { managed: false, color: [255, 122, 26], color2: [255, 59, 20], effect: Effect::Static, brightness: 80, speed: 40 }
    }
}

impl Look {
    pub fn sane(mut self) -> Self {
        self.brightness = self.brightness.min(100);
        self.speed = self.speed.min(100);
        self
    }
    /// Couleur attenuee par la luminosite.
    pub fn lit(&self, c: Rgb) -> Rgb {
        if self.effect == Effect::Off { return [0; 3]; }
        c.map(|v| (v as u16 * self.brightness as u16 / 100) as u8)
    }
    /// Duree d'un cycle d'animation en secondes.
    pub fn period(&self) -> f32 { 8.0 - 6.5 * self.speed as f32 / 100.0 }
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ElementInfo {
    pub id: String,
    pub device: String,
    pub name: String,
    pub effects: Vec<Effect>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Config {
    pub looks: HashMap<String, Look>,
    pub corsair_leds: u8,
    pub power: bool,
    /// Demarrer OpenRGB avec Filament. Faux au depart : OpenRGB contacte tous les appareils qu'il trouve.
    pub openrgb: bool,
    /// La proposition de demarrer en administrateur a deja ete faite.
    pub admin_asked: bool,
}

impl Default for Config {
    fn default() -> Self { Config { looks: HashMap::new(), corsair_leds: 60, power: true, openrgb: false, admin_asked: false } }
}

impl Config {
    /// None = element non gere.
    pub fn effective(&self, id: &str) -> Option<Look> {
        let mut l = self.looks.get(id)?.clone();
        if !l.managed { return None; }
        if !self.power { l.effect = Effect::Off; }
        Some(l)
    }
}

pub fn hue(h: f32) -> Rgb {
    let h = h.rem_euclid(1.0) * 6.0;
    let f = |n: f32| {
        let k = (n + h).rem_euclid(6.0);
        ((1.0 - (k.min(4.0 - k)).clamp(0.0, 1.0)) * 255.0) as u8
    };
    [f(5.0), f(3.0), f(1.0)]
}

pub fn mix(a: Rgb, b: Rgb, t: f32) -> Rgb {
    std::array::from_fn(|i| (a[i] as f32 + (b[i] as f32 - a[i] as f32) * t.clamp(0.0, 1.0)) as u8)
}

/// Couleur d'un effet logiciel a la position x (0..1) et au temps t (secondes).
pub fn sample(l: &Look, x: f32, t: f32) -> Rgb {
    let p = t / l.period();
    let osc = |v: f32| 0.5 - 0.5 * (v * std::f32::consts::TAU).cos();
    let c = match l.effect {
        Effect::Breathing => mix([0; 3], l.color, 0.04 + 0.96 * osc(p)),
        Effect::Blink => if p.fract() < 0.5 { l.color } else { [0; 3] },
        Effect::Wave => mix(l.color, l.color2, osc(x - p)),
        Effect::Rainbow => hue(x - p),
        Effect::Cycle => hue(p),
        Effect::Sweep => mix(l.color2, l.color, 1.0 - (x - osc(p)).abs() * 5.0),
        _ => l.color,
    };
    l.lit(c)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn older_config_never_starts_openrgb() {
        let c: Config = serde_json::from_str(r#"{"looks":{},"corsairLeds":60,"power":true}"#).unwrap();
        assert!(!c.openrgb);
    }
    #[test]
    fn hue_primaries() {
        assert_eq!(hue(0.0), [255, 0, 0]);
        assert_eq!(hue(1.0 / 3.0)[1], 255);
        assert_eq!(hue(2.0 / 3.0)[2], 255);
    }
    #[test]
    fn unmanaged_is_never_effective() {
        let mut c = Config::default();
        assert!(c.effective("x").is_none());
        c.looks.insert("x".into(), Look::default());
        assert!(c.effective("x").is_none());
    }
    #[test]
    fn power_off_blacks_out_managed_only() {
        let mut c = Config { power: false, ..Default::default() };
        c.looks.insert("a".into(), Look { managed: true, ..Default::default() });
        c.looks.insert("b".into(), Look::default());
        assert_eq!(c.effective("a").unwrap().effect, Effect::Off);
        assert!(c.effective("b").is_none());
    }
    #[test]
    fn brightness_scales() {
        let l = Look { brightness: 50, color: [200, 100, 0], ..Default::default() };
        assert_eq!(sample(&l, 0.0, 0.0), [100, 50, 0]);
    }
}
