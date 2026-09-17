# Yapilacaklar

Durum: 2026-08-07. Her madde depoda dogrulandi; tahmin olanlar oyle
isaretlendi. Sira onem sirasi, kolaylik sirasi degil.

---

## 1. Once bu: surum kontrolu yok

**Depo bir git deposu degil.** `git rev-parse` "bir git deposu degil" doniyor.
Su an 4330 satir Rust, ~2500 satir Kotlin, 10 bash betigi ve 462 KB model
tek kopya hâlinde diskte duruyor. Yanlislikla silinen bir dosyanin geri donusu
yok, "dun calisiyordu" sorusunun cevabi yok.

```bash
cd /mnt/veri/yazilim/OwnCam
git init && git add -A && git commit -m "OwnCam: ilk kayit"
```

Once kok dizine `.gitignore` gerekiyor (bkz. madde 4) — yoksa `desktop/target`
ve APK ciktilari da girer.

Bu maddeyi digerlerinin onune koymamin sebebi: asagidaki her degisiklik
geri alinabilir olmali.

---

## 2. Bilinen kusurlar

### 2.1 Yatay ayna — EKLENDI (ayar); "arıza" tespiti muhtemelen hataliydi

**Onemli duzeltme:** bu maddenin dayandigi "on kamerada tisorttteki yazi ters
okunuyor" gozlemi bana ait ve buyuk olasilikla **yanlis okumaydi** — ayni
turden bir hata bu oturumda tekrar edildi (sandalye kafaligi tisort sanildi).
Camera2 on kamerada gercek sahneyi veriyor; ortada duzeltilecek bir arıza
olmayabilir.

Ayar yine de yerinde: aynali/aynasiz tercihi kullanima gore degisiyor.

`StreamConfig.mirror` eklendi; telefon tarafinda, `FrameRenderer.buildMatrix`
icinde tek isaret degisikligiyle uygulaniyor, kare basina ek maliyet yok.
Masaustunde "Aynala" kutusu, uctan uca `/config?mirror=1`.

Emulatorde olculdu: aynali kare, aynasiz karenin yatay yansimasiyla 8,98
ortalama farkla ortusuyor (sahnenin kendi hareket gurultusu ~5,7), dogrudan
karsilastirmada ise 28,60. Yani ayna gercekten cikti uzayinda uygulaniyor.

**Varsayilan kapali.** Kural basit: karsi tarafin seni gercekte oldugu gibi
gormesi icin **kapali**, kendini aynadaki gibi gormek icin **acik**. Sag elini
kaldirdiginda goruntude sagda cikiyorsa ayna aciktir.

Bir tuzak vardi, dusuldu: donus 0 ve onizleme kapaliyken GL katmani tamamen
atlaniyordu (kamera dogrudan kodlayiciya). Ayna da GL'de uygulandigi icin o
kisayol artik `!config.mirror` de ariyor.

### 2.2 Boru hatti kilitlenmesi — EMULATORDE GECTI, gercek cihazda bekliyor

Suphe: SurfaceView yok edildikten sonra onizleme EGL yuzeyinin vsync'e
kilitlenip `eglSwapBuffers`'ta sonsuz beklemesi. `EglCore.setSwapInterval(0)`
bunun icin eklenmisti ama dogrulanmamisti.

Emulatorde (Pixel 10 Pro XL) sinandi — uc asama da 30 fps'te kilitli ilerledi:

| Durum | Sonuc |
|---|---|
| On planda | 30 fps |
| HOME ile arka planda | 30 fps |
| Ekran kapali | 30 fps |
| Ekran acilip on plana donunce | 30 fps, toparliyor |

12 dakikalik surekli kosuda 0 dusen kare, OwnCam'e ait tek bir EGL hatasi yok.

**Sonra gercek telefonda (Huawei CLT-L09, Android 10) tekrarlandi ve gecti:**

