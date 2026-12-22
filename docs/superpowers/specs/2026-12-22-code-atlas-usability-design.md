# Brain Map Code Atlas — Tasarım (22 Ara 2026)

## Amaç ve neden
Kullanıcı Brain Map `Code` / `Both` katmanında 115 dosyanın tek bir parietal elipsoidinde üst üste bindiğini, dosyaların ne olduğunun anlaşılmadığını ve seçilemediğini bildirdi. Depo dışı araştırma notu (`../reports/Kod graf görselleştirme pratikleri.md`) olgun ürünlerin "belkemiği + lens" modelini kullandığını, tüm dosya/kenarları varsayılan çizmenin yumak ürettiğini gösterdi.

## Hedefler
- Kod katmanında seçim omurgası her zaman erişilebilir: aranabilir klasör ağacı + dosya listesi + kalıcı Inspector.
- 3B sahne modül genel görünümü, modül odak görünümü ve seçili dosya 1-hop ego lensi olarak sadeleşir.
- Varsayılan kenar görünümü "seçili"dir; 746 kenar ve kod pulse'ları varsayılan çizilmez.
- Kod düğümleri beyin bulutunun içinde, bellek nöronlarıyla aynı görsel dilde (solid çekirdek + yumuşak halo) 3B dağılır; 2D DOM etiketleri tıklanabilir ve çakışma elemeli.
- `Both` modunda bellekler iç anatomide, kod modülleri dış çerçevede; `touches` yalnız seçimde.
- Tüm işlem istemci tarafında, mevcut React/Three.js/Tauri yığınıyla, yeni servis/LLM/ağ olmadan yapılır.

## Olmayanlar / anti-hedefler
- Yeni backend komutu/aracı/şeması yok; Rust core API sözleşmesi değişmez.
- Bağlantı kümesi (community) düzenlemesi, stereo/VR, 2D treemap merkezli görünüm, hiyerarşik kenar paketleme bu turda kapsam dışı.
- Bellek düğümlerinin anatomik yerleşimi ve 3B beyin kimliği korunur.

## Yaklaşımlar
- **A. Modül genel görünümü + kalıcı gezgin + ego lensi (seçilen):** 3B beyin kimliği korunur, seçim güvenilir olur; orta büyüklükte frontend değişikliği.
- **B. 2D klasör/kart atlası:** En okunaklı ama 3B beyin kimliğinden ödün verir.
- **C. Yalnız mevcut listeyi klasörlere ayırmak:** En hızlı ama görsel yumak kalır.

## Kararlar
1. `Code` katmanı 3B'de klasör modülleri gösterir (yolun ilk ≤3 dizin segmenti; canlı projede 12 modül). Modüller beyin hacmi içinde Fibonacci-küre dağılımıyla 3B bulut oluşturur; modül seçilince kendi dosyaları 3B bir lobda açılır; dosya seçilince seçili dosya merkezde, 1-hop komşuları 3B kabukta ego lensi olur.
2. Sol panelde kalıcı `Code files` gezgini: arama, dil çipleri, klasör modülleri (katlanabilir), dosya satırları ve bağlantı görünürlüğü (`Off / Selected / All` + canlı sayı).
3. 3B kod düğümleri için 2D DOM etiketleri (modül etiketleri her zaman, dosyalar öncelik + çakışma elemeli, en fazla 24 dosya etiketi); etiket tıklanabilir, ekran-uzayı seçim yarıçapı ≥16 px.
4. Kod kenarları normal blending (additive değil), pulse yok; varsayılan yalnız seçili dosyanın kenarları; `All` modunda modül genel görünümünde modül toplamları, modül/ego görünümünde ilgili dosya kenarları.
5. `Both`: bellek düğümleri iç anatomide + kod modülleri beynin çevresinde eğik 3B yörünge halkasında; dosya düğümü/kenarı/pulsu yok; bellekte `file_path` eşleşen modüle tek `touches` köprüsü seçimde gösterilir. Modüle tıklamak `Code` katmanında modül odağına geçer.
6. Kamera: Code modül/ego görünümünde yakınlık 3.05, modüle dönüşte sıfırlanmış çerçeve; Inspector açıkken canvas sağdan daralır, böylece odak içeriği panelin altında kalmaz.

## Uygulayıcıya kalanlar
- Saf yerleşim/komşuluk yardımcıları `apps/desktop/src/codeLayout.ts` içinde; etiket collision/culling `BrainScene.tsx` içinde.
- i18n anahtarları EN/TR birlikte; Playwright testleri gezgin, filtre, modül/dosya seçimi, ego, kenar modları ve Both davranışını kapsar.

## Güncelleme — canlı geri bildirim (22 Ara 2026)
Kullanıcı ilk uygulamadaki düz modül ızgarası/dosya ızgarası ve düz ego halkasını "2D'ye iniyor, yan yana saçma" buldu; kod noktalarının da bellek grafiğindeki gibi 3B beyin hacminin içinde görünmesini istedi. Bunun üzerine:
- `moduleOverviewPosition`, `moduleFilesLayout`, `egoLayout` düzlem koordinatları yerine deterministik altın-açılı Fibonacci-küre hacimlerine geçti; `bothModulePosition` eğik 3B yörünge halkası üretir.
- `BrainScene` kod/modül düğümlerinde yumuşak halo yeniden açıldı (bellek nöronlarından daha düşük alfa, daha küçük çekirdek); kod bağlantıları normal blending ve pulse'suz kalır.
- 3B projeksiyonda üst üste binen modül etiketleri için yakın konum ofsetleri denenir; dosya etiketleri öncelik + çakışma elemeli (≤24) kalır. Seçim derinlik tie-break'i ile öndeki nöronu tercih eder.
- Inspector açıkken üst başlık daralıp breadcrumb'ı navigator kartının altına itmesin diye arama kutusu 220 px'e küçültülür ve alt başlık tek satırda tutulur.
