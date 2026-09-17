//! Kaliteli agin (RVM) agirliklarini kullanicinin veri dizinine indirir.
//!
//! Agirliklar depoda **yok** ve olamaz: RVM GPL-3.0, OwnCam MIT. Ama "dosyayi
//! kendin indir, sonra uygulamada goster" kimsenin yapmadigi bir adim ve
//! bedeli agir: dosya yokken hizli ag sessizce devreye giriyor ve toplantida
//! yuzde arka plan rengi lekeler cikiyor (kullanicida yasandi). Bu modul o
//! adimi tek tusa indiriyor. Dosya dogrudan RVM'nin kendi surum sayfasindan
//! kullanicinin makinesine iniyor; biz dagitmiyoruz, yalnizca yolu biliyoruz.
//!
//! Tasima `curl` alt sureciyle: `ureq` TLS'siz derleniyor ve ikiliye bir TLS
//! yigini bindirmek istemedik - dosya secicide `rfd` yerine zenity'nin
//! secilmesiyle ayni gerekce. Indirilen dosya SHA-256 ile dogrulaniyor ve
//! yalnizca dogruysa yerine konuyor: yarim ya da bozuk bir dosya hicbir zaman
//! agirlik olarak secilmiyor.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};

use sha2::{Digest, Sha256};

/// RVM'nin v1.0.0 surumundeki ONNX dosyasi.
pub const RVM_URL: &str = "https://github.com/PeterL1n/RobustVideoMatting/releases/download/v1.0.0/rvm_mobilenetv3_fp32.onnx";

/// O dosyanin ozeti. Surum degisirse burasi da degismeli; ozeti tutmayan
/// dosya kabul edilmiyor.
pub const RVM_SHA256: &str = "88d4531297118f595bf2fd60f6f566aec2e559393802d1f436c380f0cbbd2828";

/// Dosyanin boyu (bayt); ilerleme yazisi icin.
pub const RVM_BOYUT: u64 = 14_975_696;

#[derive(Debug, Clone, PartialEq)]
pub enum Durum {
    Bekliyor,
    /// Alt surec calisiyor; ilerleme `part` dosyasinin boyundan okunuyor.
    Indiriliyor { part: PathBuf },
    Dogrulaniyor,
    /// Dosya yerinde ve ozeti dogru. Arayuz bunu bir kez alip agi seciyor.
    Hazir(PathBuf),
    Hata(String),
}

pub type Paylasilan = Arc<Mutex<Durum>>;

/// Indirmeyi ayri is parcaciginda baslat. `hedef_dizin` yoksa yaratilir.
pub fn baslat(hedef_dizin: PathBuf, dosya_adi: &str, durum: Paylasilan) {
    let hedef = hedef_dizin.join(dosya_adi);
    std::thread::spawn(move || {
        let sonuc = indir(&hedef, &durum);
        *durum.lock().unwrap() = match sonuc {
            Ok(()) => Durum::Hazir(hedef),
            Err(e) => Durum::Hata(e),
        };
    });
}

fn indir(hedef: &Path, durum: &Paylasilan) -> Result<(), String> {
    let dizin = hedef.parent().ok_or("hedef dizin yok")?;
    std::fs::create_dir_all(dizin)
        .map_err(|e| format!("{} yaratilamadi: {e}", dizin.display()))?;
    let part = part_yolu(hedef);
    let _ = std::fs::remove_file(&part);
    *durum.lock().unwrap() = Durum::Indiriliyor { part: part.clone() };

    let out = Command::new("curl")
        .args(["--fail", "--location", "--silent", "--show-error", "--retry", "3"])
        .arg("--output")
        .arg(&part)
        .arg(RVM_URL)
        .output()
        .map_err(|e| format!("curl calistirilamadi ({e}); elle indir: {RVM_URL}"))?;
    if !out.status.success() {
        let _ = std::fs::remove_file(&part);
        let hata = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(format!("indirme basarisiz: {hata}"));
    }

    *durum.lock().unwrap() = Durum::Dogrulaniyor;
    dogrula_ve_yerlestir(&part, hedef, RVM_SHA256)
}

/// Inen dosyanin gecici adi: hedefin yaninda, `.part` ekiyle.
fn part_yolu(hedef: &Path) -> PathBuf {
    let mut ad = hedef.file_name().unwrap_or_default().to_os_string();
    ad.push(".part");
    hedef.with_file_name(ad)
}

