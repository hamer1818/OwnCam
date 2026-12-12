#!/usr/bin/env bash
# OwnCam - Linux'a tek komutla kurulum.
#
#   curl -fsSL https://raw.githubusercontent.com/hamer1818/OwnCam/main/linux/kur.sh | bash
#
# Sirayla:
#   1. Gerekli paketleri kurar: ffmpeg, v4l-utils, curl, v4l2loopback   (sudo)
#   2. Sanal kamera cihazini tanimlar (/dev/video11) ve modulu yukler    (sudo)
#   3. Son surumun Linux arsivini GitHub'dan indirir, SHA-256 ile dogrular
#   4. Masaustu uygulamasini ve yardimci betikleri ~/.local altina kurar
#
# Telefon tarafi bu betigin isi degil: APK'yi surumler sayfasindan indirip
# telefona kur (bkz. sonundaki ozet ve KURULUM.md bolum 1).
#
# Ayarlar (ortam degiskeni):
#   OWNCAM_SISTEM=0      sistem adimlarini (1 ve 2) atla, sudo isteme
#   OWNCAM_SURUM=v0.2.0  belirli bir surum (varsayilan: en son)
#   OWNCAM_ARSIV=/yol/owncam-X-linux-x86_64.tar.gz   elde arsiv, ag gerekmez
#
# Acilmis bir surum arsivinin ya da deponun icinden calistirilinca yanindaki
# dosyalari kullanir, hicbir sey indirmez. Yeniden calistirmak guvenli:
# kurulu olani gunceller.
set -euo pipefail

DEPO="hamer1818/OwnCam"
MODPROBE_CONF=/etc/modprobe.d/v4l2loopback.conf
MODLOAD_CONF=/etc/modules-load.d/v4l2loopback.conf
UDEV_KURAL=/etc/udev/rules.d/70-owncam-v4l2loopback.rules
# 1. satir: kontrol cihazi `video` grubuna acik (gecici cihazi ekleyip silmek icin).
# 2. satir: gecici cihaza /dev/v4l/by-path altinda baglanti - Firefox/Zen kamera
#    listesini yalnizca o klasor degisince yeniliyor (bkz. desktop/src/duyuru.rs).
UDEV_SATIR='SUBSYSTEM=="misc", KERNEL=="v4l2loopback", GROUP="video", MODE="0660"
SUBSYSTEM=="video4linux", ATTR{name}=="OwnCam-duyuru", SYMLINK+="v4l/by-path/owncam-duyuru"'
MODPROBE_SATIR='options v4l2loopback devices=2 video_nr=10,11 card_label="OBS Virtual Camera,OwnCam" exclusive_caps=1,1'

mesaj() { printf '\033[1;32m==>\033[0m %s\n' "$*"; }
uyari() { printf '\033[1;33mUYARI:\033[0m %s\n' "$*" >&2; }
hata()  { printf '\033[1;31mHATA:\033[0m %s\n' "$*" >&2; exit 1; }

case "$(uname -m)" in
    x86_64) ;;
    *) hata "yalnizca x86-64 Linux icin hazir ikili var (bu makine: $(uname -m)). Kaynaktan derle: KURULUM.md bolum 7." ;;
esac

# ---------------------------------------------------------------------------
# 1) Paketler
# ---------------------------------------------------------------------------

SUDO=""
if [ "${OWNCAM_SISTEM:-1}" != "0" ]; then
    if [ "$(id -u)" -eq 0 ]; then
        SUDO=""
    elif command -v sudo >/dev/null 2>&1; then
        SUDO="sudo"
    else
        uyari "sudo yok; paket ve sanal kamera adimlari atlaniyor (OWNCAM_SISTEM=0 gibi)."
        OWNCAM_SISTEM=0
    fi
fi