| Durum | Kare hizi |
|---|---|
| On planda (`mCurrentFocus` = OwnCam) | 29,3 fps |
| Arka planda (odak launcher'a gecti) | 28,3 fps |
| Ekran kapali (`mWakefulness=Asleep`) | 28,1 fps |

Uc asama da kilitli ilerledi, dusen kare 0. Gecislerin gercekten oldugu
`dumpsys window` / `dumpsys power` ile **dogrulandi** - ilk denemede adb
baglantisi sessizce dusmus ve tuslar telefona hic gitmemisti, sayaclarin
ilerlemesi de o yuzden yaniltici olmustu.

Madde kapandi. `EglCore.setSwapInterval(0)` calisiyor.

### 2.3 Uzun sureli dayaniklilik — OLCULDU, sorun yok

Gercek telefonda (Huawei CLT-L09) 30 dakika kesintisiz olculdu. Kosullar
gercek kullanima yakin secildi: **ekran kapali, uygulama arka planda**, ve
akisi gercekten ceken bir istemci bagli (ilk denemede tuketici yoktu, TCP yolu
hic yuklenmiyordu - o olcum atildi).

| Olcu | Deger |
|---|---|
| Sure | 30 dakika |
| Toplam kare | 48 812 uretildi, 48 811 gonderildi |
| Dusen kare | **0** |
| fps | ort 28,00 (min 27,52, max 28,50) |
| Ilk 5 dk / son 5 dk | 28,03 / 28,15 fps |
| Degisim | **+%0,42** (yani yok) |
| Pil sicakligi | 37 -> 39 C |

**Termal kisma yok.** Sicaklik 2 derece artti ve kare hizina hic yansimadi;
son bes dakika ilk bes dakikadan bir tik daha iyi, aradaki fark olcum
gurultusu.

Not: sabit hiz 30 degil **28 fps**. Bu bir bozulma degil, cihazin surekli
rejimi - onceki butun olcumlerde de 28-29 arasindaydi.

---

## 3. Arka plan silme: bilinen sinirlar

### 3.1 Modelin kapsami dar

Ag "selfie" cercevesi (bas + omuzlar) icin egitilmis. Yuzun kareyi doldurdugu
asiri yakin cekimde maskeyi neredeyse bos uretiyor — bu oturumda gercek bir
karede goruldu. **Hata degil, kapsam.**

Secenekler, ucu de denenmedi:

- Kullaniciya "kisi bulunamadi" uyarisi goster (maskenin ortalamasi esigin
  altindaysa). Ucuz, durustce bilgilendirir.
- 144x256'lik yatay model surumunu yatay karelerde kullan. Model dosyasi
  ayni aileden, plan altyapisi zaten degisken girdi olcusunu kaldiriyor.
- Daha buyuk bir model (or. RVM). **Olculdu.** `tract` ile ayni kare uzerinde
  kosturuldu: alfa tam cozunurlukte cikiyor ve saç tellerini cozuyor, bizim
  256'lik maskemiz ise basamakli. Kapsam ikisinde de ayni (0,120), yani kisiyi
  bulma yetenegi farkli degil - fark **kenar detayinda**.

  Yapilmadi, sebebi: model 0,46 MB'tan 7,5 MB'a (fp16) ya da 15 MB'a (fp32)
  ciyor ve calisma zamanina ConvGRU + yinelemeli durum + Concat/Split/Tanh
  cekirdekleri gerekiyor. Kullanicinin bastaki sarti hafif ikiliydi. Ustelik
  ag cozunurlugunu 512'ye cikarmak (bkz. 3.7) kenarin buyuk kismini bedava
  kapatiyor.

  Karari degistirecek sey: kenar kalitesinin gercek kullanimda yetmedigi
  gorulurse, ya da ikili boyutu sarti gevserse.

### 3.2 Zamansal kararlilik — EKLENDI (2026-09-17; sabit kare olcumu yaniltmisti)

Ilk olcum sabit kareye gurultu bindiriyordu
(`cargo test --release maske_titremesi -- --ignored --nocapture`):

| Gurultu | Ardisik maske farki (ort) | 0,5 esigini atlayan piksel |
|---|---|---|
| ±1/255 | 0,00031 | %0,017 |
| ±3/255 | 0,00079 | %0,055 |

Sonuc "titreme yok, yumusatma gereksiz"di. "Alt sinir" notu dogruydu ama
yeterince ciddiye alinmadi: yedi gercek portrede piksel alti kayma (±1,5 px)
ve ±2/255 gurultuyle olculunce (`kararlilik_olcumu`) esik atlayan piksel
kare basina **%0,25-0,70** cikti - sabit karenin 5-8 kati. Bu, yuzun kenarinda
siyah lekelerin yanip sonmesi demek ve kullanicinin sikayetiyle ortusuyor.

Eklenen sey MediaPipe'in kendi `SegmentationSmoothingCalculator` formulu
(`effects.wgsl` `mask_stabilize`): yeni maske emin oldugu yerde oldugu gibi
gecer, kararsiz oldugu yerde (0,5 civari) onceki maskeye 0,7 agirlikla
yaslanir. Gecikme endisesi bosa cikti: emin pikseller aninda guncellendigi
icin hareket gecikmiyor, yalnizca kararsizlik sakinliyor. Onceki maske
arenanin sonunda (`Plan::history_off`), her yeni baglantida sifirlaniyor.
RVM'de kapali - gizli durumu zaten ayni isi yapiyor.

Yaninda agin girdisi iki dogrusal ornekleme yerine alan ortalamasiyla
kuculuyor (bkz. 3.6). Tipik karede esik atlayan piksel %0,307 -> **%0,072**;
yedi karenin hepsinde 3,5-4,5 kat dusus. Kalici deliklere (kotu isikta agin
emin olamadigi yanak) care degil - o modelin siniri, cevabi RVM.

### 3.3 Efektin islemci bedeli — YUV420 ile %37 dustu

Bedelin segmentasyondan gelmedigi olculmustu (GPU tarafi 1,35 ms); kaynak
ikinci ffmpeg'in RGBA->YUV donusumu ve tam cozunurluklu kareleri borulardan
gecirmekti.

Kompozit artik dogrudan YUV420 uretiyor: geri okunan bayt piksel basina
4'ten 1,5'e iniyor (2,67 kat az) ve ikinci ffmpeg donusum yerine kareyi
oldugu gibi geciriyor.

A/B olcum (emulator kaynagi, 720x1280 @ 30 fps, arka plan bulanik):

| Cikis bicimi | Toplam islemci (owncam + butun ffmpeg) |
|---|---|
| RGBA (onceki) | %15,5 |
| YUV420 (yeni) | **%9,7** |

Renk uzayinda gidip gelmenin hatasi ortalama 0,90/255 — pratikte kayipsiz.

Kalan secenek (yapilmadi): uygulama `/dev/video11`'e dogrudan yazsin
(`VIDIOC_S_FMT` + `write`), ikinci ffmpeg tamamen kalksin. Artik kazanc
daha kucuk ve `unsafe` ioctl gerektiriyor; gerekce zayifladi.

### 3.7 Ag cozunurlugu — AYAR OLDU (varsayilan degismedi)

Maske kenarindaki basamaklarin kaynagi 256x256'lik maskenin tam cozunurluge
5 kat buyutulmesi. Model **tamamen evrisimli** (butun `Resize`'lar tam iki
kat, kuresel ortalama her olcude calisiyor), o yuzden plan hedef boyutlari
girdiye gore olceklenecek sekilde degistirildi ve ag baska cozunurluklerde de
kosabilir hale geldi.

Olcum, gercek 720p telefon karesi:

| Olcu | Kare basina | Kararsiz piksel | Kenar |
|---|---|---|---|
| 256 (varsayilan) | 1,4-1,8 ms | %1,76 | kaba, basamakli |
| 384 | 2,1 ms | %1,66 | gozle daha ince |
| 512 | 2,7 ms | %2,14 | sac telleri secilir |

**Ama bedava degil.** Ikinci sahnede (256px icerikten buyutulmus demirbas)
yuksek cozunurluk cok daha kotu: kararsizlik %1,62 -> %7,04 -> %18,03. Ag
egitildigi olcegin disinda, ustelik detayi olmayan bir kaynakta sasiriyor.

Bu yuzden **varsayilan 256'da birakildi** ve olcu `OWNCAM_SEG_BOYUT` ile
acilabilir hale getirildi (32'nin kati, 128-1024). Detayli gercek bir kaynakta
384 net kazanc; dusuk detayli kaynakta zarar.

Not: referans demirbas 256'da uretildi, dolayisiyla dogruluk guvencesi yalnizca
o olcude var. `Segmenter::with_size` sayesinde test ortam degiskeninden
etkilenmiyor.

### 3.6 Girdi hazirlama — OLCULDU, mevcut davranis dogru

Kare 16:9, agin girdisi 1:1; su an kare **eziliyor** ve en-boy orani 1,78 kat
bozuluyor. Bunun modele zarar verdigi dusunuldu ve uc secenek olculdu.

Olcut **kararsizlik**: maskenin 0,2-0,8 arasinda kalan piksel orani. Iyi maske
iki kutupludur; ortada kalan piksel agin emin olamadigi yerdir, yani kucuk
deger daha iyi.

| Yontem | Gercek telefon karesi | Portre demirbasi |
|---|---|---|
| **ezme (mevcut)** | **%1,76** | **%1,62** |
| ortadan kirpma | %1,88 | %5,63 |
| orani koruyup kutulama | %8,74 | %11,32 |

Ezme her iki sahnede de en iyisi; kutulama belirgin sekilde en kotusu (gri
bantlar agi sasirtiyor). Model ezilmis girdiyle egitilmis - MediaPipe'in kendi
boru hatti da oyle yapiyor.

**Degistirilmedi.** Bu, yapilmamasi gereken bir "iyilestirme"ydi; olcmeden
yapilsa kaliteyi dusurecekti.

`cargo test --release girdi_hazirlama -- --ignored --nocapture`

**Ek (2026-09-17): kucultme filtresi degisti, ezme kaldi.** 1280x720'yi 256'ya
indirirken her ag pikseline 5x2,8 kaynak piksel dusuyor; iki dogrusal
ornekleme bunlarin dordune bakiyordu, yani algilayici ve H.264 gurultusu
girdiye oldugu gibi geciyordu. Artik kesirli agirlikli **alan ortalamasi**
(`effects.wgsl` `area_sample`). Tek basina titremeyi %15 civari dusuruyor;
buyutmede ve 256x256 girdide iki dogrusal yola dusuyor, o yuzden referans
demirbas testi etkilenmiyor. Ince deseni gercekten ortaladigi
`alan_ortalamasi_ince_deseni_ortalar` ile sabit.

### 3.8 Kenar bandinin yeri — DEGISTI (2026-09-17)

Keskinlik 0,70 sacin icine sizmayi azaltmisti ama "siyah yuzume kapliyor"
sikayeti surdu. Sebep bandin **yeri**: `smoothstep` 0,5'in cevresinde
(0,336-0,664) durdugu surece agin %50-66 emin oldugu her piksel kismen arka
plan rengine boyaniyor - ve kotu isikta o pikseller yuzun kendisi.

Hizli agda band artik 0,5'in **altinda** (`edge_band`: `(0,5 - genislik, 0,5)`).
Agin "kisi" dedigi piksel her keskinlikte tamamen kisi; gecis yalnizca
disari, eski arka plana dogru. Keskinlik yalnizca bandin genisligini
belirliyor. Yedi gercek portrede (`kararlilik_olcumu`, siluet alanina gore):

| | kisi icinde kararan | disarida sizan halka |
|---|---|---|
| eski band (0,336-0,664) | %0,27 - %2,10 | %0,30 - %2,52 |
| yeni band (0,322-0,500) | **%0,00** | %0,39 - %3,21 |

Halka 0,1-0,7 puan buyudu; siyah arka planda gozle secilmiyor (kompozitler
karsilastirildi: eski bandda sacin ustunde koyu bir cerceve var, yenisinde
sac telleri duruyor). RVM'de band simetrik kaldi, orada alfa gercek.

`olasilik_maskesinde_yari_ustu_tamamen_kisi` bunu sabitliyor: agi kosturmadan
arenaya 0..1 giden bir maske yazip kompozitin 0,5 ustunu hic karartmadigini
dogruluyor.

### 3.5 Kilavuzlu maske buyutme — DENENDI, geri alindi

256x256'lik maske tam cozunurluge iki dogrusal buyutuluyor ve kenar yumusak
kaliyor. Denenen cozum: ortak-ikili (joint bilateral) buyutme - her maske
komsusunun agirligini, o komsunun bulundugu yerdeki renkle bu pikselin rengi
arasindaki farka gore azaltmak. Maskenin goruntunun kendi kenarina yapismasi
bekleniyordu.

Olculdu (gecis bandi = ne arka plana ne kaynaga benzeyen piksel orani):

| Sahne | Kapali | Kilavuzlu |
|---|---|---|
| Dusuk kontrast (soluk oda) | %1,05 | %0,97 |
| Yuksek kontrast (portre) | %0,93 | %0,90 |

Kenar keskinliginde kazanc %0,6 - %2,6. Maliyet ucuzdu (+0,04 ms) ama kazanc
gozle secilemiyor.

**Neden bu kadar kucuk:** kenardaki yumuszaklik buyutmeden degil, **modelin
kendi maskesinden** geliyor. Ag zaten yumusak kenarli bir olasilik haritasi
uretiyor; ornekleme ne kadar akillansa da maskenin hic tasimadigi detayi geri
getiremiyor. Kenar sertligi kaydiraci (smoothstep) ayni sorunu daha dogrudan
ele aliyor.

Geri alindi. Kenari gercekten iyilestirmenin yolu daha yuksek cozunurluklu
ya da daha iyi bir model (bkz. 3.1), ornekleme numarasi degil.

### 3.4 `reduce_mean` cekirdegi — PARALELLESTIRILDI

Kanal basina tek is parcacigi vardi ve H*W uzerinde seri topluyordu; 16-128
parcacikla GPU neredeyse bos duruyordu. Artik is grubu basina bir kanal:
64 parcacik serpistirilmis okuyup paylasilan bellekte agac indirgeme yapiyor.

Olcum: **1,99 -> 1,35 ms/kare** (%32). Maske referansla birebir kaldi.

---

## 4. Temizlik

- **Kok `.gitignore` yok.** En az: `desktop/target/`, `linux/__pycache__/`,
  `android/build/`, `android/.gradle/`, `android/local.properties`.
  (`desktop/` ve `android/` kendi `.gitignore`larina sahip, kok dizin degil.)
- ~~`linux/__pycache__/...pyc`~~ — silindi.
- ~~`linux/owncam-desktop.py`~~ — silindi. Yerini Rust uygulamasi aldi;
  `install.sh` de artik onu kurmuyor.
- `.directory` (KDE klasor ayari) da depoya ait degil.

---

## 5. Plandaki kullanilabilirlik maddeleri (plan bolum 8)

Kodda dogrulanan durum:

| Madde | Durum |
|---|---|
| Ayar ekrani (cozunurluk, bit hizi, on/arka kamera) | **bitti** — masaustu uygulamasinda |
| Otomatik pozlama kilidi | **bitti** — `exposureLocked` |
| Odak kilidi | **bitti**, cihazda kismen dogrulandi (asagida) |
| Uyarlanabilir bit hizi | **bitti**, cihazda dogrulandi (asagida) |
| Tepsi simgesi | yapilmadi (asagida) |
| Paketleme (AUR PKGBUILD) | yapilmadi (asagida) |

**Uyarlanabilir bit hizi** nasil calisiyor: gonderim kuyrugu iki kare tutup
dolunca en eskisini atiyor, yani dusen kare sayaci artiyorsa kodlayici agin
tasidigindan fazlasini uretiyor demektir. Tikanmanin tanimi bu; ayrica RTT ya
da pencere olcmeye gerek yok. Inis hizli (x0,75, hemen), cikis yavas (x1,15,
5 sakin turdan sonra), taban 800 kbit. Varsayilan **acik**: saglikli agda hic
devreye girmiyor.

Cihazda olculdu: yavas okuyan bir istemciyle ag kasitli tikandi ve denetim
dongusu beklendigi gibi davrandi.

| Asama | Dusen kare | Bit hizi |
|---|---|---|
| Tikanma | 74 -> 86 | 8,0 -> 6,0 -> **4,5** Mbit |
| Sakinlesme | 86 sabit | 5,17 -> 5,95 -> 6,84 -> 7,87 |
| Toparlanma | 86 | **8,0** Mbit (hedefte tavanladi) |

**Ama testin sinirini yazmak gerek:** tuketici kasitli olarak 16 KB/s
okuyordu, oysa 8 Mbit yayin ~1 MB/s istiyor. Hicbir bit hizi indirimi boyle
bir dar bogazi kurtaramazdi; nitekim telefon sonunda istemciyi dusurdu ve
tikanma o yuzden bitti. Yani bu olcum **denetim dongusunun dogru calistigini**
gosteriyor (algiliyor, geri cekiliyor, toparliyor) - "zayif ama kullanilabilir
bir baglantiyi kurtariyor mu" sorusunu ise yanitlamiyor. Onu ancak gercek bir
zayif WiFi gosterir.

**Odak kilidi** icin durum ucu `focusLocked: true` donuyor ve akis saglikli
kaliyor. Lensin gercekten yerinde durup durmadigini dogrulayamadim: EMUI
uygulama gunluklerini logcat'e vermiyor ve bu fiziksel bir davranis. Kameranin
onune farkli mesafede bir sey koyup goruntunun yeniden odaklanmadigina bakmak
gerekiyor - elle bir bakislik is.

**Tepsi simgesi yapilmadi.** Egui'nin tepsi destegi yok; `tray-icon` ya da
`ksni` eklemek gerekiyor ve ikisi de bagimlilik agacini buyutuyor. Kazanci
konfor, bedeli "hafif ikili" sartindan taviz — gerekce zayif.

**AUR paketi yapilmadi.** Once bir surum etiketi ve yayin arsivi gerekiyor;
ayrica AUR'a yuklemek senin hesabinla yapilacak bir is. Depo yeni public oldu,
dogal sirasi bundan sonra.

---

## 6. Bilerek yapilmayacaklar

Bunlar unutuldugu icin degil, **karar verildigi icin** listede yok. Yeniden
onermeden once gerekcenin degistigini goster.

- **Faz 1 (kendi Rust alicimiz).** Faz 0 olcumleri nihai hedeflerin hepsini
  gecti: 29,6 fps, 3 ms jitter, 0 bosluk. Rust alicisi olculebilir hicbir
  metrigi iyilestirmez. Bkz. README "Neden burada duruyoruz".
- **Faz 2 (UDP/RTP, WebRTC).** Tetikleyici yok: 0 bosluk, 3 ms jitter.
- **Windows destegi.** Kullanici kapsam disi birakti — ne capraz derleme ne
  DirectShow sanal kamerasi.
- **`SENSOR_ORIENTATION`'dan donus turetmek.** Bu cihazda o deger yaniltici;
  uc ayri turetme denemesi bu yuzden basarisiz oldu. Aci **olculur**, bkz.
  `owncam-calibrate.sh`.
- **Hazir cikarim kutuphanesi (tract/ort) ile segmentasyon.** Olculdu:
  islemcide 32 ms (30 fps butcesi 33 ms) ve ikiliye +35 MB.
- **RVM agirliklarini depoya ya da ikiliye koymak.** RVM GPL-3.0, OwnCam
  MIT; agirligi dagitmak lisanslari karistirir. "Baskasinda da ayni sorun
  olmasin" istegi (2026-09-17) baska turlu karsilandi: uygulamadaki
  "RVM'yi indir" tusu dosyayi RVM'nin kendi surum sayfasindan kullanicinin
  `~/.local/share/owncam` dizinine indirip SHA-256 ile dogruluyor ve orada
  durdugu surece acilista kendiliginden seciyor (`desktop/src/model_indir.rs`).

---

## Geriye ne kaldi

Yukaridaki maddelerin cogu kapandi. Acik kalanlar ve **neden** acik kaldiklari:

| Madde | Durum |
|---|---|
| 2.1 ayna | ayar hazir; varsayilan kapali, yonu kullanima gore sen sec |
| 2.2 kilitlenme | **gercek telefonda dogrulandi**, kapandi |
| 2.3 dayaniklilik | **olculdu**: 30 dk, 0 dusen kare, termal kisma yok |
| 3.1 model kapsami | uyari eklendi; RVM secenek olarak eklendi (asagida) |
| 3.2 titreme | **eklendi**: gercek dizide 5-8 kat fazlaydi, sakinlestirme + alan ortalamasi 4 kat dusurdu |
| 3.3 islemci bedeli | YUV420 ile %15,5 -> %9,7 |
| 3.4 reduce_mean | paralellestirildi, 1,99 -> 1,35 ms |
| 3.8 kenar bandi | 0,5'in altina alindi: kisinin icinde kararan piksel %0 |
| 5. odak kilidi | bitti; lensin yerinde durdugu elle bakilmali |
| 5. uyarlanabilir bit hizi | bitti, cihazda dogrulandi |
| 5. tepsi simgesi, AUR paketi | bilerek yapilmadi |

Listedeki butun maddeler kapandi. Arka plan bulaniklastirma gercek donanimda
uctan uca calisir halde dogrulandi (telefon -> GPU -> `/dev/video11`), yuk
tek cekirdegin %12,4'u ve GPU %11.

Bir uyari, pahaliya mal oldugu icin buraya da: **uctan uca demek gercek
tuketiciyi calistirmak demek.** Durum ucunu `curl` ile dogrulamak yetmedi -
JSON'a kazara ikinci bir `bitrate` alani girdi, curl ve python bunu hos gordu,
`serde` reddetti ve uygulama tamamen sessiz kaldi. Simdi hem alici yasam
dongusu stderr'e yaziliyor hem de Kotlin sablonunu okuyup cift anahtar arayan
bir test var.

### RVM — YAPILDI (2026-08-10)

Onceki karar "simdilik yapilmiyor"du ve gerekcesi tek bir sarta dayaniyordu:
ikilinin hafif kalmasi. Kullanici o sarti kaldirinca karar da degisti.

Yapilanlar:

- Plan kurucu ve cekirdekler tek bir modele degil, genel bir ONNX alt kumesine
  calisiyor: yayinli Add/Sub/Mul/Div, Tanh, HardSigmoid, Clip, AveragePool,
  kanal ekseninde ReduceMean, Concat/Split, veri uzerinde Slice, genisleme,
  yanliliksiz evrisim, keyfi olcekli Resize.
- Cok girdili/ciktili graf ve yinelemeli gizli durum.
- `fgr` ciktisi kompozitte kullaniliyor (maskeleme degil, matting).
- Arayuzde ag secimi; agirliklar depoda degil (GPL-3.0 / MIT).

Olculenler (RTX 5080, 1280x720): cikarim 8,2 ms, tam kompozit 13,7 ms, canli
29,5 fps / %5 islemci, arena 299 MB. tract'e karsi en buyuk fark 0,0039,
ortalama 0,000093 — en buyuk fark referansin nicemleme tabani.

Kazanc durust olcusuyle: **kenar** belirgin (sac telleri, kulaklik kablosu
duruyor; hizli agda kesiliyor ve kenarda hale kaliyor). **Titreme** kazanci
olculu: 0,00045 -> 0,00025. RVM'yi hakli cikaran sey kenar, duraganlik degil.
