# İskele

Cinnamon (X11) masaüstü ortamı için **Rust + GTK4** ile geliştirilen, macOS'tan ilham alan hafif, bağımsız yüzen dock ve widget paketi.

> Standalone macOS-inspired floating X11 dock and non-AI widget suite for Cinnamon, built with Rust and GTK4.

## Kapsam (Tam Paket, AI Hariç)

- **Yüzen X11 Dock:** Alt / sol / sağ konum, balık-gözü magnification ve spring animasyonları, `_NET_WM_STRUT_PARTIAL` alan ayırma, `XShape` tıklama geçirgenliği, çoklu monitör (`XRandR`), Auto-Hide / Intelli-Hide, tam ekran algılama.
- **Pencere & Masaüstü Entegrasyonu:** EWMH pencere takibi, `XComposite`/`XDamage` canlı pencere önizlemeleri, `.desktop` tarama ve `WM_CLASS` eşleştirme, Jump List (sağ tık aksiyonları ve son kullanılan dosyalar), Çöp Kutusu, Klasör Yığınları, Uygulama Grupları, Cinnamon alt panel gizle/geri yükle watchdog'u.
- **Widget & Flyout Paketi (AI/LLM kota widget'ları hariç):**
  - Saat, tarih, takvim, gün ilerlemesi, kronometre, geri sayım, Pomodoro/odak
  - Hava durumu (Open-Meteo)
  - Sistem istatistikleri (CPU, RAM, sıcaklık, GPU), ağ hızı, depolama
  - Medya (`MPRIS2` + albüm kapağı + kompakt ses dalgası)
  - Ses & Hızlı Ayarlar (`PipeWire`/`PulseAudio`, `NetworkManager`, `BlueZ` + cihaz pili, `UPower` batarya, parlaklık, klavye düzeni, ekran görüntüsü, `StatusNotifierItem` sistem tepsisi)
- **Görünüm & Ayarlar:** 6 dahili tema, duvar kağıdı tabanlı cam / yarı saydam modlar, dinamik GTK4 CSS üreteci, özel tema ve ikon paketi desteği, GTK4 Ayarlar penceresi.

## Crate Haritası

| Crate | Rol |
| :--- | :--- |
| `iskele-core` | Ortak modeller, ayar şeması (`IskeleConfig`), trait sözleşmeleri |
| `iskele-physics` | Magnification eğrisi, spring fiziği, düzen ve intellihide matematiği |
| `iskele-desktop` | `.desktop` tarayıcı, `WM_CLASS` eşleştirici, ikon çözücü, Jump List, Trash, Klasör Yığınları |
| `iskele-widgets` | Tüm AI-dışı widget backend'leri (saat, hava, sysinfo, medya, D-Bus, ses, ekran görüntüsü) |
| `iskele-theme` | Dahili temalar, tasarım token'ları, GTK4 CSS üreteci, özel tema yükleyici |
| `iskele-settings-ui` | GTK4 Ayarlar penceresi |
| `iskele-x11` | EWMH pencere takibi, strut, `XShape`, `XRandR`, `XComposite`/`XDamage`, Cinnamon panel kontrolü |
| `iskele-ui` | GTK4 + `gdk4-x11` dock penceresi, cam yüzeyi, önizlemeler, flyout kabuğu |
| `iskele-app` | `iskele` ikili uygulaması, CLI bayrakları, crate birleştirme |

İş bölümü ve PR kuralları için [WORKSPLIT.md](WORKSPLIT.md) ve [AGENTS.md](AGENTS.md) dosyalarına bakın.

## Derleme ve Çalıştırma (Linux Mint 22 / Ubuntu 24.04)

```bash
sudo apt-get install -y \
  libgtk-4-dev libx11-dev libxcomposite-dev libxdamage-dev \
  libxfixes-dev libxext-dev libxrandr-dev pkg-config

cargo test --workspace
cargo run -p iskele-app -- --version
```

### Kurulum (Uygulama Menüsü)

İskele'yi terminal açmadan uygulama menüsünden simgesiyle başlatmak için (sağ tıkta **Ayarlar**, **Kurulum Sihirbazı** ve **Cinnamon Panelini Geri Yükle** aksiyonlarıyla):

```bash
./scripts/install-local.sh
```

Kaldırmak için:

```bash
./scripts/install-local.sh --uninstall
```

## Lisans

[MIT](LICENSE)
