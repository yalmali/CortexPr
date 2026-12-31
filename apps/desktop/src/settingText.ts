// Turkish text for the feature settings. English comes from the core
// (`settings.rs`), so there is one English source. `clarity.spec.ts` fails
// when a setting has no Turkish entry here or in `i18n.tsx`.
export const SETTING_TR: Record<string, { label: string; desc: string }> = {
  'context.include_code': {
    label: 'İlgili kod parçalarını ekle',
    desc: 'Bağlam paketine yerel kod dizininden bütçeli sembol ve blok parçaları ekler; ajan yalnızca gereken bölümleri okur.',
  },
  'context.include_skills': {
    label: 'İlgili becerileri öner',
    desc: 'Bağlam paketine görevle ilgili becerilerin kısa bir listesini ekler.',
  },
  'model.address': {
    label: 'Kendi metin modeliniz: adres',
    desc: 'Cortex içinde model yoktur. Bu bilgisayardaki bir model programının (Ollama: http://localhost:11434, LM Studio: http://localhost:1234) ya da bir sağlayıcının (https://api.openai.com/v1) adresini yazın; arama aynı şeyi başka sözcüklerle söyleyenleri de bulur. Sağlayıcı, gizli işaretli olanlar dışında anılarınızın ve kodunuzun metinlerini alır. Boşsa yalnızca sözcüklerle arar.',
  },
  'model.key': {
    label: 'Bu sağlayıcı için anahtarınız',
    desc: 'Yalnızca sizin okuyabildiğiniz bir dosyada durur, yalnızca bu sağlayıcıya gönderilir ve bir daha gösterilmez.',
  },
  'model.name': {
    label: 'Kendi metin modeliniz: ad',
    desc: 'Oradaki bir metin gömme (embedding) modelinin adı, örneğin embeddinggemma. Uygula deyince model sınanır; uygun değilse kaydedilmez. Hazırlık arka planda yapılır.',
  },
  'retrieval.rrf': {
    label: 'RRF ile birleşik sıralama (deney)',
    desc: 'Arama ve bağlam paketlerinde sabit ağırlıklar yerine Reciprocal Rank Fusion kullanır. Varsayılan kapalı: yalnızca ölçüm iyileşme gösterirse açık tutun.',
  },
  'retrieval.rrf_k': {
    label: 'RRF yumuşatma sabiti k',
    desc: 'Reciprocal Rank Fusion için k sabiti. Varsayılan 60 bir başlangıç değeridir, kural değildir.',
  },
  'retrieval.trigram': {
    label: 'Üçlü harf dizini (deney)',
    desc: 'Aramaya üç harflik parçalarla eşleşme ekler (kelime içi, yazım hatası, Türkçe ek). Varsayılan kapalı: yalnızca ölçümleri geçerse açık tutun.',
  },
  'code.enabled': {
    label: 'Kod beyni',
    desc: 'Kod dizinini ve code aracını açar: dosya ve sembol ağı, blok arama, ana hat, kullanım yerleri, güvenli düzenleme.',
  },
  'code.auto_index': {
    label: 'Kod dizinini kendiliğinden yenile',
    desc: 'Bağlam paketi ve kod aramasından önce değişen dosyaları yeniler; ayrı bir dizinleme çağrısı gerekmez.',
  },
  'code.auto_checkpoint': {
    label: 'Kod düzenlemeden önce kontrol noktası al',
    desc: 'Cortex üzerinden kod düzenlenmeden önce kurtarma kopyası alır. Yalnızca küçük, atılacak klasörlerde kapatın.',
  },
  'code.max_file_kb': {
    label: 'En büyük kaynak dosya (KB)',
    desc: 'Bundan büyük dosyalar kod dizinine alınmaz. Üretilmiş ve küçültülmüş dosyalar da alınmaz.',
  },
  'skills.enabled': {
    label: 'Beceri yönlendirici',
    desc: 'Beceri kaydını, beceri arama ve yükleme aracını ve bağlam paketindeki önerileri açar.',
  },
  'skills.auto_scan': {
    label: 'MCP başlarken kurulu becerileri tara',
    desc: 'cortex mcp başladığında OpenCode, Claude Code ve Agent Skills klasörlerindeki becerileri yalnızca okuyarak bulur.',
  },
  'skills.suggest': {
    label: 'Bağlam paketinde beceri öner',
    desc: 'Bağlam paketine en çok 2 beceri önerisi ekler; emin değilse bir şey yazmaz.',
  },
  'skills.max_suggestions': {
    label: 'En fazla beceri önerisi',
    desc: 'Her bağlam paketinde kaç beceri önerilebileceği (en çok 2; iki beceri birbirine çok yakınsa hiçbiri önerilmez).',
  },
  'savings.enabled': {
    label: 'Token tasarrufunu kaydet',
    desc: 'Tahmini temel, kullanılan ve tasarruf edilen token sayılarını bu bilgisayardaki deftere yazar.',
  },
  'extensions.enabled': {
    label: 'Ajan için eklenti aracı',
    desc: 'Ajanın eklentileri listeleyebilmesi için salt okunur ext aracını gösterir. Bu uygulamadaki Eklentiler sekmesi her zaman açıktır.',
  },
  'cache.local_prewarm': {
    label: 'MCP başlarken yerel ısınma',
    desc: 'MCP sunucusu başlarken veritabanı sayfalarını ve arama dizinlerini bellekte hazırlar. Model sağlayıcısına istek göndermez.',
  },
  'tools.dynamic_catalog': {
    label: 'Kapalı araçları ajandan gizle',
    desc: 'Ajana yalnızca açık modüllerin araçlarını gösterir (kod beyni, beceri, eklenti, Rolling); araç tanımları daha az token tutar.',
  },
};
