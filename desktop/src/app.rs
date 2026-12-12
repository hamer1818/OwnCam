//! egui arayuzu: solda canli goruntu, sagda telefon ayarlari.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use crate::discovery::Discovery;
use crate::phone::{Phone, Status};
use crate::photo;
use crate::receiver::{EffectShared, FrameSlot};
use crate::model_indir::{self, Durum as IndirmeDurumu};
use crate::seg::effects::{
    Background, Settings as EffectSettings, KALITELI_KESKINLIK, VARSAYILAN_KESKINLIK,
};
use crate::seg::gpu::Model;
use crate::sink;
use crate::supervisor::Supervisor;

pub const RESOLUTIONS: [(u32, u32); 3] = [(640, 480), (1280, 720), (1920, 1080)];
pub const FPS_OPTIONS: [u32; 4] = [15, 24, 30, 60];
pub const ROTATIONS: [i32; 4] = [0, 90, 180, 270];
/// Anahtarlar Android tarafindaki `StreamConfig.FrameMode` ile ayni olmali.
pub const FRAME_MODES: [(&str, &str); 2] = [
    ("telefona-uy", "Telefona uy (dikeyde dikey)"),
    ("tam-kadraj", "Tam kadraj (kirpma yok)"),
];

/// Maske kapsami bunun altindaysa arayuz "kisi bulunamadi" diyor.
///
/// Deger olcumden: modelin bas-omuz cercevesinde urettigi maskenin ortalamasi
/// %50 civari, kisiyi bulamadigi asiri yakin cekimde %0,1. Esik ikisinin cok
/// altinda ve uzaktaki kucuk bir kisiyi eleyecek kadar da dusuk.
pub const COVERAGE_WARN: f32 = 0.02;

pub const EFFECT_MODES: [&str; 4] = [
    "Kapali",
    "Arka plani bulaniklastir",
    "Duz renk",
    "Fotograf",
];

const PREVIEW_PIXELS: u32 = 640 * 360;
/// Onizlemeye 30 fps gerekmiyor; sanal kamera her kareyi almaya devam ediyor.
const PREVIEW_FPS: u32 = 15;

/// Arka plan efektinin arayuzdeki hali. Yalnizca acik/kapali gecisi boru
/// hattini degistiriyor; kalan ayarlar akisi kesmeden canli uygulaniyor.
#[derive(Debug, Clone, PartialEq)]
pub struct EffectUi {
    pub mode: usize,
    pub blur: f32,
    pub color: [f32; 3],
    pub sharpness: f32,
    pub photo: String,
    /// Kaliteli agin (RVM) ONNX dosyasi. Bos ise gomulu hizli ag kullaniliyor.
    /// Depoda agirlik yok - lisansi farkli, kullanici kendisi indiriyor.
    pub model_path: String,
}

impl Default for EffectUi {
    fn default() -> Self {
        Self {
            mode: 0,
            blur: 0.6,
            color: [0.05, 0.35, 0.6],
            sharpness: VARSAYILAN_KESKINLIK,
            photo: String::new(),
            model_path: String::new(),
        }
    }
}

/// Kaliteli agin agirlik dosyasinin adi (RVM'nin kendi surum adiyla ayni).
pub const MODEL_DOSYASI: &str = "rvm_mobilenetv3_fp32.onnx";

/// Secili ag icin olculen kenar sertligi. Iki agin ciktisi ayni sey degil
/// (olasilik / alfa), dogru deger de ayni degil; ag degisince kaydirac da
/// buna geliyor.
pub fn onerilen_keskinlik(model: &Model) -> f32 {
    match model {
        Model::Hizli => VARSAYILAN_KESKINLIK,
        Model::Kaliteli { .. } => KALITELI_KESKINLIK,
    }
}

/// Agirliklarin kendiliginden arandigi dizin: `$XDG_DATA_HOME/owncam`, yoksa
/// `~/.local/share/owncam`. Ikisi de yoksa `None`.
pub fn model_veri_dizini() -> Option<std::path::PathBuf> {
    let veri = match std::env::var_os("XDG_DATA_HOME") {
        Some(d) if !d.is_empty() => std::path::PathBuf::from(d),
        _ => std::path::PathBuf::from(std::env::var_os("HOME")?).join(".local/share"),
    };
    Some(veri.join("owncam"))
}

/// Dizinde agirlik dosyasi varsa yolu. Kullanicinin her acilista "ONNX sec"
/// yapmasi gerekmesin diye: dosyayi bir kez standart yere koymak yetiyor.
/// Agirlik depoda dagitilmiyor (GPL-3.0); bu yalnizca **var olan** dosyayi
/// bulur.
pub fn varsayilan_model_yolu(dizin: &std::path::Path) -> Option<String> {
    let yol = dizin.join(MODEL_DOSYASI);
    yol.is_file().then(|| yol.to_string_lossy().into_owned())
}

