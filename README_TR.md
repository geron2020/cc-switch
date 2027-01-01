# CC Switch özel sürüm (feat/codex-turn-compactor)

[farion1231/cc-switch](https://github.com/farion1231/cc-switch) v4.0.66 tabanlı kişisel bir fork; yerel proxy'ye (127.0.0.1:15721) Codex sohbetlerinin otomatik sıkıştırmasını ekler. Özgün özellikler, belgeler ve indirmeler üst depodadır.

## Bu dalda neler değişti

- **Codex otomatik sıkıştırma (varsayılan 85 tur)**: Codex, CC Switch'in yerel yönlendirmesinden geçtiğinde her N istekte eski sohbet kısmı bir özete katlanır (varsayılan olarak 85. turda tetiklenir, son 25 tur korunur). Ayrıca "hafif yeni oturuma devir" modu ve `previous_response_id` anlık görüntüsüyle geri yükleme desteklenir. Ayarlar `~/.xingchi-compactor/config.json` dosyasından okunup yazılır; kaydettikten sonra yeniden başlatmadan hemen geçerli olur.
- **Satır içi resimlerin otomatik sıkıştırılması**: İstekteki yaklaşık 950 KB üzeri satır içi resimler macOS `sips` ile kademeli olarak eşiğin altına sıkıştırılır.
- **Xingchi oturum kimliği döndürme**: Geçmiş öneki katlanırken oturum kimlikleri (istek başlıkları ve `client_metadata`) de değiştirilir; böylece üst tarafın "geçmiş geri alındı / önek kayan penceresi değiştirildi" 400 reddinden kaçınılır.
- **Yeni giriş noktaları**: Ana pencerenin sol kenar çubuğunun altındaki ilk giriş (MCP'nin üstünde) olarak bağımsız "Otomatik Sıkıştırma" sayfası; menü çubuğu panelinde "Kullanım"ın yanına yeni "Sıkıştırma" sekmesi. Her ikisi de üç istatistik gösterir ve 2 saniyede bir canlı yenileme açılabilir.
- **Uygulama içi güncelleme kapatıldı**: "Yeni sürüm bulundu" bildirimi kalır; ancak tek tıkla güncelleme, otomatik indirme ve kurulum önerisi gösterilmez.

## Arayüz önizlemesi

Ana pencerenin kenar çubuğundaki ilk giriş olan "Otomatik Sıkıştırma" sayfası:

![compactor page](docs/images/fork/compactor-page.png)

Menü çubuğu panelindeki "Sıkıştırma" sekmesi:

<img src="docs/images/fork/tray-compactor-tab.png" alt="tray compactor tab" width="320">

## Derleme

```bash
cd src
CARGO_PROFILE_RELEASE_STRIP=none CARGO_BUILD_JOBS=3 pnpm tauri build --bundles app
```

Çıktı: `src-tauri/target/release/bundle/macos/CC Switch.app` (updater imzası için özel anahtar eksikliği hatası yok sayılabilir).

## Özgün proje

CC Switch özgün projesi: [farion1231/cc-switch](https://github.com/farion1231/cc-switch). Özgün README üst depodadır (`README.md` / `README_TR.md` vb.).
