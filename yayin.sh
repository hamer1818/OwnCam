#!/usr/bin/env bash
# Surum arsivini ve APK'yi hazirlar; istenirse GitHub'a yayinlar.
#
#   ./yayin.sh 0.2.0                 # dist/ altina uretir, yayinlamaz
#   ./yayin.sh 0.2.0 --yayinla       # + git etiketi + gh release + push
#
# Ne uretir (dist/):
#   owncam-X-linux-x86_64.tar.gz   ikili + kurulum/yardimci betikler + belgeler
#   owncam-X.apk                   imzali yayin APK'si
#   SHA256SUMS                     ikisinin ozeti (kur.sh bunu dogruluyor)
#
# Yayin APK'si icin imza anahtari ortamdan geliyor (depoda yok):
#   OWNCAM_KEYSTORE=~/.owncam/release.keystore OWNCAM_KEYSTORE_PAROLA=...
# Anahtar verilmezse betik durur: imzasiz ya da yanlis anahtarla imzali bir
# APK yayinlamak, sonraki surumlerin telefona yuklenmesini kalici bozar.
# Sertifika ozeti asagida sabit; farkli bir anahtar reddedilir.
set -euo pipefail

SURUM="${1:-}"
[ -n "$SURUM" ] || { echo "kullanim: $0 <surum> [--yayinla]" >&2; exit 1; }
case "$SURUM" in v*) SURUM="${SURUM#v}" ;; esac
YAYINLA=0
[ "${2:-}" = "--yayinla" ] && YAYINLA=1

# Yayin anahtarinin sertifikasi (SHA-256). Yeni APK ancak bununla imzaliysa
# eskisinin ustune yuklenebilir.
SERTIFIKA_SHA256="b855d600c5614482a76bd252fb3a59a105866be46b42b5a2a9314217c6a94a0b"
JBR="${JAVA_HOME:-/opt/android-studio/jbr}"

KOK="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
cd "$KOK"

mesaj() { printf '\033[1;32m==>\033[0m %s\n' "$*"; }
hata()  { printf '\033[1;31mHATA:\033[0m %s\n' "$*" >&2; exit 1; }

# ---- surum numaralari tutarli mi -------------------------------------------
cargo_surum="$(sed -n 's/^version = "\(.*\)"/\1/p' desktop/Cargo.toml | head -1)"
apk_surum="$(sed -n 's/.*versionName = "\(.*\)".*/\1/p' android/app/build.gradle.kts | head -1)"
[ "$cargo_surum" = "$SURUM" ] || hata "desktop/Cargo.toml surumu $cargo_surum, istenen $SURUM"
[ "$apk_surum" = "$SURUM" ] || hata "android versionName $apk_surum, istenen $SURUM"

# ---- imza anahtari ---------------------------------------------------------
: "${OWNCAM_KEYSTORE:=$HOME/.owncam/release.keystore}"
[ -f "$OWNCAM_KEYSTORE" ] || hata "imza anahtari yok: $OWNCAM_KEYSTORE (OWNCAM_KEYSTORE ile ver)"
[ -n "${OWNCAM_KEYSTORE_PAROLA:-}" ] || hata "OWNCAM_KEYSTORE_PAROLA verilmedi"
export OWNCAM_KEYSTORE OWNCAM_KEYSTORE_PAROLA

# ---- masaustu --------------------------------------------------------------
mesaj "Masaustu derleniyor ve testler kosuyor"
(cd desktop && cargo build --release && cargo test --release --quiet)

# ---- APK -------------------------------------------------------------------
mesaj "Yayin APK'si derleniyor"
(cd android && JAVA_HOME="$JBR" ./gradlew --quiet assembleRelease)
apk="android/app/build/outputs/apk/release/app-release.apk"
[ -f "$apk" ] || hata "APK uretilmedi: $apk"

apksigner="$(ls -d "${ANDROID_SDK_ROOT:-$HOME/Android/Sdk}"/build-tools/*/apksigner 2>/dev/null | sort -V | tail -1)"
if [ -n "$apksigner" ]; then
    mesaj "APK imzasi dogrulaniyor"
    ozet="$("$apksigner" verify --print-certs "$apk" | sed -n 's/.*SHA-256 digest: *//p' | head -1)"
    [ "$ozet" = "$SERTIFIKA_SHA256" ] || hata "APK yanlis anahtarla imzali (sertifika $ozet)"
else
    echo "UYARI: apksigner bulunamadi, imza dogrulanmadi" >&2
fi

# ---- arsiv -----------------------------------------------------------------
ad="owncam-$SURUM-linux-x86_64"
rm -rf dist && mkdir -p "dist/$ad"
mesaj "Arsiv hazirlaniyor: dist/$ad"
install -m755 desktop/target/release/owncam "dist/$ad/owncam"
for f in linux/*.sh linux/owncam.desktop linux/owncam.svg linux/owncam.service; do
    install -m"$( [ "${f##*.}" = sh ] && echo 755 || echo 644 )" "$f" "dist/$ad/$(basename "$f")"
done
install -m644 KURULUM.md README.md "dist/$ad/"
[ -f LICENSE ] && install -m644 LICENSE "dist/$ad/"
(cd dist && tar czf "$ad.tar.gz" "$ad" && rm -rf "$ad")
install -m644 "$apk" "dist/owncam-$SURUM.apk"
(cd dist && sha256sum "$ad.tar.gz" "owncam-$SURUM.apk" > SHA256SUMS && cat SHA256SUMS)

# ---- yayin -----------------------------------------------------------------
if [ "$YAYINLA" -eq 1 ]; then
    notlar="dist/notlar-$SURUM.md"
    [ -f "yayin-notlari/$SURUM.md" ] && cp "yayin-notlari/$SURUM.md" "$notlar"
    [ -f "$notlar" ] || hata "yayin notu yok: yayin-notlari/$SURUM.md"
    [ -z "$(git status --porcelain)" ] || hata "calisma agaci temiz degil; once commit et"
    mesaj "Etiket ve yayin: v$SURUM"
    git tag -a "v$SURUM" -m "surum $SURUM"
    git push origin HEAD "v$SURUM"
    gh release create "v$SURUM" "dist/$ad.tar.gz" "dist/owncam-$SURUM.apk" dist/SHA256SUMS \
        --title "OwnCam $SURUM" --notes-file "$notlar"
    mesaj "Yayinlandi: https://github.com/hamer1818/OwnCam/releases/tag/v$SURUM"
else
    mesaj "dist/ hazir. Yayinlamak icin: $0 $SURUM --yayinla"
fi