impl EffectUi {
    /// Baslangic efektini ortamdan al: `OWNCAM_EFFECT=bulanik|renk|foto`
    /// ve foto icin `OWNCAM_EFFECT_PHOTO=/yol/foto.jpg`. Arayuzden secim
    /// yapmadan da acilabilsin diye; testler de bunu kullaniyor.
    ///
    /// Ag: `OWNCAM_MODEL` verilmisse o; verilmemisse agirlik standart
    /// dizinde duruyorsa kaliteli ag kendiliginden secilir (bkz.
    /// [`varsayilan_model_yolu`]); hicbiri yoksa gomulu hizli ag.
    pub fn from_env() -> Self {
        let mut ui = Self::default();
        if let Ok(mode) = std::env::var("OWNCAM_EFFECT") {
            ui.mode = Self::mode_index(&mode);
        }
        if let Ok(path) = std::env::var("OWNCAM_EFFECT_PHOTO") {
            ui.photo = path;
        }
        if let Ok(path) = std::env::var("OWNCAM_MODEL") {
            ui.model_path = path;
        } else if let Some(path) = model_veri_dizini().as_deref().and_then(varsayilan_model_yolu) {
            ui.model_path = path;
        }
        ui.sharpness = onerilen_keskinlik(&ui.model());
        ui
    }

    /// Ortam degiskenindeki adi indekse cevir; taninmayan ad efekti acmaz.
    pub fn mode_index(name: &str) -> usize {
        match name.trim().to_lowercase().as_str() {
            "bulanik" | "blur" => 1,
            "renk" | "color" => 2,
            "foto" | "fotograf" | "image" => 3,
            _ => 0,
        }
    }

    pub fn enabled(&self) -> bool {
        self.mode != 0
    }

    pub fn background(&self) -> Background {
        match self.mode {
            1 => Background::Blur(self.blur),
            2 => Background::Color(self.color),
            3 => Background::Image,
            _ => Background::Off,
        }
    }

    /// Secili ag. Yol bossa gomulu olan.
    pub fn model(&self) -> Model {
        let yol = self.model_path.trim();
        if yol.is_empty() {
            Model::Hizli
        } else {
            Model::Kaliteli {
                yol: yol.into(),
                oran: std::env::var("OWNCAM_ORAN")
                    .ok()
                    .and_then(|v| v.parse().ok())
                    .unwrap_or(0.375),
            }
        }
    }

    pub fn settings(&self) -> EffectSettings {
        EffectSettings {
            background: self.background(),
            sharpness: self.sharpness,
        }
    }
}

pub struct OwnCamApp {
    phone: Option<Phone>,
    status: Option<Status>,
    /// Telefona gonderilecek ayarlar; arayuzden duzenleniyor.
    settings: Settings,
    /// Telefondan gelen degerleri arayuze yansitirken kendi degisikligimizi
    /// geri gondermemek icin bayrak.
    applying: bool,

    frame: Arc<FrameSlot>,
    texture: Option<egui::TextureHandle>,
    texture_size: (u32, u32),

    receiver_state: Arc<Mutex<String>>,
    status_line: String,
    host_input: String,

    /// Yoklama ve alici yasam dongusu **kendi is parcaciginda**; arayuzun
    /// gorunur olmasina bagli degil. Bkz. `supervisor`.
    supervisor: Supervisor,
    /// En son ozumsenen durum surumu; ayni durumu tekrar ozumseyip
    /// kullanicinin duzenlemesini geri almayalim.
    last_generation: u64,

    sink_name: Option<String>,
    /// Arka plan efekti: arayuzdeki hali ve isleyiciyle paylasilan durum.
    effect: EffectUi,
    effects: Arc<Mutex<EffectShared>>,
    photo_state: Arc<Mutex<String>>,
    /// RVM agirliklarinin indirme durumu ("Ag" bolumundeki tus).
    indirme: model_indir::Paylasilan,
    discovery: Discovery,
    /// Kesif bir telefon buldugunda kendiliginden baglan - ama yalnizca
    /// kullanici/parametre bir secim yapmamissa; secimi ezmeyelim.
    auto_connected: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Settings {
    pub resolution: usize,
    pub fps: usize,
    pub rotation: usize,
    pub frame_mode: usize,
    pub auto_rotate: bool,
    pub front: bool,
    pub exposure_lock: bool,
    pub focus_lock: bool,
    pub adaptive_bitrate: bool,
    pub phone_preview: bool,
    /// Goruntuyu yatayda ters cevir. Telefon tarafinda, GL matrisinde.
    pub mirror: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            resolution: 1,
            fps: 2,
            rotation: 0,
            frame_mode: 0,
            auto_rotate: true,
            front: true,
            exposure_lock: false,
            focus_lock: false,
            adaptive_bitrate: true,
            phone_preview: true,
            mirror: false,
        }
    }
}