paketleri_kur() {
    if command -v pacman >/dev/null 2>&1; then
        # dkms icin calisan cekirdegin basliklari: cekirdek paketinin adi + -headers
        local cekirdek basliklar=""
        cekirdek="$(pacman -Qqo "/usr/lib/modules/$(uname -r)/vmlinuz" 2>/dev/null || true)"
        [ -n "$cekirdek" ] && basliklar="${cekirdek}-headers"
        mesaj "Paketler (pacman): ffmpeg v4l-utils curl v4l2loopback-dkms $basliklar"
        # shellcheck disable=SC2086
        $SUDO pacman -S --needed --noconfirm ffmpeg v4l-utils curl v4l2loopback-dkms $basliklar
    elif command -v apt-get >/dev/null 2>&1; then
        mesaj "Paketler (apt): ffmpeg v4l-utils curl v4l2loopback-dkms linux-headers-$(uname -r)"
        $SUDO apt-get update -qq
        $SUDO apt-get install -y ffmpeg v4l-utils curl v4l2loopback-dkms "linux-headers-$(uname -r)"
    elif command -v dnf >/dev/null 2>&1; then
        mesaj "Paketler (dnf): ffmpeg v4l-utils curl v4l2loopback (RPM Fusion)"
        $SUDO dnf install -y ffmpeg v4l-utils curl || $SUDO dnf install -y ffmpeg-free v4l-utils curl
        if ! $SUDO dnf install -y v4l2loopback akmod-v4l2loopback; then
            uyari "v4l2loopback kurulamadi. Fedora'da RPM Fusion (free) deposu gerekiyor:"
            uyari "  sudo dnf install https://mirrors.rpmfusion.org/free/fedora/rpmfusion-free-release-\$(rpm -E %fedora).noarch.rpm"
            uyari "sonra: sudo dnf install v4l2loopback akmod-v4l2loopback"
        fi
    elif command -v zypper >/dev/null 2>&1; then
        mesaj "Paketler (zypper): ffmpeg v4l-utils curl v4l2loopback-kmp-default"
        $SUDO zypper --non-interactive install ffmpeg v4l-utils curl v4l2loopback-kmp-default
    else
        uyari "Paket yoneticisi taninmadi. Elle kur: ffmpeg, v4l-utils, curl, v4l2loopback (dkms)."
    fi
}

# ---------------------------------------------------------------------------
# 2) Sanal kamera cihazi
# ---------------------------------------------------------------------------

cihazi_ayarla() {
    if ! modinfo v4l2loopback >/dev/null 2>&1; then
        uyari "v4l2loopback modulu bulunamadi; sanal kamera olusmayacak."
        uyari "Modulu kurup bu betigi yeniden calistir (KURULUM.md bolum 2)."
        return 0
    fi

    if grep -qs 'card_label="OBS Virtual Camera,OwnCam"' "$MODPROBE_CONF"; then
        mesaj "Sanal kamera tanimi zaten var: $MODPROBE_CONF"
    else
        mesaj "Sanal kamera tanimi yaziliyor: $MODPROBE_CONF"
        [ -f "$MODPROBE_CONF" ] && $SUDO cp -a "$MODPROBE_CONF" "$MODPROBE_CONF.oncesi.$(date +%Y%m%d%H%M%S)"
        printf '%s\n' "$MODPROBE_SATIR" | $SUDO tee "$MODPROBE_CONF" >/dev/null
    fi
    printf 'v4l2loopback\n' | $SUDO tee "$MODLOAD_CONF" >/dev/null

    # Tarayicilar OwnCam'i yeniden baslatmadan gorsun: uygulama yayina
    # baslayinca v4l2loopback'in kontrol cihaziyla gecici bir cihaz ekleyip
    # siliyor, tarayicilar kamera listesini ancak boyle yeniliyor. Kontrol
    # cihazi varsayilan olarak yalnizca root'un; `video` grubuna aciyoruz.
    if ! grep -qs 'OwnCam-duyuru' "$UDEV_KURAL"; then
        mesaj "udev kurali yaziliyor: $UDEV_KURAL"
        printf '%s\n' "$UDEV_SATIR" | $SUDO tee "$UDEV_KURAL" >/dev/null
        $SUDO udevadm control --reload 2>/dev/null || true
    fi
    if [ -e /dev/v4l2loopback ]; then
        $SUDO chgrp video /dev/v4l2loopback && $SUDO chmod 0660 /dev/v4l2loopback
    fi

    if [ -e /dev/video11 ]; then
        mesaj "Sanal kamera hazir: /dev/video11"
        return 0
    fi
    if lsmod | grep -q '^v4l2loopback'; then
        # Modul baska secenekle yuklu; cihazlar bostaysa yeniden yukle.
        if fuser /dev/video10 /dev/video11 >/dev/null 2>&1; then
            uyari "v4l2loopback baska ayarla yuklu ve cihazlar kullanimda."
            uyari "OBS/alicilari kapatip 'sudo modprobe -r v4l2loopback && sudo modprobe v4l2loopback' calistir ya da yeniden baslat."
            return 0
        fi
        $SUDO modprobe -r v4l2loopback || true
    fi
    mesaj "Modul yukleniyor"
    if $SUDO modprobe v4l2loopback && [ -e /dev/video11 ]; then
        mesaj "Sanal kamera hazir: /dev/video11"
    else
        uyari "Modul yuklenemedi ya da /dev/video11 olusmadi. dkms derlemesi bitmemis olabilir; yeniden baslatip dene."
    fi
}

if [ "${OWNCAM_SISTEM:-1}" != "0" ]; then
    paketleri_kur
    cihazi_ayarla
