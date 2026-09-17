//! Arka plan efektleri ve kare isleyicisi.
//!
//! Bir kare icin **tek** komut tamponu gonderiliyor: kareyi agin girdisine
//! cevir, agi kostur, arka plani hazirla, birlestir, onizlemeyi kucult.
//! Islemciye yalnizca bitmis kare ve kucuk onizleme geri okunuyor.

use super::gpu::{create_init_buffer, storage_entry, Model, Segmenter};

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Background {
    /// Efekt kapali - kare oldugu gibi geciyor.
    Off,
    /// Arka plani bulaniklastir. 0..1
    Blur(f32),
    /// Duz renk (0..1 RGB)
    Color([f32; 3]),
    /// Kullanicinin sectigi foto
    Image,
}

impl Background {
    fn mode(&self) -> u32 {
        match self {
            Background::Off => 0,
            Background::Blur(_) => 1,
            Background::Color(_) => 2,
            Background::Image => 3,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Settings {
    /// Maskenin 0,5 esigi cevresindeki gecisi ne kadar dar olacak. 0 ham
    /// maske, 1 neredeyse ikili kesim.
    ///
    /// Varsayilanin yuksek olmasinin sebebi: hizli agin ciktisi bir **alfa
    /// degil, olasilik**. MediaPipe "bu piksel kisi mi" diye cevap veriyor;
    /// bunu saydamlik gibi harmanlamak, agin emin olamadigi her pikseli yari
    /// saydam yapiyor ve arka plan rengi sacin **icine** siziyor. Olculdu
    /// (1280x720 gercek kare, kisinin alaninin yuzdesi olarak yari saydam
    /// bant): 0,35'te %17,3 - yani "sen"in altida biri kismen arka plan.
    /// 0,70'te %7, 0,90'da %3,3 ama orada kenar basamaklanmaya basliyor.
    ///
    /// RVM'de tersi gecerli: onun ciktisi **gercek alfa**, sertlestirmek
    /// gercek sac tellerini yok eder. Kaliteli ag secilince arayuz dusuk bir
    /// deger onermeye basliyor.
    ///
    /// Bandin **yeri** de aga gore degisiyor, bkz. [`edge_band`]: olasilik
    /// ureten agda band 0,5'in altina yerlesir, yani agin "kisi" dedigi
    /// hicbir piksel kararmaz; kaydirac yalnizca silueti cevreleyen eski
    /// arka plan halkasinin genisligini belirler.
    pub sharpness: f32,
    pub background: Background,
}

/// Hizli ag icin olculen en iyi denge (bkz. [`Settings::sharpness`]).
pub const VARSAYILAN_KESKINLIK: f32 = 0.70;

/// Kararsiz piksellerde onceki maskenin payi (bkz. `effects.wgsl`
/// `mask_stabilize`). MediaPipe'in selfie grafigindeki
/// `combine_with_previous_ratio` ile ayni deger.
pub const ZAMANSAL_KARARLILIK: f32 = 0.7;

/// Maskeyi alfaya ceviren `smoothstep` bandinin `(alt, ust)` siniri.
///
/// Iki agin ciktisi ayni sey degil ve band da ayni yere konmuyor:
///
/// - **Olasilik** (selfie modeli): `ust` hep 0,5. Agin yariden fazla "kisi"
///   dedigi piksel tamamen kisi kalir; gecis 0,5'ten asagi, eski arka plana
///   dogru yasanir. Onceki surum bandi 0,5'in **cevresine** koyuyordu ve
///   agin 0,5-0,66 arasinda kaldigi her piksel - kotu isikta yuzun kendisi -
///   kismen arka plan rengine boyaniyordu ("siyah yuzume kapliyor").
///   Keskinlik bandi daraltir: 0'da `(0, 0,5)`, 1'de neredeyse ikili kesim.
/// - **Alfa** (RVM): band 0,5'in cevresinde ve simetrik; keskinlik 0'da hic
///   dokunulmaz, alfa oldugu gibi harmanlanir.
///
/// `ust <= alt` "band yok, maske oldugu gibi" demek.
pub fn edge_band(sharpness: f32, mask_is_alpha: bool) -> (f32, f32) {
    let s = sharpness.clamp(0.0, 1.0);
    if mask_is_alpha {
        if s <= 0.0 {
            return (0.0, 0.0);
        }
        let half = 0.5 + (0.02 - 0.5) * s;
        (0.5 - half, 0.5 + half)
    } else {
        let width = 0.5 + (0.04 - 0.5) * s;
        (0.5 - width, 0.5)
    }
}

/// RVM'nin alfasi zaten dogru; yalnizca hafif bir kenar yumusatmasi.
pub const KALITELI_KESKINLIK: f32 = 0.15;

impl Default for Settings {
    fn default() -> Self {
        Self {
            background: Background::Off,
            sharpness: VARSAYILAN_KESKINLIK,
        }
    }
}

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct Params {
    width: u32,
    height: u32,
    small_w: u32,
    small_h: u32,
    mask_off: u32,
    mask_w: u32,
    mask_h: u32,
    mode: u32,
    input_off: u32,
    net_w: u32,
    net_h: u32,
    bg_w: u32,
    bg_h: u32,
    preview_w: u32,
    preview_h: u32,
    blur_radius: u32,
    color: [f32; 4],
    sharpness: f32,
    coverage_off: u32,
    yuv_word_off: u32,
    /// Arenada agin on plan tahmini; 0 ise yok.
    fgr_off: u32,
    edge_lo: f32,
    edge_hi: f32,
    stabilize: f32,
    history_off: u32,
    input_filter: u32,
    _pad: [u32; 3],
}

/// Agin girdisini kucultme yontemi (`Params::input_filter`).
#[cfg(test)]
const FILTER_BILINEAR: u32 = 0;
const FILTER_AREA: u32 = 1;

const PIPELINE_NAMES: [&str; 10] = [
    "to_network_input",
    "shrink",
    "blur_h",
    "blur_v",
    "composite",
    "preview_shrink",
    "mask_coverage",
    "to_yuv_luma",
    "to_yuv_chroma",
    "mask_stabilize",
];
const TO_INPUT: usize = 0;
const SHRINK: usize = 1;
const BLUR_H: usize = 2;
const BLUR_V: usize = 3;
const COMPOSITE: usize = 4;
const PREVIEW: usize = 5;
const COVERAGE: usize = 6;
const YUV_LUMA: usize = 7;
const YUV_CHROMA: usize = 8;
const STABILIZE: usize = 9;

/// Sanal kameraya giden karenin bicimi.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    /// Piksel basina 4 bayt. Her olcude calisir.
    Rgba,
    /// Planar YUV420 (piksel basina 1,5 bayt). Geri okumayi 2,7 kat
    /// kucultuyor ve ikinci ffmpeg'i donusumden kurtariyor.
    Yuv420,
}

impl Format {
    pub fn ffmpeg_pix_fmt(self) -> &'static str {
        match self {
            Format::Rgba => "rgba",
            Format::Yuv420 => "yuv420p",
        }
    }

    fn frame_bytes(self, w: u32, h: u32) -> u64 {
        let px = (w as u64) * (h as u64);
        match self {
            Format::Rgba => px * 4,
            Format::Yuv420 => px * 3 / 2,
        }
    }
}

/// YUV yolu her is parcaciginin tam bir u32 yazmasina dayaniyor; bayt
/// duzeyinde okuma-degistirme-yazma yarisini boyle onluyoruz. Bu, duzlem
/// uzunluklarina 4'un kati olma sarti getiriyor. Kodlayici kareleri zaten
/// 16'ya hizali oldugu icin pratikte hep saglaniyor; saglanmazsa RGBA'ya
/// duselim - sessizce bozulmaktansa biraz daha pahali calissin.
pub fn output_format(w: u32, h: u32) -> Format {
    let luma_ok = w % 4 == 0 && (w * h) % 4 == 0;
    let chroma_ok = w % 2 == 0 && h % 2 == 0 && ((w / 2) * (h / 2)) % 4 == 0;
    if luma_ok && chroma_ok {
        Format::Yuv420
    } else {
        Format::Rgba
    }
}

/// Onizleme piksel butcesi. Alana gore olcekleniyor, genislige gore degil:
/// dik karede genislige gore olceklemek uc kat trafik uretiyordu.
const PREVIEW_PIXELS: u32 = 640 * 360;

struct Sized {
    w: u32,
    h: u32,
    format: Format,
    /// `out` icinde YUV bolgesinin basladigi kelime indeksi.
    yuv_word_off: u32,
    small_w: u32,
    small_h: u32,
    preview_w: u32,
    preview_h: u32,
    frame: wgpu::Buffer,
    out: wgpu::Buffer,
    preview: wgpu::Buffer,
    read_full: wgpu::Buffer,
    read_preview: wgpu::Buffer,
    read_coverage: wgpu::Buffer,
    bind: wgpu::BindGroup,
}

pub struct Processor {
    seg: Segmenter,
    layout: wgpu::BindGroupLayout,
    pipelines: Vec<wgpu::ComputePipeline>,
    params: wgpu::Buffer,
    background: wgpu::Buffer,
    bg_size: (u32, u32),
    sized: Option<Sized>,
    /// Arenadaki maske gecmisi bir onceki kareden mi geliyor? Ilk karede ve
    /// [`Processor::reset`] sonrasinda hayir: gecmis o karede sifirdan kurulur.
    history_valid: bool,
    /// Olcum kancalari: uretim yolunda hep varsayilan (kimse dokunmuyor);
    /// testler A/B icin degistiriyor.
    deney: Deney,
}

/// Testlerin A/B icin oynadigi dugmeler. Varsayilan = uretim davranisi.
#[derive(Debug, Clone, Copy)]
struct Deney {
    input_filter: u32,
    /// `None` uretim davranisi; `Some(x)` zamansal karariligi x'e zorlar.
    stabilize: Option<f32>,
    /// `None` uretim davranisi; `Some((alt, ust))` bandi zorlar.
    edge: Option<(f32, f32)>,
    /// Agi hic kosturma: arenadaki maske ne ise onu harmanla. Kompoziti
    /// bilinen bir maskeyle sinamak icin.
    skip_net: bool,
}

impl Default for Deney {
    fn default() -> Self {
        Self {
            input_filter: FILTER_AREA,
            stabilize: None,
            edge: None,
            skip_net: false,
        }
    }
}

pub struct Processed {
    /// Sanal kameraya gidecek kare; bicimi [`Processed::format`] soyluyor.
    pub frame: Vec<u8>,
    pub preview: Vec<u8>,
    pub preview_size: (u32, u32),
    /// `rgba` alanindaki verinin bicimi.
    pub format: Format,
    /// Maskenin ortalamasi (0..1). Efekt kapaliyken `None` - ag kosmuyor.
    /// Arayuz bunu "kisi bulunamadi" uyarisi icin kullaniyor.
    pub coverage: Option<f32>,
}

impl Processor {
    pub fn new(model: &Model, frame: (u32, u32)) -> Result<Self, String> {
        let seg = Segmenter::for_frame(model, frame)?;
        let device = &seg.device;

        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("efektler"),
            entries: &[
                storage_entry(0, false), // arena
                storage_entry(1, true),  // kare
                storage_entry(2, false), // cikti
                storage_entry(3, false), // bulanik a
                storage_entry(4, false), // bulanik b
                storage_entry(5, true),  // arka plan foto
                storage_entry(6, false), // onizleme
                wgpu::BindGroupLayoutEntry {
                    binding: 7,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
            ],
        });

        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("effects.wgsl"),
            source: wgpu::ShaderSource::Wgsl(std::borrow::Cow::Borrowed(include_str!(
                "effects.wgsl"
            ))),
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: None,
            bind_group_layouts: &[&layout],
            push_constant_ranges: &[],
        });
        let pipelines = PIPELINE_NAMES
            .iter()
            .map(|name| {
                device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                    label: Some(name),
                    layout: Some(&pipeline_layout),
                    module: &shader,
                    entry_point: Some(name),
                    compilation_options: Default::default(),
                    cache: None,
                })
            })
            .collect();

        let params = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("efekt-parametreleri"),
            size: std::mem::size_of::<Params>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        // Foto secilmeden de baglama grubu kurulabilsin diye 1x1 yer tutucu.
        let background = create_init_buffer(
            device,
            "arka-plan-yer-tutucu",
            &[0u8; 4],
            wgpu::BufferUsages::STORAGE,
        );

        Ok(Self {
            seg,
            layout,
            pipelines,
            params,
            background,
            bg_size: (0, 0),
            sized: None,
            history_valid: false,
            deney: Deney::default(),
        })
    }

    pub fn adapter_name(&self) -> &str {
        &self.seg.adapter_name
    }

    /// Maske gecmisini unut: bir sonraki kare, oncekiyle harmanlanmadan
    /// gecmisi sifirdan kurar. Yeni baglantida cagriliyor - eski akisin son
    /// maskesi yeni karelere ait degil.
    pub fn reset(&mut self) {
        self.history_valid = false;
    }

    /// Arka plan fotografi. `rgba` uzunlugu w*h*4 olmali.
    pub fn set_background(&mut self, w: u32, h: u32, rgba: &[u8]) -> Result<(), String> {
        if rgba.len() != (w as usize) * (h as usize) * 4 {
            return Err("arka plan boyutu verisiyle tutmuyor".into());
        }
        self.background = create_init_buffer(
            &self.seg.device,
            "arka-plan",
            rgba,
            wgpu::BufferUsages::STORAGE,
        );
        self.bg_size = (w, h);
        // Baglama grubu arka plan tamponunu tuttugu icin yeniden kurulmali.
        self.sized = None;
        Ok(())
    }

    fn ensure_sized(&mut self, w: u32, h: u32) {
        if let Some(s) = &self.sized {
            if s.w == w && s.h == h {
                return;
            }
        }
        let device = &self.seg.device;
        let px = (w as u64) * (h as u64);
        // Bulanik ceyrek cozunurlukte; en az 1 piksel.
        let (small_w, small_h) = ((w / 4).max(1), (h / 4).max(1));
        let scale = ((PREVIEW_PIXELS as f64) / (w as f64 * h as f64)).sqrt();
        let preview_w = ((w as f64 * scale) as u32).max(2) & !1;
        let preview_h = ((h as f64 * scale) as u32).max(2) & !1;

        let buf = |label: &str, size: u64, usage: wgpu::BufferUsages| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(label),
                size,
                usage,
                mapped_at_creation: false,
            })
        };
        let frame = buf(
            "kare",
            px * 4,
            wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
        );
        // RGBA bolgesi + (varsa) arkasina YUV bolgesi. Ayni tamponda
        // ayri bolgeler: yeni bir depolama baglamasi gerekmiyor.
        let format = output_format(w, h);
        let yuv_word_off = (px * 4 / 4) as u32; // = px kelime
        let out_words = px + match format {
            Format::Yuv420 => (px * 3 / 2).div_ceil(4),
            Format::Rgba => 0,
        };
        let out = buf(
            "kompozit",
            out_words * 4,
            wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
        );
        let blur_a = buf(
            "bulanik-a",
            (small_w as u64) * (small_h as u64) * 16,
            wgpu::BufferUsages::STORAGE,
        );
        let blur_b = buf(
            "bulanik-b",
            (small_w as u64) * (small_h as u64) * 16,
            wgpu::BufferUsages::STORAGE,
        );
        let preview = buf(
            "onizleme",
            (preview_w as u64) * (preview_h as u64) * 4,
            wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
        );
        let read_full = buf(
            "okuma-tam",
            format.frame_bytes(w, h),
            wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
        );
        let read_preview = buf(
            "okuma-onizleme",
            (preview_w as u64) * (preview_h as u64) * 4,
            wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
        );
        let read_coverage = buf(
            "okuma-kapsam",
            4,
            wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
        );

        let bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("efektler"),
            layout: &self.layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: self.seg.arena.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: frame.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: out.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: blur_a.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: blur_b.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 5,
                    resource: self.background.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 6,
                    resource: preview.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 7,
                    resource: self.params.as_entire_binding(),
                },
            ],
        });

        self.sized = Some(Sized {
            w,
            h,
            format,
            yuv_word_off,
            small_w,
            small_h,
            preview_w,
            preview_h,
            frame,
            out,
            preview,
            read_full,
            read_preview,
            read_coverage,
            bind,
        });
    }

    /// Bir kareyi isle. `rgba` uzunlugu w*h*4 olmali.
    pub fn process(
        &mut self,
        w: u32,
        h: u32,
        rgba: &[u8],
        settings: Settings,
    ) -> Result<Processed, String> {
        if rgba.len() != (w as usize) * (h as usize) * 4 {
            return Err(format!(
                "kare {}x{} icin {} bayt bekleniyordu, {} geldi",
                w,
                h,
                (w as usize) * (h as usize) * 4,
                rgba.len()
            ));
        }
        self.ensure_sized(w, h);
        let s = self.sized.as_ref().expect("tamponlar kuruldu");
        let mask = self.seg.mask_shape();

        let mut background = settings.background;
        if background == Background::Image && self.bg_size.0 == 0 {
            // Foto secilmeden foto modu istenirse sessizce kapali davran.
            background = Background::Off;
        }
        let color = match background {
            Background::Color(c) => [c[0], c[1], c[2], 1.0],
            _ => [0.0, 0.0, 0.0, 1.0],
        };
        let blur_radius = match background {
            Background::Blur(strength) => {
                (2.0 + strength.clamp(0.0, 1.0) * 10.0).round() as u32
            }
            _ => 0,
        };

        let mask_is_alpha = self.seg.mask_is_alpha();
        let edge = self
            .deney
            .edge
            .unwrap_or_else(|| edge_band(settings.sharpness, mask_is_alpha));
        // Zamansal kararlilik yalnizca olasilik ureten ag icin: RVM'nin alfasi
        // kendi gizli durumuyla zaten kareler arasinda tutarli. Ilk karede
        // gecmis yok; 0 ile kosan cekirdek gecmisi bu kareden kurar.
        let run_net = !self.deney.skip_net;
        let run_stabilize = run_net && (!mask_is_alpha || self.deney.stabilize.is_some());
        let stabilize = if self.history_valid && run_stabilize {
            self.deney.stabilize.unwrap_or(ZAMANSAL_KARARLILIK)
        } else {
            0.0
        };
        let input_filter = self.deney.input_filter;

        let params = Params {
            width: w,
            height: h,
            small_w: s.small_w,
            small_h: s.small_h,
            mask_off: self.seg.mask_offset(),
            mask_w: mask.w as u32,
            mask_h: mask.h as u32,
            mode: background.mode(),
            input_off: self.seg.input_offset(),
            net_w: self.seg.input_size().w as u32,
            net_h: self.seg.input_size().h as u32,
            bg_w: self.bg_size.0,
            bg_h: self.bg_size.1,
            preview_w: s.preview_w,
            preview_h: s.preview_h,
            blur_radius,
            color,
            sharpness: settings.sharpness,
            coverage_off: self.seg.scratch_offset(),
            yuv_word_off: s.yuv_word_off,
            // On plan ancak ag kareyi tam cozunurlukte cozuyorsa kare
            // indeksiyle hizalanir; hizli agda maske kucuk, o yol kapali.
            fgr_off: match self.seg.foreground_offset() {
                Some(off) if mask.w as u32 == w && mask.h as u32 == h => off,
                _ => 0,
            },
            edge_lo: edge.0,
            edge_hi: edge.1,
            stabilize,
            history_off: self.seg.history_offset(),
            input_filter,
            _pad: [0; 3],
        };
        self.seg
            .queue
            .write_buffer(&self.params, 0, bytemuck::bytes_of(&params));
        self.seg.queue.write_buffer(&s.frame, 0, rgba);

        let groups = |n: u32| n.div_ceil(64);
        let mut encoder = self
            .seg
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("kare"),
            });
        {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("kare"),
                timestamp_writes: None,
            });
            // COVERAGE disindaki cekirdekler cikti elemani basina bir
            // parcacik calistiriyor; kapsam tek is grubunda indirgiyor.
            let run = |pass: &mut wgpu::ComputePass<'_>, idx: usize, threads: u32| {
                pass.set_pipeline(&self.pipelines[idx]);
                pass.set_bind_group(0, &s.bind, &[]);
                let n = if idx == COVERAGE { 1 } else { groups(threads) };
                pass.dispatch_workgroups(n, 1, 1);
            };

            if background != Background::Off {
                if run_net {
                    run(
                        &mut pass,
                        TO_INPUT,
                        (self.seg.input_size().w * self.seg.input_size().h) as u32,
                    );
                    self.seg.encode(&mut pass);
                }
                if run_stabilize {
                    run(&mut pass, STABILIZE, (mask.w * mask.h) as u32);
                }
                // Maske kapsami: modelin kisiyi bulup bulamadigini arayuze
                // bildirmek icin. Tek is grubu.
                run(&mut pass, COVERAGE, 1);
                if blur_radius > 0 {
                    let small = s.small_w * s.small_h;
                    run(&mut pass, SHRINK, small);
                    run(&mut pass, BLUR_H, small);
                    run(&mut pass, BLUR_V, small);
                }
            }
            run(&mut pass, COMPOSITE, w * h);
            run(&mut pass, PREVIEW, s.preview_w * s.preview_h);
            if s.format == Format::Yuv420 {
                run(&mut pass, YUV_LUMA, w * h / 4);
                run(&mut pass, YUV_CHROMA, (w / 2) * (h / 2) / 4 * 2);
            }
        }
        let full_bytes = s.format.frame_bytes(w, h);
        let full_src = match s.format {
            Format::Yuv420 => s.yuv_word_off as u64 * 4,
            Format::Rgba => 0,
        };
        let preview_bytes = (s.preview_w as u64) * (s.preview_h as u64) * 4;
        encoder.copy_buffer_to_buffer(&s.out, full_src, &s.read_full, 0, full_bytes);
        encoder.copy_buffer_to_buffer(&s.preview, 0, &s.read_preview, 0, preview_bytes);
        let effects_on = background != Background::Off;
        if effects_on {
            encoder.copy_buffer_to_buffer(
                &self.seg.arena,
                self.seg.scratch_offset() as u64 * 4,
                &s.read_coverage,
                0,
                4,
            );
        }
        self.seg.queue.submit(Some(encoder.finish()));
        if run_stabilize {
            self.history_valid = true;
        }

        let full = read_back(&self.seg.device, &s.read_full)?;
        let preview = read_back(&self.seg.device, &s.read_preview)?;
        let coverage = if effects_on {
            let bytes = read_back(&self.seg.device, &s.read_coverage)?;
            Some(f32::from_le_bytes(bytes[..4].try_into().unwrap()))
        } else {
            None
        };

        Ok(Processed {
            frame: full,
            preview,
            preview_size: (s.preview_w, s.preview_h),
            format: s.format,
            coverage,
        })
    }
}