/// `part` dosyasinin ozeti `beklenen` ise `hedef`e tasi; degilse sil ve
/// hata don. Tasima `rename` ile: hedefte ya tam dosya var ya hic yok.
pub fn dogrula_ve_yerlestir(part: &Path, hedef: &Path, beklenen: &str) -> Result<(), String> {
    let ozet = {
        let f = std::fs::File::open(part)
            .map_err(|e| format!("indirilen dosya acilamadi: {e}"))?;
        sha256_hex(f).map_err(|e| format!("indirilen dosya okunamadi: {e}"))?
    };
    if ozet != beklenen {
        let _ = std::fs::remove_file(part);
        return Err(format!(
            "ozet tutmuyor (beklenen {}..., gelen {}...); dosya silindi",
            &beklenen[..12],
            &ozet[..12]
        ));
    }
    std::fs::rename(part, hedef)
        .map_err(|e| format!("{} yerine konamadi: {e}", hedef.display()))
}

pub fn sha256_hex(mut r: impl Read) -> std::io::Result<String> {
    let mut h = Sha256::new();
    let mut buf = [0u8; 1 << 16];
    loop {
        let n = r.read(&mut buf)?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Ok(h.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

/// Ilerleme metni: `.part` dosyasinin o anki boyu.
pub fn ilerleme(part: &Path) -> String {
    let inen = std::fs::metadata(part).map(|m| m.len()).unwrap_or(0);
    format!("{:.1} / {:.1} MB", inen as f64 / 1e6, RVM_BOYUT as f64 / 1e6)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gecici(ad: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("owncam-indir-{}-{ad}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    /// Bilinen vektor: SHA-256("abc").
    #[test]
    fn sha256_bilinen_vektor() {
        assert_eq!(
            sha256_hex(&b"abc"[..]).unwrap(),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(RVM_SHA256.len(), 64, "ozet sabiti 64 hex karakter olmali");
    }

    /// Ozet dogruysa dosya yerine gecer ve `.part` kalmaz.
    #[test]
    fn dogru_ozet_yerlestirir() {
        let d = gecici("dogru");
        let hedef = d.join("ag.onnx");
        let part = part_yolu(&hedef);
        std::fs::write(&part, b"abc").unwrap();
        dogrula_ve_yerlestir(
            &part,
            &hedef,
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad",
        )
        .unwrap();
        assert_eq!(std::fs::read(&hedef).unwrap(), b"abc");
        assert!(!part.exists(), ".part kalmamali");
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// Ozet tutmuyorsa hedefe **hicbir sey** yazilmaz ve `.part` silinir:
    /// bozuk dosya asla ag olarak secilemez.
    #[test]
    fn yanlis_ozet_hic_dosya_birakmaz() {
        let d = gecici("yanlis");
        let hedef = d.join("ag.onnx");
        let part = part_yolu(&hedef);
        std::fs::write(&part, b"abd").unwrap();
        let hata = dogrula_ve_yerlestir(
            &part,
            &hedef,
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad",
        )
        .unwrap_err();
        assert!(hata.contains("ozet tutmuyor"), "{hata}");
        assert!(!hedef.exists(), "bozuk dosya yerine konmus");
        assert!(!part.exists(), ".part silinmeli");
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn part_adi_hedefin_yaninda() {
        let p = part_yolu(Path::new("/x/y/rvm.onnx"));
        assert_eq!(p, Path::new("/x/y/rvm.onnx.part"));
    }

    /// Gercek indirme: ag baglantisi ve ~15 MB gerektirir, elle kosulur.
    ///
    /// ```text
    /// cargo test --release gercek_indirme -- --ignored --nocapture
    /// ```
    #[test]
    #[ignore = "ag baglantisi gerektirir"]
    fn gercek_indirme() {
        let d = gecici("gercek");
        let durum: Paylasilan = Arc::new(Mutex::new(Durum::Bekliyor));
        let hedef = d.join("rvm.onnx");
        indir(&hedef, &durum).expect("indirme");
        let boy = std::fs::metadata(&hedef).unwrap().len();
        assert_eq!(boy, RVM_BOYUT);
        assert_eq!(
            sha256_hex(std::fs::File::open(&hedef).unwrap()).unwrap(),
            RVM_SHA256
        );
        eprintln!("indi ve dogrulandi: {} bayt", boy);
        std::fs::remove_dir_all(&d).unwrap();
    }
}