else
    mesaj "Sistem adimlari atlandi (OWNCAM_SISTEM=0)."
fi

for arac in ffmpeg curl; do
    command -v "$arac" >/dev/null 2>&1 || uyari "'$arac' bulunamadi; uygulama onsuz calismaz."
done

# ---------------------------------------------------------------------------
# 3) Arsiv: yanimizda mi, elde mi, GitHub'dan mi
# ---------------------------------------------------------------------------

gecici="$(mktemp -d)"
trap 'rm -rf "$gecici"' EXIT

kaynak=""
betik_dizin=""
if [ -n "${BASH_SOURCE[0]:-}" ] && [ -f "${BASH_SOURCE[0]}" ]; then
    betik_dizin="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
fi

if [ -n "${OWNCAM_ARSIV:-}" ]; then
    mesaj "Arsiv: $OWNCAM_ARSIV"
    tar xzf "$OWNCAM_ARSIV" -C "$gecici"
    kaynak="$(find "$gecici" -maxdepth 1 -mindepth 1 -type d | head -1)"
elif [ -n "$betik_dizin" ] && [ -x "$betik_dizin/owncam" ] && [ -f "$betik_dizin/kur-masaustu.sh" ]; then
    # Acilmis surum arsivinin icindeyiz.
    kaynak="$betik_dizin"
    mesaj "Arsivin icinden kuruluyor: $kaynak"
elif [ -n "$betik_dizin" ] && [ -x "$betik_dizin/../desktop/target/release/owncam" ]; then
    # Depo icindeyiz ve masaustu derlenmis.
    kaynak="$betik_dizin"
    mesaj "Depodan kuruluyor (desktop/target/release/owncam)"
else
    surum="${OWNCAM_SURUM:-}"
    if [ -z "$surum" ]; then
        mesaj "Son surum sorgulaniyor"
        surum="$(curl -fsSL "https://api.github.com/repos/$DEPO/releases/latest" \
            | sed -n 's/.*"tag_name": *"\([^"]*\)".*/\1/p' | head -1)"
        [ -n "$surum" ] || hata "surum bilgisi alinamadi (ag var mi?). OWNCAM_SURUM=v0.2.0 ile dene."
    fi
    ad="owncam-${surum#v}-linux-x86_64.tar.gz"
    taban="https://github.com/$DEPO/releases/download/$surum"
    mesaj "Indiriliyor: $surum / $ad"
    curl -fL --progress-bar -o "$gecici/$ad" "$taban/$ad"
    curl -fsSL -o "$gecici/SHA256SUMS" "$taban/SHA256SUMS"
    mesaj "Ozet dogrulaniyor"
    (cd "$gecici" && sha256sum --check --ignore-missing --quiet SHA256SUMS) \
        || hata "arsivin ozeti tutmuyor; indirme bozuk ya da degistirilmis."
    tar xzf "$gecici/$ad" -C "$gecici"
    kaynak="$(find "$gecici" -maxdepth 1 -mindepth 1 -type d | head -1)"
fi

[ -n "$kaynak" ] && [ -f "$kaynak/kur-masaustu.sh" ] || hata "arsiv icinde kur-masaustu.sh yok: $kaynak"

# ---------------------------------------------------------------------------
# 4) ~/.local altina kur (sudo yok)
# ---------------------------------------------------------------------------

mesaj "Masaustu uygulamasi kuruluyor (~/.local)"
bash "$kaynak/kur-masaustu.sh"
if [ -f "$kaynak/install.sh" ]; then
    mesaj "Yardimci betikler kuruluyor (owncam-status.sh, owncam-calibrate.sh, ...)"
    bash "$kaynak/install.sh" >/dev/null
fi

cat <<EOF

$(printf '\033[1;32mKurulum bitti.\033[0m')

PC tarafi hazir:
  - Uygulama menusunde "OwnCam" (ya da terminalde: ~/.local/bin/owncam)
  - Sanal kamera: /dev/video11 -> Zoom/Meet/OBS'ta "OwnCam"
  - Arka plan silme icin uygulamada: Arka plan > Ag > "RVM'yi indir"

Telefon tarafi (bir kez):
  1. https://github.com/$DEPO/releases sayfasindan owncam-<surum>.apk indir
  2. Kur: telefona kopyalayip ac (bilinmeyen kaynak iznini ver)
     ya da kabloyla:  adb install -r owncam-<surum>.apk
  3. Uygulamayi ac, kamera ve bildirim izinlerini ver; yayin kendiliginden baslar.

Telefon ve PC ayni WiFi'da olsun. Sorun cikarsa: KURULUM.md bolum 6.
EOF