impl Settings {
    fn to_params(&self) -> Vec<(&'static str, String)> {
        let (w, h) = RESOLUTIONS[self.resolution];
        let mut params = vec![
            ("width", w.to_string()),
            ("height", h.to_string()),
            ("fps", FPS_OPTIONS[self.fps].to_string()),
            ("mode", FRAME_MODES[self.frame_mode].0.to_string()),
            ("auto", bit(self.auto_rotate)),
            ("front", bit(self.front)),
            ("exposure", bit(self.exposure_lock)),
            ("focus", bit(self.focus_lock)),
            ("adaptive", bit(self.adaptive_bitrate)),
            ("preview", bit(self.phone_preview)),
            ("mirror", bit(self.mirror)),
        ];
        // Otomatikken donusu gondermiyoruz: telefon zaten kendi fiziksel
        // yonunden belirliyor, gonderirsek bir sonraki yon okumasi hemen
        // geri alir ve akis bosuna yeniden kurulur.
        if !self.auto_rotate {
            params.push(("rotation", ROTATIONS[self.rotation].to_string()));
        }
        params
    }
}

fn bit(value: bool) -> String {
    if value { "1".into() } else { "0".into() }
}

impl OwnCamApp {
    pub fn new(cc: &eframe::CreationContext<'_>, host: Option<String>) -> Self {
        let detected = sink::detect();
        let sink_name = detected.as_ref().map(|s| s.name());
        drop(detected);

        // Kesif arka planda surekli calisir: telefon uygulama acildiktan sonra
        // da yayina baslayabilir, tek seferlik tarama bunu kaciriyordu.
        let ctx = cc.egui_ctx.clone();
        let discovery = Discovery::start(move || ctx.request_repaint());
        let host_given = host.is_some();

        // Gozetmen once kurulur: kare yuvasi ve efekt durumu onunla paylasiliyor.
        let frame = Arc::new(FrameSlot::default());
        let receiver_state = Arc::new(Mutex::new(String::new()));
        let effects = Arc::new(Mutex::new(EffectShared::default()));
        let effect = EffectUi::from_env();
        let ctx = cc.egui_ctx.clone();
        let supervisor = Supervisor::start(
            host.clone(),
            PREVIEW_PIXELS,
            PREVIEW_FPS,
            frame.clone(),
            receiver_state.clone(),
            effects.clone(),
            discovery.hosts_fn(),
            move || ctx.request_repaint(),
        );
        supervisor.set_effects(effect.enabled(), effect.model());

        let mut app = Self {
            phone: host.clone().map(Phone::new),
            status: None,
            settings: Settings::default(),
            applying: false,
            frame,
            texture: None,
            texture_size: (0, 0),
            receiver_state,
            status_line: match &host {
                Some(h) => format!("telefon: {h}"),
                None => "araniyor (mDNS)...".into(),
            },
            host_input: host.unwrap_or_default(),
            supervisor,
            last_generation: 0,
            sink_name,
            effect,
            effects,
            photo_state: Arc::new(Mutex::new(String::new())),
            indirme: Arc::new(Mutex::new(model_indir::Durum::Bekliyor)),
            discovery,
            // Elle adres verildiyse kesif secimi ezmesin.
            auto_connected: host_given,
        };
        if app.effect.mode == 3 && !app.effect.photo.is_empty() {
            app.load_photo(app.effect.photo.clone());
        }
        app.texture = Some(cc.egui_ctx.load_texture(
            "kare",
            egui::ColorImage::new([2, 2], egui::Color32::from_gray(20)),
            egui::TextureOptions::LINEAR,
        ));
        app
    }

    fn apply_settings(&self) {
        let Some(phone) = self.phone.clone() else {
            return;
        };
        let params = self.settings.to_params();
        std::thread::spawn(move || {
            let _ = phone.configure(&params);
        });
    }

    /// Telefonun bildirdigi degerleri arayuze yansit.
    fn absorb(&mut self, status: &Status) {
        self.applying = true;
        if let Some(res) = status.resolution.as_deref() {
            if let Some((w, h)) = res.split_once('x') {
                if let (Ok(w), Ok(h)) = (w.parse::<u32>(), h.parse::<u32>()) {
                    if let Some(i) = RESOLUTIONS.iter().position(|&r| r == (w, h)) {
                        self.settings.resolution = i;
                    }
                }
            }
        }
        if let Some(i) = FPS_OPTIONS.iter().position(|&f| f == status.fps) {
            self.settings.fps = i;
        }
        if let Some(i) = ROTATIONS.iter().position(|&r| r == status.image_rotation) {
            self.settings.rotation = i;
        }
        if let Some(mode) = status.frame_mode.as_deref() {
            if let Some(i) = FRAME_MODES.iter().position(|&(k, _)| k == mode) {
                self.settings.frame_mode = i;
            }
        }
        self.settings.auto_rotate = status.auto_rotate;
        self.settings.front = status.camera.as_deref() == Some("front");
        self.settings.exposure_lock = status.exposure_locked;
        self.settings.focus_lock = status.focus_locked;
        self.settings.adaptive_bitrate = status.adaptive_bitrate;
        self.settings.phone_preview = status.preview;
        self.settings.mirror = status.mirror;
        self.applying = false;
    }

