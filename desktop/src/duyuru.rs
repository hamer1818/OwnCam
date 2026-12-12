//! Tarayicilara "kamera listesi degisti" dedirtmek.
//!
//! **Sorun:** OwnCam'in sanal kamerasi `exclusive_caps=1` ile tanimli - bir
//! uretici yazmaya baslayana kadar "kamera" degil, cikis cihazi gibi gorunuyor
//! (Chrome cift yonlu cihazlari listelemedigi icin bu ayar sart). Uretici
//! baslayinca yetenekleri `Video Capture`a donuyor, ama bu **hicbir olay
//! uretmiyor**: ne udev olayi, ne /dev'de dosya degisikligi. Tarayicilar kamera
//! listesini acilista bir kez tariyor ve sonra yalnizca /dev'de bir video
//! cihazi eklenip silinince yeniliyor (Firefox/Zen inotify ile, Chrome udev
//! ile). Sonuc: OwnCam tarayicidan sonra acilirsa tarayici onu gormuyor,
//! yeniden baslatmak gerekiyordu. Olculdu: uretici yazarken
//! `v4l2-ctl --info` "Video Capture" diyor ama PipeWire'in kaynak listesi
//! degismiyor.
//!
//! **Cozum:** ilk kare yazildiktan sonra v4l2loopback'in kontrol cihaziyla
//! gecici bir loopback cihazi ekleyip siliyoruz. Chrome udev'in video4linux
//! ekle/sil olaylarini dinliyor, ona bu yetiyor. Firefox/Zen ise yalnizca
//! **`/dev/v4l/by-path/`** klasorunu inotify ile izliyor
//! (`device_info_v4l2.cc`, `HandleEvent`) - udev oraya yalnizca fiziksel
//! (USB) kameralar icin baglanti koyuyor, sanal cihaz icin degil. Olculdu:
//! kural olmadan gecici cihaz Zen'in listesini degistirmedi. Bu yuzden
//! `kur.sh`'deki udev kurali [`ETIKET`] adli cihaz icin oraya bir baglanti
//! olusturuyor; ekleme ve silme Zen'e iki `DeviceChange` veriyor, liste
//! yeniden taraniyor ve o anda yazmakta olan OwnCam kamera olarak bulunuyor.
//! Gecici cihaz `exclusive_caps` ile ve ureticisiz oldugu icin kendisi hicbir
//! listede kamera olarak gorunmuyor.
//!
//! Kontrol cihazi varsayilan olarak root'a ait; ayni udev kurali onu
//! `video` grubuna aciyor. Erisim yoksa sessizce degil, bir kez uyararak
//! vazgeciyoruz: yayin bundan etkilenmiyor, yalnizca tarayicinin yeniden
//! baslatilmasi gerekiyor.

use std::fs::OpenOptions;
use std::os::fd::AsRawFd;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Mutex;
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const KONTROL: &str = "/dev/v4l2loopback";
/// Gecici cihazin adi. `kur.sh`'deki udev kurali bu adla eslesiyor - ikisi
/// birlikte degismeli.
pub const ETIKET: &str = "OwnCam-duyuru";

/// `struct v4l2_loopback_config` (v4l2loopback.h, 0.12 - 0.15).
#[repr(C)]
struct Yapilandirma {
    output_nr: i32,
    capture_nr: i32,
    card_label: [u8; 32],
    min_width: u32,
    max_width: u32,
    min_height: u32,
    max_height: u32,
    max_buffers: i32,
    max_openers: i32,
    debug: i32,
    announce_all_caps: i32,
}

/// Linux `_IOW(type, nr, size)`.
const fn iow(nr: u64, size: usize) -> u64 {
    (1 << 30) | ((size as u64) << 16) | ((b'~' as u64) << 8) | nr
}
const CTL_ADD: u64 = iow(1, std::mem::size_of::<Yapilandirma>());
const CTL_REMOVE: u64 = iow(2, std::mem::size_of::<u32>());

/// Gecici cihazin yasadigi sure: tarayicinin inotify/udev olayini alip
/// listeyi yeniden taramasina yetsin.
const BEKLE: Duration = Duration::from_millis(400);
/// Ust uste yeniden baglanmalarda tarayicilari her seferinde durtmeyelim.
const EN_SIK: u64 = 10;

static SON: AtomicU64 = AtomicU64::new(0);
static UYARILDI: AtomicBool = AtomicBool::new(false);
/// Ayni anda iki duyuru, iki gecici cihaz demek; tek tek.
static KILIT: Mutex<()> = Mutex::new(());