#[cfg(test)]
impl Processor {
    fn deney_mut(&mut self) -> &mut Deney {
        &mut self.deney
    }

    /// Arenadan bir bolgeyi oku (maske, ag girdisi). Yalnizca testler icin;
    /// uretim yolunda arena islemciye hic inmiyor.
    pub(crate) fn read_arena(&self, off: u32, len: usize) -> Vec<f32> {
        let device = &self.seg.device;
        let staging = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("arena-okuma"),
            size: (len * 4) as u64,
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let mut enc = device.create_command_encoder(&Default::default());
        enc.copy_buffer_to_buffer(&self.seg.arena, off as u64 * 4, &staging, 0, (len * 4) as u64);
        self.seg.queue.submit(Some(enc.finish()));
        let bytes = read_back(device, &staging).expect("arena okunmali");
        bytemuck::cast_slice(&bytes).to_vec()
    }

    pub(crate) fn read_mask(&self) -> Vec<f32> {
        let m = self.seg.mask_shape();
        self.read_arena(self.seg.mask_offset(), m.w * m.h)
    }

    /// Maskeyi elle yaz; `deney.skip_net` ile birlikte kompoziti bilinen bir
    /// maskeyle sinamak icin.
    pub(crate) fn write_mask(&self, mask: &[f32]) {
        let m = self.seg.mask_shape();
        assert_eq!(mask.len(), m.w * m.h);
        self.seg.queue.write_buffer(
            &self.seg.arena,
            self.seg.mask_offset() as u64 * 4,
            bytemuck::cast_slice(mask),
        );
    }