    fn upload_frame(&mut self, ctx: &egui::Context) {
        let Some(frame) = self.frame.take() else {
            return;
        };
        let size = [frame.width as usize, frame.height as usize];
        if size[0] * size[1] * 4 != frame.rgba.len() {
            return; // boyut degisimi sirasindaki yarim kare
        }
        let image = egui::ColorImage::from_rgba_unmultiplied(size, &frame.rgba);
        match &mut self.texture {
            Some(texture) if self.texture_size == (frame.width, frame.height) => {
                texture.set(image, egui::TextureOptions::LINEAR);
            }
            slot => {
                *slot = Some(ctx.load_texture("kare", image, egui::TextureOptions::LINEAR));
                self.texture_size = (frame.width, frame.height);
            }
        }
    }
}

impl eframe::App for OwnCamApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        // Kesif bir telefon bulduysa kendiliginden baglan.
        if !self.auto_connected {
            if let Some(host) = self.discovery.first() {
                self.phone = Some(Phone::new(host.clone()));
                self.host_input = host;
                self.auto_connected = true;
                self.supervisor.set_host(self.phone.as_ref().map(|p| p.host.clone()));
            }
        }

        // Gozetmen kendi is parcaciginda yokluyor; burada yalnizca yeni bir
        // durum gelmisse arayuze yansitiyoruz.
        // Gozetmen telefonu yeni adresine izlemis olabilir; komutlar da oraya gitsin.
        if let Some(host) = self.supervisor.host() {
            if self.phone.as_ref().map(|p| p.host.as_str()) != Some(host.as_str()) {
                self.phone = Some(Phone::new(host.clone()));
                self.host_input = host;
            }
        }

        let (status, generation) = self.supervisor.status();
        if generation != self.last_generation {
            self.last_generation = generation;
            if let Some(status) = status {
                self.absorb(&status);
                self.status_line = match self.phone.as_ref() {
                    Some(p) => format!("telefon: {}", p.host),
                    None => String::new(),
                };
                self.status = Some(status);
            }
            if let Some(e) = self.supervisor.error() {
                self.status_line = e;
            }
        }

        self.upload_frame(ctx);

        egui::SidePanel::right("ayarlar")
            .default_width(300.0)
            .show(ctx, |ui| self.settings_panel(ui));

        egui::CentralPanel::default().show(ctx, |ui| self.video_panel(ui));

        // Kare gelmese de durum satiri ve sayaclar tazelensin.
        ctx.request_repaint_after(Duration::from_millis(500));
    }
}

impl OwnCamApp {
    fn video_panel(&mut self, ui: &mut egui::Ui) {
        let available = ui.available_size();
        if let Some(texture) = &self.texture {
            let [tw, th] = texture.size();
            if tw > 2 && th > 2 {
                // En-boy orani korunarak sigdir; kalan yer arka plan.
                let scale = (available.x / tw as f32).min(available.y / th as f32);
                let size = egui::vec2(tw as f32 * scale, th as f32 * scale);
                ui.centered_and_justified(|ui| {
                    ui.add(egui::Image::new(texture).fit_to_exact_size(size));
                });
                return;
            }
        }
        ui.centered_and_justified(|ui| {
            ui.label(self.receiver_state.lock().unwrap().clone());
        });
    }

    /// Arka plan efekti bolumu. Yalnizca acik/kapali gecisi aliciyi yeniden
    /// kuruyor; kalan ayarlar paylasilan duruma yazilip canli uygulaniyor.
    fn effect_panel(&mut self, ui: &mut egui::Ui) {
        ui.separator();
        ui.strong("Arka plan");

        let onceki = (self.effect.enabled(), self.effect.model());
        combo(
            ui,
            "efekt",
            &mut self.effect.mode,
            |i| EFFECT_MODES[i].to_string(),
            EFFECT_MODES.len(),
        );

        match self.effect.mode {
            1 => {
                ui.add(egui::Slider::new(&mut self.effect.blur, 0.0..=1.0).text("bulaniklik"));
            }
            2 => {
                ui.horizontal(|ui| {
                    ui.label("renk");
                    ui.color_edit_button_rgb(&mut self.effect.color);
                });
            }
            3 => {
                ui.horizontal(|ui| {
                    if ui.button("Sec...").clicked() {
                        if let Some(path) = photo::pick() {
                            self.effect.photo = path.clone();
                            self.load_photo(path);
                        }
                    }
                    if ui.button("Yukle").clicked() && !self.effect.photo.trim().is_empty() {
                        self.load_photo(self.effect.photo.trim().to_string());
                    }
                });
                ui.add(egui::TextEdit::singleline(&mut self.effect.photo).hint_text("foto yolu"));
                let durum = self.photo_state.lock().unwrap().clone();
                if !durum.is_empty() {
                    ui.small(durum);
                }
            }
            _ => {}
        }

        if self.effect.enabled() {
            ui.add(
                egui::Slider::new(&mut self.effect.sharpness, 0.0..=1.0)
                    .text("kenar sertligi")
                    .custom_formatter(|v, _| format!("{v:.2}")),
            );
            // Iki agin ciktisi ayni sey degil, bu yuzden dogru deger de ayni
            // degil: hizli ag olasilik uretiyor (sertlestir), RVM alfa
            // uretiyor (sertlestirme). Hizli agda agin "kisi" dedigi piksel
            // her ayarda tamamen kisi kalir; kaydirac yalnizca silueti
            // cevreleyen eski arka plan halkasinin genisligini degistirir.
            if self.effect.model() == Model::Hizli {
                if self.effect.sharpness < 0.4 {
                    ui.small(format!(
                        "dusuk deger silueti cevreleyen eski arka plan halkasini \
                         genisletir; {VARSAYILAN_KESKINLIK:.2} civari onerilir"
                    ));
                }
            } else if self.effect.sharpness > 0.3 {
                ui.small(format!(
                    "kaliteli ag gercek alfa uretiyor; sertlestirmek sac tellerini \
                     yok ediyor, {KALITELI_KESKINLIK:.2} civari onerilir"
                ));
            }
            self.model_ui(ui);
            let (err, gpu, coverage) = {
                let shared = self.effects.lock().unwrap();
                (shared.error.clone(), shared.gpu.clone(), shared.coverage)
            };
            if let Some(err) = err {
                ui.colored_label(egui::Color32::from_rgb(200, 120, 60), err);
            } else {
                if let Some(uyari) = kapsam_uyarisi(coverage) {
                    ui.colored_label(egui::Color32::from_rgb(200, 160, 60), uyari);
                }
                if let Some(gpu) = gpu {
                    ui.small(format!("ekran karti: {gpu}"));
                }
            }
        }

        // Ag degistiyse kenar sertligi de o agin olculen degerine gelsin:
        // kaydiracin anlami agla birlikte degisiyor (olasilik / alfa).
        if self.effect.model() != onceki.1 {
            self.effect.sharpness = onerilen_keskinlik(&self.effect.model());
        }
        // Ayarlari isleyiciye ilet; acik/kapali ya da ag degistiyse alici
        // yeniden kurulmali - kalan ayarlar akisi kesmeden canli uygulaniyor.
        self.effects.lock().unwrap().settings = self.effect.settings();
        if (self.effect.enabled(), self.effect.model()) != onceki {
            self.supervisor
                .set_effects(self.effect.enabled(), self.effect.model());
        }
    }