/// Arka planda duyur; alici is parcacigini bekletmez.
pub fn tarayicilara_duyur() {
    let simdi = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let son = SON.load(Ordering::Relaxed);
    if simdi.saturating_sub(son) < EN_SIK
        || SON
            .compare_exchange(son, simdi, Ordering::Relaxed, Ordering::Relaxed)
            .is_err()
    {
        return;
    }
    thread::spawn(|| match duyur() {
        Ok(nr) => eprintln!("[sanal kamera] tarayicilara duyuruldu (gecici /dev/video{nr})"),
        Err(e) => {
            if !UYARILDI.swap(true, Ordering::Relaxed) {
                eprintln!(
                    "[sanal kamera] tarayicilara duyurulamadi: {e} - tarayici OwnCam'i \
                     ancak yeniden baslatilinca gorur. Cozum: linux/kur.sh'yi yeniden calistir \
                     (v4l2loopback kontrol cihazina 'video' grubu erisimi)."
                );
            }
        }
    });
}

fn duyur() -> Result<i32, String> {
    let _tek = KILIT.lock().unwrap_or_else(|e| e.into_inner());
    let kontrol = OpenOptions::new()
        .read(true)
        .write(true)
        .open(KONTROL)
        .map_err(|e| format!("{KONTROL}: {e}"))?;
    let fd = kontrol.as_raw_fd();

    let mut ad = [0u8; 32];
    ad[..ETIKET.len()].copy_from_slice(ETIKET.as_bytes());
    let yapilandirma = Yapilandirma {
        output_nr: -1,
        capture_nr: -1,
        card_label: ad,
        min_width: 0,
        max_width: 0,
        min_height: 0,
        max_height: 0,
        max_buffers: 0,
        max_openers: 0,
        debug: 0,
        // exclusive_caps: ureticisiz oldugu icin hicbir yerde kamera sayilmasin.
        announce_all_caps: 0,
    };
    // SAFETY: fd gecerli ve acik; yapilandirma surucunun bekledigi C yapisi,
    // cagri boyunca yasiyor.
    let nr = unsafe { libc::ioctl(fd, CTL_ADD as _, &yapilandirma as *const Yapilandirma) };
    if nr < 0 {
        return Err(format!("gecici cihaz eklenemedi: {}", std::io::Error::last_os_error()));
    }

    thread::sleep(BEKLE);

    // PipeWire/WirePlumber yeni cihazi yoklamak icin kisa sure acik tutabiliyor;
    // o arada silme EBUSY doner. Birkac kez dene.
    for _ in 0..20 {
        // SAFETY: CTL_REMOVE cihaz numarasini isaretci degil deger olarak aliyor.
        let r = unsafe { libc::ioctl(fd, CTL_REMOVE as _, nr as libc::c_ulong) };
        if r == 0 {
            return Ok(nr);
        }
        let hata = std::io::Error::last_os_error();
        if hata.raw_os_error() != Some(libc::EBUSY) {
            return Err(format!("gecici /dev/video{nr} silinemedi: {hata}"));
        }
        thread::sleep(Duration::from_millis(250));
    }
    Err(format!("gecici /dev/video{nr} mesgul kaldi, silinemedi"))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Surucunun ABI'si: yapi 72 bayt, ioctl numaralari v4l2loopback.h'deki
    /// `_IOW('~', 1, struct v4l2_loopback_config)` ve `_IOW('~', 2, __u32)`.
    /// Yanlis boyut, surucuye cop gondermek demek.
    #[test]
    fn ioctl_numaralari_basliktakiyle_ayni() {
        assert_eq!(std::mem::size_of::<Yapilandirma>(), 72);
        assert_eq!(CTL_ADD, 0x4048_7e01);
        assert_eq!(CTL_REMOVE, 0x4004_7e02);
    }

    /// udev kurali gecici cihazi adindan taniyor; ad ve kural ayni kalmali.
    #[test]
    fn udev_kurali_etiketle_eslesiyor() {
        const KUR: &str = include_str!("../../linux/kur.sh");
        assert!(
            KUR.contains(&format!("ATTR{{name}}==\"{ETIKET}\"")),
            "kur.sh'deki udev kurali {ETIKET} adini aramiyor"
        );
        assert!(ETIKET.len() < 32, "card_label 32 baytlik");
    }

    /// Gercek surucude gecici cihazi ekleyip siler; arkada cihaz kalmamali.
    /// Kontrol cihazina erisim gerekiyor (kur.sh'deki udev kurali).
    ///
    ///   cargo test --release gercek_duyuru -- --ignored --nocapture
    #[test]
    #[ignore]
    fn gercek_duyuru() {
        let nr = duyur().expect("duyuru basarisiz");
        let yol = format!("/dev/video{nr}");
        assert!(!std::path::Path::new(&yol).exists(), "{yol} silinmedi");
        eprintln!("gecici {yol} eklendi ve silindi");
    }
}