    pub(crate) fn mask_size(&self) -> (usize, usize) {
        let m = self.seg.mask_shape();
        (m.w, m.h)
    }

    pub(crate) fn net_input(&self) -> Vec<f32> {
        let n = self.seg.input_size();
        self.read_arena(self.seg.input_offset(), n.len())
    }
}

fn read_back(device: &wgpu::Device, buffer: &wgpu::Buffer) -> Result<Vec<u8>, String> {
    let slice = buffer.slice(..);
    let (tx, rx) = std::sync::mpsc::channel();
    slice.map_async(wgpu::MapMode::Read, move |r| {
        let _ = tx.send(r);
    });
    device.poll(wgpu::Maintain::Wait);
    rx.recv()
        .map_err(|_| "kare okunamadi".to_string())?
        .map_err(|e| format!("kare eslenemedi: {e}"))?;
    let data = slice.get_mapped_range().to_vec();
    buffer.unmap();
    Ok(data)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn islemci() -> Option<Processor> {
        match Processor::new(&Model::Hizli, (640, 480)) {
            Ok(p) => Some(p),
            Err(e) => {
                eprintln!("ekran karti yok, test atlaniyor: {e}");
                None
            }
        }
    }

    /// YUV420'yi RGB'ye geri cevir - shader'daki donusumun **tersi**, ayri
    /// yazilmis. Boylece testler cekirdegin kendi matematigini tekrarlamiyor.
    /// BT.601 sinirli aralik.
    fn yuv420_to_rgb(yuv: &[u8], w: usize, h: usize) -> Vec<[u8; 3]> {
        let luma = w * h;
        let uv_w = w / 2;
        let (u_off, v_off) = (luma, luma + luma / 4);
        let mut out = Vec::with_capacity(luma);
        for y in 0..h {
            for x in 0..w {
                let yy = yuv[y * w + x] as f32;
                let ui = (y / 2) * uv_w + x / 2;
                let u = yuv[u_off + ui] as f32 - 128.0;
                let v = yuv[v_off + ui] as f32 - 128.0;
                let c = 1.164 * (yy - 16.0);
                let px = [
                    (c + 1.596 * v).clamp(0.0, 255.0) as u8,
                    (c - 0.813 * v - 0.391 * u).clamp(0.0, 255.0) as u8,
                    (c + 2.018 * u).clamp(0.0, 255.0) as u8,
                ];
                out.push(px);
            }
        }
        out
    }

    /// Kare olculeri YUV sartini saglamiyorsa RGBA'ya dusulmeli.
    #[test]
    fn bicim_secimi_olcuye_gore() {
        // Kodlayici kareleri 16'ya hizali; hepsi YUV yolunu kullanmali.
        for (w, h) in [(1280, 720), (720, 1280), (1920, 1080), (640, 480)] {
            assert_eq!(output_format(w, h), Format::Yuv420, "{w}x{h}");
        }
        // Tek genislik/yukseklik: bayt duzeyinde yaris riski, RGBA'ya dus.
        for (w, h) in [(641, 480), (640, 481), (2, 2)] {
            let f = output_format(w, h);
            if w % 4 != 0 || h % 2 != 0 {
                assert_eq!(f, Format::Rgba, "{w}x{h} RGBA'ya dusmeliydi");
            }
        }
    }

    /// YUV donusumu bilgiyi korumali: efekt kapaliyken cikti, girdi karenin
    /// ta kendisi olmali (renk uzayinda gidip gelmenin hatasi kadar sapmayla).
    #[test]
    fn yuv_donusumu_kareyi_koruyor() {
        let Some(mut p) = islemci() else { return };
        let (w, h) = (128u32, 96u32);
        // Yumusak gecisli kare: 4:2:0 alt orneklemesi renk detayini kaybeder,
        // yuksek frekansli desende karsilastirma anlamsiz olurdu.
        let mut frame = vec![255u8; (w * h * 4) as usize];
        for y in 0..h {
            for x in 0..w {
                let i = ((y * w + x) * 4) as usize;
                frame[i] = (x * 255 / w) as u8;
                frame[i + 1] = (y * 255 / h) as u8;
                frame[i + 2] = 128;
            }
        }
        let out = p
            .process(
                w,
                h,
                &frame,
                Settings {
                    background: Background::Off,
                    sharpness: 0.0,
                },
            )
            .unwrap();
        assert_eq!(out.format, Format::Yuv420);
        assert_eq!(out.frame.len(), (w * h * 3 / 2) as usize);

        let geri = yuv420_to_rgb(&out.frame, w as usize, h as usize);
        let mut toplam = 0u64;
        for (i, px) in geri.iter().enumerate() {
            for k in 0..3 {
                toplam += (px[k] as i32 - frame[i * 4 + k] as i32).unsigned_abs() as u64;
            }
        }
        let ort = toplam as f64 / (geri.len() * 3) as f64;
        eprintln!("YUV gidip gelme ortalama hatasi: {ort:.2}/255");
        assert!(ort < 3.0, "renk uzayi gidip gelmesi cok bozuyor: {ort}");
    }

    /// Duz renkte, maske disinda kalan pikseller tam olarak o renk olmali.
    #[test]
    fn duz_renk_arka_plani_uygulanir() {
        let Some(mut p) = islemci() else { return };
        let (w, h) = (128u32, 96u32);
        // Rastgele olmayan, kisiye benzemeyen bir kare: maske ~0 cikacak,
        // yani neredeyse her piksel arka plan rengine boyanmali.
        let frame: Vec<u8> = (0..(w * h * 4))
            .map(|i| if i % 4 == 3 { 255 } else { (i % 251) as u8 })
            .collect();
        let out = p
            .process(
                w,
                h,
                &frame,
                Settings {
                    background: Background::Color([1.0, 0.0, 0.0]),
                    sharpness: 1.0,
                },
            )
            .expect("islenmeli");
        assert_eq!(out.frame.len(), (w * h * 3 / 2) as usize);
        let geri = yuv420_to_rgb(&out.frame, w as usize, h as usize);
        let kirmizi = geri
            .iter()
            .filter(|c| c[0] > 200 && c[1] < 60 && c[2] < 60)
            .count();
        assert!(
            kirmizi * 2 > (w * h) as usize,
            "kare cogunlukla arka plan rengi olmaliydi, {kirmizi} piksel"
        );
    }

    /// Kapsam degeri gercekten maskeyi olcuyor mu.
    ///
    /// Demirbas portre (bas-omuz cercevesi) yuksek kapsam vermeli; kisiye
    /// benzemeyen sentetik bir kare neredeyse sifir. Ikisi arasindaki fark
    /// arayuzdeki "kisi bulunamadi" uyarisinin dayandigi sey.
    #[test]
    fn kapsam_kisiyi_ayirt_ediyor() {
        let Some(mut p) = islemci() else { return };
        let ayar = Settings {
            background: Background::Color([0.0, 0.0, 1.0]),
            sharpness: 0.35,
        };

        // Demirbas 256x256 HWC u8; RGBA'ya cevir.
        const GIRDI: &[u8] = include_bytes!("../../tests/fixtures/girdi_u8.bin");
        let mut portre = vec![255u8; 256 * 256 * 4];
        for i in 0..256 * 256 {
            portre[i * 4..i * 4 + 3].copy_from_slice(&GIRDI[i * 3..i * 3 + 3]);
        }
        let kisi = p
            .process(256, 256, &portre, ayar)
            .unwrap()
            .coverage
            .expect("efekt acikken kapsam gelmeli");

        // Gercekci "kisi yok" sahnesi: duz bir duvar. (Yapay gurultu deseni
        // uygun degil - ag onu kismen kisi sanip ~0,19 veriyor, oysa gercek
        // bir kamera oyle bir kare uretmiyor.)
        let duvar = vec![190u8; 256 * 256 * 4];
        let bos = p.process(256, 256, &duvar, ayar).unwrap().coverage.unwrap();

        eprintln!("kapsam: portre {kisi:.4}, duz duvar {bos:.4}");
        assert!(kisi > 0.2, "portrede kapsam dusuk cikti: {kisi}");
        // Arayuzdeki esikle ayni sabiti kullaniyoruz: uyari esigi degisirse
        // bu test de onunla birlikte anlamli kalsin.
        assert!(
            bos < crate::app::COVERAGE_WARN,
            "duvarda kapsam yuksek cikti: {bos}"
        );
    }

    /// Efekt kapaliyken kapsam raporlanmamali - ag hic kosmuyor.
    #[test]
    fn kapali_efektte_kapsam_yok() {
        let Some(mut p) = islemci() else { return };
        let kare = vec![128u8; 64 * 64 * 4];
        let out = p
            .process(
                64,
                64,
                &kare,
                Settings {
                    background: Background::Off,
                    sharpness: 0.0,
                },
            )
            .unwrap();
        assert!(out.coverage.is_none());
    }

    /// Efekt kapaliyken kare degismeden gecmeli.
    #[test]
    fn kapaliyken_kare_degismez() {
        let Some(mut p) = islemci() else { return };
        let (w, h) = (64u32, 64u32);
        // Duz gri: 4:2:0 alt ornekleme kayip vermez, karsilastirma temiz olur.
        let frame: Vec<u8> = (0..(w * h * 4))
            .map(|i| if i % 4 == 3 { 255 } else { 137 })
            .collect();
        let out = p
            .process(
                w,
                h,
                &frame,
                Settings {
                    background: Background::Off,
                    sharpness: 0.0,
                },
            )
            .unwrap();
        // Efekt kapali: kare degismeden gecmeli. Cikti YUV oldugu icin geri
        // cevirip karsilastiriyoruz; duz gri surekli oldugundan alt
        // ornekleme kayip vermiyor.
        let geri = yuv420_to_rgb(&out.frame, w as usize, h as usize);
        for (i, px) in geri.iter().enumerate() {
            for k in 0..3 {
                let fark = (px[k] as i32 - frame[i * 4 + k] as i32).abs();
                assert!(fark <= 3, "piksel {i} kanal {k}: {fark} fark");
            }
        }
    }

    /// Gozle denetim icin elle calistirilan kanca. Gercek bir kareyi RGBA
    /// ham olarak alip her efekti ayri dosyaya yaziyor:
    ///
    /// ```text
    /// OWNCAM_KARE=/yol/kare.rgba OWNCAM_EN=1280 OWNCAM_BOY=720 \
    ///   cargo test --release efekt_ornekleri -- --ignored --nocapture
    /// ```
    /// `OWNCAM_RENK=0.0,0.0,0.0` gibi; duz renk ornegini baska bir renkle
    /// uretmek icin. Arka planin karanlik olmasi kenardaki sizmayi cok daha
    /// gorunur yapiyor, o yuzden ayarlanabilir.
    fn renk_ortamdan(varsayilan: [f32; 3]) -> [f32; 3] {
        let Ok(v) = std::env::var("OWNCAM_RENK") else {
            return varsayilan;
        };
        let p: Vec<f32> = v.split(',').filter_map(|x| x.trim().parse().ok()).collect();
        if p.len() == 3 {
            [p[0], p[1], p[2]]
        } else {
            varsayilan
        }
    }

    #[test]
    #[ignore = "elle calistirilir; gercek kare dosyasi gerektirir"]
    fn efekt_ornekleri() {
        let Ok(path) = std::env::var("OWNCAM_KARE") else {
            eprintln!("OWNCAM_KARE verilmedi");
            return;
        };
        let w: u32 = std::env::var("OWNCAM_EN").unwrap().parse().unwrap();
        let h: u32 = std::env::var("OWNCAM_BOY").unwrap().parse().unwrap();
        let frame = std::fs::read(&path).unwrap();
        // Ag ortamdan seciliyor ve **kare olcusunde** kuruluyor: RVM tam
        // cozunurlukte calisiyor, 640x480 icin kurulmus bir plan bu kareyi
        // dogru cozmez.
        let model = Model::from_env();
        let mut p = Processor::new(&model, (w, h)).expect("ekran karti gerekli");
        eprintln!("ag: {}", model.label());

        if let Ok(bg) = std::env::var("OWNCAM_ARKAPLAN") {
            let bw: u32 = std::env::var("OWNCAM_ARKAPLAN_EN").unwrap().parse().unwrap();
            let bh: u32 = std::env::var("OWNCAM_ARKAPLAN_BOY").unwrap().parse().unwrap();
            p.set_background(bw, bh, &std::fs::read(bg).unwrap()).unwrap();
        }

        for (ad, arka) in [
            ("kapali", Background::Off),
            ("bulanik", Background::Blur(0.6)),
            ("renk", Background::Color(renk_ortamdan([0.05, 0.35, 0.6]))),
            ("foto", Background::Image),
        ] {
            let t0 = std::time::Instant::now();
            let out = p
                .process(
                    w,
                    h,
                    &frame,
                    Settings {
                        background: arka,
                        sharpness: std::env::var("OWNCAM_KESKINLIK")
                            .ok()
                            .and_then(|v| v.parse().ok())
                            .unwrap_or(0.35),
                    },
                )
                .unwrap();
            eprintln!("{ad}: {:?}", t0.elapsed());
            std::fs::write(format!("/tmp/owncam_{ad}.rgba"), &out.frame).unwrap();
            std::fs::write(format!("/tmp/owncam_{ad}_onizleme.rgba"), &out.preview).unwrap();
            eprintln!("  onizleme {:?}", out.preview_size);
        }
    }

    /// Gecis bandi aga gore: olasilikta ust sinir hep 0,5 (agin "kisi"
    /// dedigi piksel hic kararmaz), alfada 0,5 cevresinde simetrik.
    #[test]
    fn kenar_bandi_aga_gore() {
        let mut onceki_alt = -1.0f32;
        for s in [0.0, 0.35, VARSAYILAN_KESKINLIK, 1.0] {
            let (alt, ust) = edge_band(s, false);
            assert_eq!(ust, 0.5, "keskinlik {s}");
            assert!(alt < ust && alt > onceki_alt, "keskinlik {s}: alt {alt}");
            onceki_alt = alt;
        }
        assert_eq!(edge_band(0.0, true), (0.0, 0.0), "alfa 0'da dokunulmaz");
        let (alt, ust) = edge_band(KALITELI_KESKINLIK, true);
        assert!((alt + ust - 1.0).abs() < 1e-6, "alfa bandi simetrik degil");
        assert!(alt < 0.5 && ust > 0.5);
        // Kaydirac uc degerlerin disina cikamaz.
        assert_eq!(edge_band(7.0, false), edge_band(1.0, false));
        assert_eq!(edge_band(-1.0, true), edge_band(0.0, true));
    }

    /// Kompozit, olasilik maskesinde 0,5 ve ustunu **tamamen** kisi
    /// birakmali. Bu, "siyah yuzume kapliyor" sikayetinin dogrudan testi:
    /// agin yariden fazla emin oldugu piksel arka plan rengiyle harmanlanmaz.
    ///
    /// Ag kosturulmuyor; arenaya elle soldan saga 0..1 giden bir maske
    /// yaziliyor, kare bembeyaz, arka plan siyah. Cikti sutununun parlakligi
    /// dogrudan gecis egrisi.
    #[test]
    fn olasilik_maskesinde_yari_ustu_tamamen_kisi() {
        let Ok(mut p) = Processor::new(&Model::Hizli, (256, 256)) else {
            eprintln!("ekran karti yok");
            return;
        };
        let (mw, mh) = p.mask_size();
        assert_eq!((mw, mh), (256, 256), "hizli agin maskesi 256x256 olmali");
        p.deney_mut().skip_net = true;
        let maske: Vec<f32> = (0..mw * mh).map(|i| (i % mw) as f32 / 255.0).collect();
        p.write_mask(&maske);

        let beyaz = vec![255u8; 256 * 256 * 4];
        let out = p
            .process(
                256,
                256,
                &beyaz,
                Settings {
                    background: Background::Color([0.0, 0.0, 0.0]),
                    ..Settings::default()
                },
            )
            .unwrap();
        let geri = yuv420_to_rgb(&out.frame, 256, 256);
        let satir = &geri[128 * 256..129 * 256];
        let (alt, ust) = edge_band(VARSAYILAN_KESKINLIK, false);
        let mut onceki = 0u8;
        for (x, px) in satir.iter().enumerate() {
            let m = x as f32 / 255.0;
            let y = px[0];
            if m >= ust {
                assert!(y >= 250, "m={m:.3}: kisi pikseli karardi ({y})");
            }
            if m <= alt {
                assert!(y <= 5, "m={m:.3}: arka plan pikseli acik kaldi ({y})");
            }
            assert!(
                y as i32 + 2 >= onceki as i32,
                "x={x}: gecis tekduze degil ({onceki} -> {y})"
            );
            onceki = y;
        }
        // Gecis bandi gercekten var - ikili kesim degil.
        let ara = satir.iter().filter(|px| px[0] > 20 && px[0] < 235).count();
        assert!(ara >= 10, "gecis bandi cok dar: {ara} sutun");
    }

    /// Alan ortalamasi ince deseni ortalamali; iki dogrusal ornekleme ise
    /// 5 kat kucultmede tek piksele bakip 0 ya da 1 verir (ortusme).
    #[test]
    fn alan_ortalamasi_ince_deseni_ortalar() {
        let Ok(mut p) = Processor::new(&Model::Hizli, (1280, 720)) else {
            eprintln!("ekran karti yok");
            return;
        };
        let (w, h) = (1280u32, 720u32);
        let mut frame = vec![255u8; (w * h * 4) as usize];
        for y in 0..h {
            for x in 0..w {
                let v = if x % 2 == 0 { 0 } else { 255 };
                let i = ((y * w + x) * 4) as usize;
                frame[i..i + 3].fill(v);
            }
        }
        let ayar = Settings {
            background: Background::Color([0.0, 0.0, 0.0]),
            ..Settings::default()
        };
        let sapma = |girdi: &[f32]| {
            girdi
                .iter()
                .map(|v| (v - 0.5).abs())
                .fold(0.0f32, f32::max)
        };
        p.process(w, h, &frame, ayar).unwrap();
        let alan = sapma(&p.net_input());
        p.deney_mut().input_filter = FILTER_BILINEAR;
        p.process(w, h, &frame, ayar).unwrap();
        let ikidogrusal = sapma(&p.net_input());
        eprintln!("0,5'ten en buyuk sapma: alan {alan:.3}, iki dogrusal {ikidogrusal:.3}");
        // 5 sutunluk pencerede 2 ya da 3 acik sutun: 0,4 ya da 0,6.
        assert!(alan <= 0.15, "alan ortalamasi deseni ortalamadi: {alan}");
        assert!(ikidogrusal >= 0.45, "iki dogrusal ornekleme ortusmuyor mu? {ikidogrusal}");
    }

    /// Demirbas portre, RGBA olarak.
    fn portre_rgba() -> Vec<u8> {
        const GIRDI: &[u8] = include_bytes!("../../tests/fixtures/girdi_u8.bin");
        let mut portre = vec![255u8; 256 * 256 * 4];
        for i in 0..256 * 256 {
            portre[i * 4..i * 4 + 3].copy_from_slice(&GIRDI[i * 3..i * 3 + 3]);
        }
        portre
    }

    fn xorshift(state: &mut u32) -> f32 {
        let mut x = *state;
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        *state = x;
        (x as f32) / (u32::MAX as f32)
    }

    /// Kareye piksel basina bagimsiz gurultu ekle (+-`seviye`/255).
    fn gurultulu(frame: &[u8], seviye: f32, tohum: &mut u32) -> Vec<u8> {
        frame
            .iter()
            .enumerate()
            .map(|(i, &v)| {
                if i % 4 == 3 {
                    return v;
                }
                let n = (xorshift(tohum) - 0.5) * 2.0 * seviye;
                (v as f32 + n).clamp(0.0, 255.0).round() as u8
            })
            .collect()
    }

    /// Ardisik iki maske arasinda 0,5 esigini atlayan piksel orani ve
    /// ortalama mutlak fark.
    fn titreme(a: &[f32], b: &[f32]) -> (f64, f64) {
        let mut flip = 0usize;
        let mut delta = 0.0f64;
        for (x, y) in a.iter().zip(b) {
            if (*x > 0.5) != (*y > 0.5) {
                flip += 1;
            }
            delta += (x - y).abs() as f64;
        }
        (flip as f64 / a.len() as f64, delta / a.len() as f64)
    }

    /// Zamansal kararlilik ayni sahnenin gurultulu karelerinde titremeyi
    /// dusurmeli; ilk kare ise oncekiyle harmanlanmadan, oldugu gibi gecmeli.
    #[test]
    fn zamansal_kararlilik_titremeyi_azaltiyor() {
        let Ok(mut p) = Processor::new(&Model::Hizli, (256, 256)) else {
            eprintln!("ekran karti yok");
            return;
        };
        let ayar = Settings {
            background: Background::Color([0.0, 0.0, 0.0]),
            ..Settings::default()
        };
        let portre = portre_rgba();
        let dizi = |p: &mut Processor| -> Vec<Vec<f32>> {
            let mut tohum = 0x2545_F491u32;
            p.reset();
            (0..8)
                .map(|_| {
                    let kare = gurultulu(&portre, 3.0, &mut tohum);
                    p.process(256, 256, &kare, ayar).unwrap();
                    p.read_mask()
                })
                .collect()
        };
        p.deney_mut().stabilize = Some(0.0);
        let ham = dizi(&mut p);
        p.deney_mut().stabilize = None;
        let kararli = dizi(&mut p);

        let ozet = |m: &[Vec<f32>]| {
            let (mut f, mut d) = (0.0, 0.0);
            for w in m.windows(2) {
                let (fi, di) = titreme(&w[0], &w[1]);
                f += fi;
                d += di;
            }
            (f / (m.len() - 1) as f64, d / (m.len() - 1) as f64)
        };
        let (ham_flip, ham_delta) = ozet(&ham);
        let (kararli_flip, kararli_delta) = ozet(&kararli);
        eprintln!(
            "titreme: ham esik atlama {ham_flip:.5} fark {ham_delta:.5}; \
             kararli esik atlama {kararli_flip:.5} fark {kararli_delta:.5}"
        );
        assert!(kararli_delta < ham_delta, "kararlilik farki dusurmedi");
        assert!(kararli_flip <= ham_flip, "kararlilik esik atlamayi artirdi");
        // Ilk karede gecmis yok: sonuc ham maskeyle birebir ayni olmali.
        assert_eq!(ham[0], kararli[0], "ilk kare oncekiyle harmanlanmamali");
        // Sonraki karelerde gercekten harmanlaniyor.
        assert_ne!(ham[1], kararli[1]);
    }

    /// `reset()` gecmisi unutmali: sonraki kare tek basina islenmis gibi.
    #[test]
    fn sifirlama_gecmisi_unutuyor() {
        let Ok(mut p) = Processor::new(&Model::Hizli, (256, 256)) else {
            eprintln!("ekran karti yok");
            return;
        };
        let ayar = Settings {
            background: Background::Color([0.0, 0.0, 0.0]),
            ..Settings::default()
        };
        let portre = portre_rgba();
        // Belirgin bir "onceki": ters cevrilmis portre.
        let ters: Vec<u8> = portre
            .iter()
            .enumerate()
            .map(|(i, &v)| if i % 4 == 3 { v } else { 255 - v })
            .collect();
        p.process(256, 256, &ters, ayar).unwrap();
        p.process(256, 256, &portre, ayar).unwrap();
        let harmanli = p.read_mask();
        p.reset();
        p.process(256, 256, &portre, ayar).unwrap();
        let tek = p.read_mask();
        assert_ne!(harmanli, tek, "gecmis hic etki etmemis");
        p.deney_mut().stabilize = Some(0.0);
        p.reset();
        p.process(256, 256, &portre, ayar).unwrap();
        assert_eq!(tek, p.read_mask(), "sifirlama sonrasi kare ham olmali");
    }

    /// Kareyi kesirli miktarda kaydir (iki dogrusal). Olcum dizisi icin:
    /// gercek videoda kisi hic kipirdamasa da kare kare kaymalar olur.
    fn kaydir(frame: &[u8], w: usize, h: usize, dx: f32, dy: f32) -> Vec<u8> {
        let px = |x: i32, y: i32| -> [f32; 3] {
            let x = x.clamp(0, w as i32 - 1) as usize;
            let y = y.clamp(0, h as i32 - 1) as usize;
            let i = (y * w + x) * 4;
            [frame[i] as f32, frame[i + 1] as f32, frame[i + 2] as f32]
        };
        let mut out = vec![255u8; w * h * 4];
        for y in 0..h {
            for x in 0..w {
                let sx = x as f32 - dx;
                let sy = y as f32 - dy;
                let (x0, y0) = (sx.floor() as i32, sy.floor() as i32);
                let (tx, ty) = (sx - sx.floor(), sy - sy.floor());
                let (a, b, c, d) = (px(x0, y0), px(x0 + 1, y0), px(x0, y0 + 1), px(x0 + 1, y0 + 1));
                let i = (y * w + x) * 4;
                for k in 0..3 {
                    let v = (a[k] * (1.0 - tx) + b[k] * tx) * (1.0 - ty)
                        + (c[k] * (1.0 - tx) + d[k] * tx) * ty;
                    out[i + k] = v.round() as u8;
                }
            }
        }
        out
    }

    /// **Olcum kancasi**: gercek karelerde kenar bandi, kucultme filtresi ve
    /// zamansal kararliligin etkisi. Sayilar `desktop/README.md`'de.
    ///
    /// ```text
    /// OWNCAM_KARELER=/yol/a.rgba:720x1280,/yol/b.rgba:1280x720 \
    ///   OWNCAM_OLCUM_DIZIN=/tmp/olcum \
    ///   cargo test --release kararlilik_olcumu -- --ignored --nocapture
    /// ```
    /// Dizine her kare icin eski ve yeni bandla siyah arka planli kompozit
    /// (YUV420) yaziliyor; `ffmpeg -f rawvideo -pix_fmt yuv420p -s WxH` ile
    /// PNG'ye cevrilip bakiliyor.
    #[test]
    #[ignore = "olcum; gercek kare dosyalari gerektirir"]
    fn kararlilik_olcumu() {
        let Ok(liste) = std::env::var("OWNCAM_KARELER") else {
            eprintln!("OWNCAM_KARELER verilmedi");
            return;
        };
        let dizin = std::env::var("OWNCAM_OLCUM_DIZIN").ok();
        let siyah = Settings {
            background: Background::Color([0.0, 0.0, 0.0]),
            ..Settings::default()
        };
        let eski_band = (0.5 - 0.164, 0.5 + 0.164); // simetrik, keskinlik 0,70
        for (n, girdi) in liste.split(',').enumerate() {
            let (yol, olcu) = girdi.rsplit_once(':').expect("yol:WxH");
            let (w, h) = olcu.split_once('x').expect("WxH");
            let (w, h): (usize, usize) = (w.parse().unwrap(), h.parse().unwrap());
            let frame = std::fs::read(yol).expect("kare okunmali");
            assert_eq!(frame.len(), w * h * 4, "{yol}: boyut tutmuyor");
            let mut p = Processor::new(&Model::Hizli, (w as u32, h as u32)).expect("ekran karti");
            eprintln!("== {yol} ({w}x{h})");

            // 1) Kenar bandi: agin 0,5 siluetine gore, eski ve yeni bandin
            // kisiyi ne kadar karartip arka plani ne kadar sizdirdigi.
            p.reset();
            let cikti_yeni = p.process(w as u32, h as u32, &frame, siyah).unwrap();
            let maske = p.read_mask();
            let siluet = maske.iter().filter(|m| **m >= 0.5).count().max(1);
            let smooth = |lo: f32, hi: f32, x: f32| {
                let t = ((x - lo) / (hi - lo)).clamp(0.0, 1.0);
                t * t * (3.0 - 2.0 * t)
            };
            for (ad, (lo, hi)) in [("eski", eski_band), ("yeni", edge_band(VARSAYILAN_KESKINLIK, false))] {
                let karanlik = maske
                    .iter()
                    .filter(|m| **m >= 0.5 && smooth(lo, hi, **m) < 0.95)
                    .count();
                let halka = maske
                    .iter()
                    .filter(|m| **m < 0.5 && smooth(lo, hi, **m) > 0.05)
                    .count();
                eprintln!(
                    "  band {ad} [{lo:.3},{hi:.3}]: kisi icinde kararan %{:.2}, disinda sizan halka %{:.2} (siluet alanina gore)",
                    100.0 * karanlik as f64 / siluet as f64,
                    100.0 * halka as f64 / siluet as f64
                );
            }
            eprintln!("  kapsam {:.3}", cikti_yeni.coverage.unwrap());
            if let Some(d) = &dizin {
                std::fs::write(format!("{d}/kare{n}_yeni.yuv"), &cikti_yeni.frame).unwrap();
                p.deney_mut().edge = Some(eski_band);
                p.reset();
                let eski = p.process(w as u32, h as u32, &frame, siyah).unwrap();
                std::fs::write(format!("{d}/kare{n}_eski.yuv"), &eski.frame).unwrap();
                p.deney_mut().edge = None;
                let bytes: Vec<u8> = maske.iter().map(|m| (m * 255.0) as u8).collect();
                std::fs::write(format!("{d}/kare{n}_maske.gray"), bytes).unwrap();
            }

            // 2) Zamansal: kucuk kaymalar + gurultu, dort yapilandirma.
            let kareler: Vec<Vec<u8>> = {
                let mut tohum = 0x9E37_79B9u32;
                (0..16)
                    .map(|_| {
                        let dx = (xorshift(&mut tohum) - 0.5) * 3.0;
                        let dy = (xorshift(&mut tohum) - 0.5) * 3.0;
                        gurultulu(&kaydir(&frame, w, h, dx, dy), 2.0, &mut tohum)
                    })
                    .collect()
            };
            let siluet_maske: Vec<bool> = maske.iter().map(|m| *m >= 0.5).collect();
            for (filtre, filtre_ad) in [(FILTER_BILINEAR, "iki dogrusal"), (FILTER_AREA, "alan")] {
                for kararlilik in [0.0f32, ZAMANSAL_KARARLILIK] {
                    p.deney_mut().input_filter = filtre;
                    p.deney_mut().stabilize = Some(kararlilik);
                    p.reset();
                    let mut onceki: Option<Vec<f32>> = None;
                    let (mut flip, mut delta, mut ic_flip, mut say) = (0.0, 0.0, 0.0, 0);
                    for kare in &kareler {
                        p.process(w as u32, h as u32, kare, siyah).unwrap();
                        let m = p.read_mask();
                        if let Some(o) = &onceki {
                            let (f, d) = titreme(o, &m);
                            flip += f;
                            delta += d;
                            // Siluetin icinde esik atlayan = yuzde yanip sonen leke.
                            let ic = m
                                .iter()
                                .zip(o)
                                .zip(&siluet_maske)
                                .filter(|((a, b), s)| **s && ((**a > 0.5) != (**b > 0.5)))
                                .count();
                            ic_flip += ic as f64 / siluet as f64;
                            say += 1;
                        }
                        onceki = Some(m);
                    }
                    eprintln!(
                        "  {filtre_ad:12} kararlilik {kararlilik:.1}: esik atlayan %{:.3}, fark {:.5}, siluet icinde atlayan %{:.3}",
                        100.0 * flip / say as f64,
                        delta / say as f64,
                        100.0 * ic_flip / say as f64
                    );
                }
            }

            // 3) Kotu isik: kare 0,3'e karartilip gurultu bindiriliyor; iyi
            // isiktaki siluetin icinde arka plana dusen piksel = yuzdeki delik.
            for (filtre, filtre_ad) in [(FILTER_BILINEAR, "iki dogrusal"), (FILTER_AREA, "alan")] {
                for kararlilik in [0.0f32, ZAMANSAL_KARARLILIK] {
                    p.deney_mut().input_filter = filtre;
                    p.deney_mut().stabilize = Some(kararlilik);
                    p.reset();
                    let mut tohum = 0x1234_5678u32;
                    let (mut delik, mut say) = (0.0, 0);
                    for kare in kareler.iter().take(8) {
                        let karanlik: Vec<u8> = kare
                            .iter()
                            .enumerate()
                            .map(|(i, &v)| if i % 4 == 3 { v } else { (v as f32 * 0.3) as u8 })
                            .collect();
                        let karanlik = gurultulu(&karanlik, 4.0, &mut tohum);
                        p.process(w as u32, h as u32, &karanlik, siyah).unwrap();
                        let m = p.read_mask();
                        let d = m
                            .iter()
                            .zip(&siluet_maske)
                            .filter(|(a, s)| **s && **a < 0.5)
                            .count();
                        delik += d as f64 / siluet as f64;
                        say += 1;
                    }
                    eprintln!(
                        "  kotu isik {filtre_ad:12} kararlilik {kararlilik:.1}: siluet icinde delik %{:.2}",
                        100.0 * delik / say as f64
                    );
                }
            }
            p.deney_mut().input_filter = FILTER_AREA;
            p.deney_mut().stabilize = None;
        }
    }

    /// Onizleme alani butcede kalmali ve en-boy oranini korumali.
    #[test]
    fn onizleme_olcegi_makul() {
        let Some(mut p) = islemci() else { return };
        for (w, h) in [(1280u32, 720u32), (720, 1280)] {
            let frame = vec![255u8; (w * h * 4) as usize];
            let out = p
                .process(w, h, &frame, Settings::default())
                .expect("islenmeli");
            let (pw, ph) = out.preview_size;
            assert!(pw * ph <= PREVIEW_PIXELS * 2, "onizleme cok buyuk {pw}x{ph}");
            let oran = (pw as f64 / ph as f64) / (w as f64 / h as f64);
            assert!((oran - 1.0).abs() < 0.05, "en-boy bozuldu: {pw}x{ph}");
            assert_eq!(out.preview.len(), (pw * ph * 4) as usize);
        }
    }
}