    /// Ag secimi. Varsayilan gomulu ag; ikinci secenek kullanicinin indirdigi
    /// bir RVM dosyasi. Agirliklar depoda gelmiyor - lisansi (GPL-3.0) MIT
    /// olan bu projeyle birlikte dagitmaya uygun degil - bu yuzden burada
    /// yalnizca dosya yolu isteniyor.
    fn model_ui(&mut self, ui: &mut egui::Ui) {
        egui::CollapsingHeader::new("Ag")
            .default_open(false)
            .show(ui, |ui| {
                let kaliteli = !self.effect.model_path.trim().is_empty();
                ui.label(if kaliteli {
                    "kaliteli: tam cozunurlukte alfa, sac kenari korunuyor"
                } else {
                    "hizli: gomulu kucuk ag, kaba maske"
                });
                // Indirme bitince dosyayi sec; ag degisince kaydirac da
                // `effect_panel`de o agin degerine geliyor.
                let indirme = self.indirme.lock().unwrap().clone();
                let indiriliyor = matches!(
                    indirme,
                    IndirmeDurumu::Indiriliyor { .. } | IndirmeDurumu::Dogrulaniyor
                );
                match &indirme {
                    IndirmeDurumu::Hazir(yol) => {
                        self.effect.model_path = yol.to_string_lossy().into_owned();
                        *self.indirme.lock().unwrap() = IndirmeDurumu::Bekliyor;
                    }
                    IndirmeDurumu::Indiriliyor { part } => {
                        ui.small(format!("indiriliyor: {}", model_indir::ilerleme(part)));
                        ui.ctx().request_repaint_after(Duration::from_millis(300));
                    }
                    IndirmeDurumu::Dogrulaniyor => {
                        ui.small("dogrulaniyor (SHA-256)...");
                        ui.ctx().request_repaint_after(Duration::from_millis(300));
                    }
                    IndirmeDurumu::Hata(e) => {
                        ui.colored_label(egui::Color32::from_rgb(200, 120, 60), e);
                    }
                    IndirmeDurumu::Bekliyor => {}
                }

                ui.horizontal(|ui| {
                    // Tek tusla kurulum: agirlik standart dizinde yoksa indir,
                    // varsa (kullanici gomuluye donmusse) yalnizca sec.
                    if !kaliteli && !indiriliyor {
                        if let Some(dizin) = model_veri_dizini() {
                            match varsayilan_model_yolu(&dizin) {
                                Some(yol) => {
                                    if ui.button("Kaliteli agi kullan").clicked() {
                                        self.effect.model_path = yol;
                                    }
                                }
                                None => {
                                    if ui
                                        .button(format!(
                                            "RVM'yi indir ({:.0} MB)",
                                            model_indir::RVM_BOYUT as f64 / 1e6
                                        ))
                                        .on_hover_text(format!(
                                            "{} -> {}",
                                            model_indir::RVM_URL,
                                            dizin.display()
                                        ))
                                        .clicked()
                                    {
                                        model_indir::baslat(
                                            dizin,
                                            MODEL_DOSYASI,
                                            self.indirme.clone(),
                                        );
                                    }
                                }
                            }
                        }
                    }
                    if ui.button("ONNX sec...").clicked() {
                        if let Some(path) = photo::pick_model() {
                            self.effect.model_path = path;
                        }
                    }
                    if kaliteli && ui.button("Gomuluye don").clicked() {
                        self.effect.model_path.clear();
                    }
                });
                ui.add(
                    egui::TextEdit::singleline(&mut self.effect.model_path)
                        .hint_text(format!("{MODEL_DOSYASI} yolu")),
                );
                match model_veri_dizini() {
                    Some(dizin) => ui.small(format!(
                        "RVM agirliklari depoda gelmiyor (GPL-3.0); tus dosyayi RVM'nin \
                         surum sayfasindan {} altina indirir ve ozetini dogrular. Orada \
                         durdugu surece acilista kendiliginden secilir.",
                        dizin.display()
                    )),
                    None => ui.small("RVM agirliklari ayri indiriliyor; bkz. README."),
                };
            });
    }

