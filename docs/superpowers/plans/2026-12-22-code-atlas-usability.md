# Code Atlas Usability Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Brain Map Code/Both katmanını modül genel görünümü, kalıcı aranabilir dosya gezgini ve seçili dosya ego lensiyle okunabilir/seçilebilir yapmak.

**Architecture:** Yerleşim ve komşuluk hesapları React dışında saf `codeLayout.ts` yardımcılarında; 3B motor `BrainScene.tsx` modül/dosya düğümleri, 2D etiket katmanı, ekran-uzayı seçim ve additive olmayan kod kenarları için genişletilir. `BrainMap.tsx` katman, aktif modül, ego lensi, kenar modu ve kalıcı gezgini yönetir.

**Tech Stack:** React 19, TypeScript 7, Three.js 0.187, Vite, Playwright, Tauri (değişmiyor).

**Spec:** `docs/superpowers/specs/2026-12-22-code-atlas-usability-design.md`

## Global Constraints
- Yeni bağımlılık, ağ çağrısı, LLM veya backend API değişikliği yok; 67 Tauri komutu ve 14 MCP aracı sabit.
- `prefers-reduced-motion` korunur; kod bağlantılarında additive blending veya pulse yoktur; kod/modül düğümleri 3B beyin hacminde bellek nöronları gibi yumuşak halolu solid noktalardır.
- EN/TR i18n anahtar pariteleri korunur; typecheck `noUnusedLocals` ile temiz olmalıdır.
- Mevcut erişilebilirlik (roving sekmeler, menü, Escape, aria) ve güvenlik kapıları korunur.

## Review Focus
- 0 dosyalı / filtreyle boşalan modül görünümü yanlış "filtre" mesajı göstermemeli; test: filtreyle boş Code.
- Aynı ada sahip farklı klasörlerdeki dosyalar (ör. `a/util.rs`, `b/util.rs`) kimlikleriyle ayrılmalı; `codeLayout` anahtarı tam yoldur.
- `Both` modunda bellek seçimi kod modülüne tek `touches` köprüsü çizer; seçim kalkınca köprü kalkmalı; test: Both + bellek seçimi.
- Kenar modu `Selected` dışına geçince seçili dosyanın komşuları değil yalnız ilgili kenarlar kalmalı; test: edge mode düğmeleri ve sayaç.
- `prefers-reduced-motion` açıkken kod pulse/otomatik dönüş olmamalı; test: reducedMotion bağlamı.

---

### Task 1: Saf kod yerleşim ve komşuluk yardımcıları
**Files:** Create `apps/desktop/src/codeLayout.ts`; Test `apps/desktop/tests/gui.spec.ts` (UI üzerinden).
**Interfaces:** `CodeModule`, `moduleKeyForPath(path): string`, `baseName(path): string`, `buildCodeModules(files): CodeModule[]`, `moduleOverviewPosition(i,n): [number,number,number]`, `bothModulePosition(i,n)`, `moduleFilesLayout(files): Map<string,[number,number,number]>`, `egoLayout(selectedId, neighbors)`, `codeNeighbors(fileId, edges, byId): {file,calls,imports,weight}[]`.
- [ ] `moduleKeyForPath` ilk ≤3 dizin segmenti; kök dosyalar `(root)`; çıktı 115 dosyada 12 modül.
- [ ] Yerleşim fonksiyonları deterministik, sonlu ve 3B beyin hacmi içinde hacimsel dağılım / eğik yörünge üretir (düz ızgara yok).
- [ ] `tsc --noEmit` ile doğrula.

### Task 2: BrainScene — etiket katmanı, ekran-uzayı seçim, kod kenarları
**Files:** Modify `apps/desktop/src/components/BrainScene.tsx`, `apps/desktop/src/types.ts`.
- [ ] `GraphNode` `layer: 'module'` ve `shortName/fileCount/moduleKey` alanlarını alır; `SceneLabels.fileCount`.
- [ ] `setGraph` modül/kod düğümleri için DOM `<button class="brain-node-label">` üretir; `updateOverlay` öncelik sıralı + çakışma elemeli + en fazla 24 dosya etiketi yerleştirir.
- [ ] `pickAt` projeksiyon tabanlı ≥16 px ekran yarıçapı kullanır; yakın düğümlerde en yakını seçer.
- [ ] Kod/modül düğümleri yumuşak halo + solid çekirdek kullanır; `updateLines` kod kenarlarını ayrı `codeLines` normal blending ile çizer, kod pulse üretmez.
- [ ] `focusNode` kod/modül için 3.05 mesafe kullanır; `resetView` korunur; `setShowLabels` etiketleri gizler.
- [ ] `npx tsc --noEmit` ve Playwright mevcut testleri doğrula.

### Task 3: BrainMap — modül/ego durumu, kalıcı gezgin, kenar modu
**Files:** Modify `apps/desktop/src/views/BrainMap.tsx`, `apps/desktop/src/codeLayout.ts`, `apps/desktop/src/types.ts`.
- [ ] `activeModule`, `expandedModules`, `edgeMode` (localStorage `cortex.brainEdges`) durumları; proje değişiminde sıfırlama.
- [ ] `sceneNodes/sceneEdges`: Code modül overview / modül focus / ego; Both bellek + dış modüller + seçimde `touches`; Memory eski davranış.
- [ ] Eski `List view` kaldırılır; sol panelde kalıcı `Code files` gezgini (arama, dil çipleri, modül başlıkları, dosya satırları, `Off/Selected/All` + canlı sayı).
- [ ] Modül tıklaması Code'a geçer + modül odağı; dosya seçimi ego + Inspector; Escape/back modül geneline döner; `/` aramaya odaklanır.
- [ ] Üst chip'ler katman veri toplamlarını doğru gösterir; boş durumlar loading/empty/filter ayrımını korur.

### Task 4: Stil ve i18n
**Files:** Modify `apps/desktop/src/styles.css`, `apps/desktop/src/i18n.tsx`, `apps/desktop/src/theme.ts`.
- [ ] Gezgin, modül başlıkları, dosya satırları, edge segmented kontrol, etiket hapları, modül barı, inspector açıkken canvas daralması için stiller.
- [ ] EN/TR anahtarları birlikte eklenir; kullanılmayan eski list anahtarları temizlenir.

### Task 5: Playwright testleri ve mock
**Files:** Modify `apps/desktop/tests/gui.spec.ts`, `apps/desktop/src/mock.ts` (gerekirse).
- [ ] Eski list testleri gezgin testleriyle değiştirilir: filtre daraltma/boş durum/temizleme, modül açma, dosya seçme + Inspector, bağlantı modu, modüle dönüş.
- [ ] Both bellek seçimi `touches` / katman geçişi ve a11y (Escape, `/`) test edilir.
- [ ] `npx tsc --noEmit`, `npm run build`, `npx playwright test` PASS.

### Task 6: Dokümanlar, canlı doğrulama, QA
**Files:** `README.md`, `CHANGELOG.md`, `docs/ARCHITECTURE.md`, `docs/ROADMAP.md`, `docs/MEASUREMENTS.md`, `STATUS.md`.
- [ ] R16 notları ve test sayıları güncellenir; `docs_truth` PASS.
- [ ] Release build + canlı GUI doğrulaması (Code modül → dosya → ego → Inspector, kenar modları, Both); iki bağımsız QA PASS.