    fn load_photo(&self, path: String) {
        let effects = self.effects.clone();
        let state = self.photo_state.clone();
        *state.lock().unwrap() = "yukleniyor...".into();
        std::thread::spawn(move || match photo::load(&path) {
            Ok(p) => {
                let ozet = format!("{}x{} yuklendi", p.width, p.height);
                effects.lock().unwrap().pending_background = Some((p.width, p.height, p.rgba));
                *state.lock().unwrap() = ozet;
            }
            Err(e) => *state.lock().unwrap() = e,
        });
    }

    fn settings_panel(&mut self, ui: &mut egui::Ui) {
        ui.add_space(6.0);
        ui.heading("OwnCam");
        ui.label(&self.status_line);
        ui.label(self.receiver_state.lock().unwrap().clone());

        match &self.sink_name {
            Some(name) => {
                ui.colored_label(egui::Color32::from_rgb(90, 180, 90), format!("kamera: {name}"))
            }
            None => ui.colored_label(
                egui::Color32::from_rgb(200, 160, 60),
                "sanal kamera yok - izleyici modunda",
            ),
        };

        ui.separator();

        let found = self.discovery.hosts();
        if !found.is_empty() {
            ui.label("Bulunan telefonlar:");
            for entry in &found {
                let current = self.phone.as_ref().map(|p| p.host.as_str()) == Some(entry.host.as_str());
                if ui.selectable_label(current, &entry.label).clicked() {
                    self.phone = Some(Phone::new(entry.host.clone()));
                    self.host_input = entry.host.clone();
                    self.auto_connected = true;
                    self.supervisor.set_host(self.phone.as_ref().map(|p| p.host.clone()));
                }
            }
            ui.add_space(4.0);
        }

        if self.phone.is_none() {
            if found.is_empty() {
                ui.label("mDNS ile araniyor... bulunamazsa IP'yi elle gir:");
            }
            ui.horizontal(|ui| {
                ui.text_edit_singleline(&mut self.host_input);
                if ui.button("Baglan").clicked() && !self.host_input.trim().is_empty() {
                    self.phone = Some(Phone::new(self.host_input.trim()));
                    self.auto_connected = true;
                    self.supervisor.set_host(self.phone.as_ref().map(|p| p.host.clone()));
                }
            });
            return;
        }

        let before = self.settings.clone();

        egui::Grid::new("ayar_izgara")
            .num_columns(2)
            .spacing([8.0, 6.0])
            .show(ui, |ui| {
                ui.label("Cozunurluk");
                combo(ui, "cozunurluk", &mut self.settings.resolution, |i| {
                    let (w, h) = RESOLUTIONS[i];
                    format!("{w}x{h}")
                }, RESOLUTIONS.len());
                ui.end_row();

                ui.label("Kare hizi");
                combo(ui, "fps", &mut self.settings.fps, |i| {
                    format!("{} fps", FPS_OPTIONS[i])
                }, FPS_OPTIONS.len());
                ui.end_row();

                ui.label("Kadraj");
                combo(ui, "kadraj", &mut self.settings.frame_mode, |i| {
                    FRAME_MODES[i].1.to_string()
                }, FRAME_MODES.len());
                ui.end_row();

                ui.label("Donus");
                ui.add_enabled_ui(!self.settings.auto_rotate, |ui| {
                    combo(ui, "donus", &mut self.settings.rotation, |i| {
                        format!("{}°", ROTATIONS[i])
                    }, ROTATIONS.len());
                });
                ui.end_row();
            });

        ui.add_space(4.0);
        ui.checkbox(&mut self.settings.auto_rotate, "Otomatik donus (telefonu takip et)");
        ui.checkbox(&mut self.settings.front, "On kamera");
        ui.checkbox(&mut self.settings.exposure_lock, "Pozlamayi kilitle");
        ui.checkbox(&mut self.settings.focus_lock, "Odagi kilitle");
        ui.checkbox(
            &mut self.settings.adaptive_bitrate,
            "Ag yavaslarsa kaliteyi dusur (kare atma)",
        );
        ui.checkbox(&mut self.settings.phone_preview, "Telefonda onizleme");
        ui.checkbox(&mut self.settings.mirror, "Aynala (yatayda ters cevir)")
            .on_hover_text(
                "On kamera gercek sahneyi veriyor: uzerindeki yazi karsi tarafta                  dogru okunur ama kendini izlerken ters hissettirir.",
            );

        if self.settings != before && !self.applying {
            self.apply_settings();
        }

        self.effect_panel(ui);

        ui.add_space(6.0);
        let streaming = self.status.as_ref().map(|s| s.streaming).unwrap_or(false);
        if ui
            .button(if streaming { "Yayini durdur" } else { "Yayini baslat" })
            .clicked()
        {
            if let Some(phone) = self.phone.clone() {
                std::thread::spawn(move || {
                    let _ = if streaming { phone.stop() } else { phone.start() };
                });
                // Bir sonraki yoklama gecikmesini beklemeden durumu tazele.
            }
        }

        ui.separator();
        if let Some(status) = &self.status {
            ui.monospace(format!(
                "kare      {} @ {} fps{}",
                status.frame.as_deref().unwrap_or("-"),
                status.fps,
                if status.auto_rotate { " (oto)" } else { "" }
            ));
            ui.monospace(format!(
                "yakalama  {}",
                status.resolution.as_deref().unwrap_or("-")
            ));
            ui.monospace(format!(
                "donus     {}°  telefon yonu {}°",
                status.applied_rotation, status.device_orientation
            ));
            if status.narrow {
                ui.colored_label(egui::Color32::from_rgb(200, 120, 60), "DAR (kenarlar siyah)");
            }
            ui.monospace(format!(
                "gonderilen {}  dusen {}",
                status.frames_sent, status.frames_dropped
            ));
            ui.monospace(format!("kodlayici  {}", status.encoder_outputs));
            // Uyarlanabilir bit hizi devredeyken hedefle gercek ayrisiyor;
            // kismanin ne zaman devreye girdigi ancak boyle gorunuyor.
            let now_mbit = status.bitrate_now as f32 / 1e6;
            let target_mbit = status.bitrate as f32 / 1e6;
            let kisik = status.bitrate_now > 0 && status.bitrate_now + 1000 < status.bitrate;
            let satir = if status.adaptive_bitrate {
                format!("bit hizi   {now_mbit:.1} / {target_mbit:.1} Mbit (oto)")
            } else {
                format!("bit hizi   {target_mbit:.1} Mbit")
            };
            if kisik {
                ui.colored_label(egui::Color32::from_rgb(200, 160, 60), satir);
            } else {
                ui.monospace(satir);
            }
            ui.monospace(format!(
                "bagli PC   {}",
                status.client.as_deref().unwrap_or("-")
            ));
            if status.battery_temp > 0 {
                let derece = status.battery_temp as f32 / 10.0;
                let satir = format!(
                    "pil        {derece:.1} °C{}",
                    if status.charging { ", sarjda" } else { "" }
                );
                // Huawei'nin guc yoneticisi 37 °C'den itibaren uygulamalara
                // karsi adim adim onlem aliyor (logcat: thermal app_action).
                if derece >= 40.0 {
                    ui.colored_label(egui::Color32::from_rgb(200, 120, 60), satir);
                } else {
                    ui.monospace(satir);
                }
            }
            if status.recoveries > 0 {
                ui.monospace(format!("onarim     {} kez", status.recoveries));
            }
        }
    }
}

/// Maske kapsami dusukse kullaniciya sebebini soyle.
///
/// Model "selfie" cercevesi icin egitilmis: yuzun kareyi doldurdugu asiri
/// yakin cekimde kisiyi ayirt edemiyor. Uyarmazsak kullanici efektin bozuk
/// oldugunu sanir.
fn kapsam_uyarisi(coverage: Option<f32>) -> Option<String> {
    let c = coverage?;
    (c < COVERAGE_WARN).then(|| {
        "kisi bulunamadi - kameraya bas ve omuzlar girecek sekilde uzaklas".to_string()
    })
}

fn combo(
    ui: &mut egui::Ui,
    id: &str,
    selected: &mut usize,
    label: impl Fn(usize) -> String,
    count: usize,
) {
    egui::ComboBox::from_id_salt(id)
        .selected_text(label(*selected))
        .show_ui(ui, |ui| {
            for i in 0..count {
                ui.selectable_value(selected, i, label(i));
            }
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Kaydiracin dogru degeri aga bagli; ikisi ayni olsaydi ayrim anlamsizdi.
    #[test]
    fn onerilen_keskinlik_aga_gore() {
        assert_eq!(onerilen_keskinlik(&Model::Hizli), VARSAYILAN_KESKINLIK);
        let rvm = Model::Kaliteli { yol: "x.onnx".into(), oran: 0.375 };
        assert_eq!(onerilen_keskinlik(&rvm), KALITELI_KESKINLIK);
        assert!(onerilen_keskinlik(&rvm) < onerilen_keskinlik(&Model::Hizli));
    }

    /// Agirlik standart dizinde duruyorsa bulunmali, yoksa gomulu ag kalmali.
    #[test]
    fn varsayilan_model_yolu_dosyaya_bakar() {
        let dizin = std::env::temp_dir().join(format!("owncam-model-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dizin);
        assert_eq!(varsayilan_model_yolu(&dizin), None, "dizin yokken yol donmemeli");
        std::fs::create_dir_all(&dizin).unwrap();
        assert_eq!(varsayilan_model_yolu(&dizin), None, "dosya yokken yol donmemeli");
        let dosya = dizin.join(MODEL_DOSYASI);
        std::fs::write(&dosya, b"x").unwrap();
        assert_eq!(
            varsayilan_model_yolu(&dizin).as_deref(),
            Some(dosya.to_string_lossy().as_ref())
        );
        std::fs::remove_dir_all(&dizin).unwrap();
    }

    /// Otomatik donus acikken donus gonderilmemeli - telefon geri alirdi.
    #[test]
    fn otomatik_donuste_rotation_gonderilmez() {
        let s = Settings { auto_rotate: true, ..Default::default() };
        let params = s.to_params();
        assert!(!params.iter().any(|(k, _)| *k == "rotation"));
        assert!(params.iter().any(|(k, v)| *k == "auto" && v == "1"));
    }

    #[test]
    fn elle_donuste_rotation_gonderilir() {
        let s = Settings { auto_rotate: false, rotation: 3, ..Default::default() };
        let params = s.to_params();
        let rotation = params.iter().find(|(k, _)| *k == "rotation").unwrap();
        assert_eq!(rotation.1, "270");
        assert!(params.iter().any(|(k, v)| *k == "auto" && v == "0"));
    }

    /// Ayna ayari telefona gonderilmeli ve `mirror` anahtariyla gitmeli.
    #[test]
    fn ayna_ayari_gonderilir() {
        let kapali = Settings::default().to_params();
        assert_eq!(
            kapali.iter().find(|(k, _)| *k == "mirror").map(|(_, v)| v.as_str()),
            Some("0")
        );
        let acik = Settings { mirror: true, ..Default::default() }.to_params();
        assert_eq!(
            acik.iter().find(|(k, _)| *k == "mirror").map(|(_, v)| v.as_str()),
            Some("1")
        );
    }

    /// Kapsam uyarisi yalnizca gercekten dusukken cikmali.
    #[test]
    fn kapsam_uyarisi_esikte_calisir() {
        // Efekt kapali: ag kosmuyor, uyarilacak bir sey yok.
        assert!(kapsam_uyarisi(None).is_none());
        // Asiri yakin cekimde olculen deger ~0,001.
        assert!(kapsam_uyarisi(Some(0.001)).is_some());
        // Bas-omuz cercevesinde olculen deger ~0,55.
        assert!(kapsam_uyarisi(Some(0.55)).is_none());
        // Esigin hemen iki yani.
        assert!(kapsam_uyarisi(Some(COVERAGE_WARN - 0.001)).is_some());
        assert!(kapsam_uyarisi(Some(COVERAGE_WARN + 0.001)).is_none());
    }

    /// Ortamdan gelen efekt adlari dogru moda esleniyor mu.
    #[test]
    fn efekt_adlari_moda_eslenir() {
        assert_eq!(EffectUi::mode_index("bulanik"), 1);
        assert_eq!(EffectUi::mode_index("BLUR"), 1);
        assert_eq!(EffectUi::mode_index("renk"), 2);
        assert_eq!(EffectUi::mode_index("foto"), 3);
        assert_eq!(EffectUi::mode_index("sacma"), 0);
        assert_eq!(EffectUi::mode_index(""), 0);
    }

    /// Mod indeksleri `Background`'a dogru cevrilmeli.
    #[test]
    fn mod_arka_plana_cevrilir() {
        let mut e = EffectUi::default();
        assert_eq!(e.background(), Background::Off);
        assert!(!e.enabled());
        e.mode = 1;
        e.blur = 0.5;
        assert_eq!(e.background(), Background::Blur(0.5));
        assert!(e.enabled());
        e.mode = 2;
        e.color = [1.0, 0.0, 0.0];
        assert_eq!(e.background(), Background::Color([1.0, 0.0, 0.0]));
        e.mode = 3;
        assert_eq!(e.background(), Background::Image);
    }

    /// Efekt listesi ile mod indeksleri ayni uzunlukta olmali.
    #[test]
    fn efekt_listesi_tutarli() {
        assert_eq!(EFFECT_MODES.len(), 4);
        for (i, ad) in EFFECT_MODES.iter().enumerate() {
            assert!(!ad.is_empty(), "{i}. efektin adi bos");
        }
    }

    /// Mod anahtarlari Android tarafiyla birebir ayni olmali.
    #[test]
    fn kadraj_anahtarlari_android_ile_ayni() {
        let s = Settings { frame_mode: 0, ..Default::default() };
        let params = s.to_params();
        let mode = params.iter().find(|(k, _)| *k == "mode").unwrap();
        assert_eq!(mode.1, "telefona-uy");
    }
}
