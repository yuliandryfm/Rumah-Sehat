# ADR-035: Penguncian checksum Maven untuk provider Keycloak

Status: **Disetujui bersyarat** `[USER]` 2026-12-01 (pilihan A, KEPUTUSAN-773). Tingkat ketelitian: T1 (pipeline). Melengkapi ADR-032 (A32-T1). Syarat empat uji merah sudah dipenuhi pada 2026-12-02 (lihat "Hasil uji"). Review rantai pasok T1 2026-12-02: LULUS DENGAN CATATAN; temuan F1 sampai F5 ditindaklanjuti di commit A32-T1, F6 (langkah verify) milik orkestrator. Amandemen 1 (2026-12-03, `[USER]` pilihan A): unduhan lewat mirror Google Maven Central ber-ID `central`, kunci checksum tidak berubah (lihat bagian akhir).

Syarat: empat uji negatif (hash diubah, baris dihapus, daftar dihapus, POM diubah) benar-benar merah lebih dulu, sebelum kode Java lain. Bila satu saja tidak merah, pekerjaan Java berhenti dan keputusan kembali ke user. KEPUTUSAN-773 tidak mencakup eksekusi gerbang login tambahan maupun pengecualian kerentanan.

## Konteks

- Cargo dan pnpm mengunci dependensi dengan hash di lockfile. Maven tidak punya berkas setara, dan checksum yang diunduh dari repositori yang sama tidak melindungi dari repositori yang disusupi.
- Maven 3.9.16 memakai Maven Resolver 1.9.27 [SRC-1225].
- Resolver menyediakan "trusted checksums": daftar checksum lokal yang diperiksa setelah setiap artefak diselesaikan, terlepas dari transport [SRC-1226].
- Perilaku menurut kode sumber 1.9.27 [SRC-1227, SRC-1228]: dengan `failIfMissing=true`, artefak tanpa entri atau dengan checksum berbeda ditandai tidak terselesaikan sehingga build gagal. Berkas daftar yang hilang terbaca sebagai peta kosong, sehingga dengan `failIfMissing=true` juga gagal. Artefak SNAPSHOT dilewati kecuali `snapshots=true`. `scope` bawaan `all`. Mode `record` melewati pemeriksaan.

## Keputusan

1. Daftar di-commit di `infra/keycloak/providers/rs-wa-otp/.mvn/checksums/checksums-central.sha512`, sumber `summaryFile` (origin aware), algoritma SHA-512.
2. `.mvn/maven.config` modul memuat persis:
   `-Daether.trustedChecksumsSource.summaryFile=true`,
   `-Daether.trustedChecksumsSource.summaryFile.basedir=${session.rootDirectory}/.mvn/checksums`,
   `-Daether.artifactResolver.postProcessor.trustedChecksums=true`,
   `-Daether.artifactResolver.postProcessor.trustedChecksums.checksumAlgorithms=SHA-512`,
   `-Daether.artifactResolver.postProcessor.trustedChecksums.failIfMissing=true`,
   `-Daether.artifactResolver.postProcessor.trustedChecksums.snapshots=true`,
   `-Daether.artifactResolver.postProcessor.trustedChecksums.scope=all`.
   `scripts/keycloak-provider-check.sh` menolak `maven.config` yang berbeda dan berkas lain di `.mvn` (mis. `extensions.xml`, `jvm.config`).
3. Versi tepat untuk semua dependensi dan plugin, termasuk plugin lifecycle yang tidak berjalan pada `verify` (clean, install, deploy, site). Enforcer 3.7.0 [SRC-1230]: `requireReleaseDeps` (SNAPSHOT), `banDynamicVersions` (rentang versi, LATEST/RELEASE), `requireNoRepositories` (POM tidak boleh menambah repositori). Hanya Maven Central: settings hanya berisi mirror ber-ID `central` dan mirror `blocked` untuk repositori eksternal lain (Amandemen 1), dan artefak dari repositori dengan ID lain dicari di `checksums-<id>.sha512` yang tidak ada sehingga gagal.
4. Daftar dibuat dengan `record=true` di langkah terpisah oleh developer, lalu di-review sebagai diff. `record` tidak pernah ada di berkas repo atau skrip verifikasi.
5. Build memakai image Maven yang dipin dengan digest (`maven:3.9.16-eclipse-temurin-21-noble@sha256:99e61abc…8320`, SRC-1223); repositori lokal kosong di awal build dan hidup di dalam kontainer.
6. Uji negatif `scripts/test/test-keycloak-provider.sh` berjalan di verify bersama build positif. Langkah verify (kelas input semua, `python3` di sidik alat) dan pemindaian osv-scanner atas `pom.xml` dipasang oleh orkestrator di commit terpisah sesudah A32-T1 (KEPUTUSAN-771, temuan F6).
7. Baris daftar yang di Central hanya punya `.sha1` diterima untuk merge dan staging (keputusan teknis orkestrator dalam ADR ini, di bawah KEPUTUSAN-773 yang disetujui user; temuan F5). Risiko residunya adalah "Central atau penerbit disusupi sebelum perekaman", bukan kelemahan algoritma: hash yang dikunci di repo adalah SHA-512, dan penyerang yang menguasai Central dapat mengganti artefak beserta `.sha1`/`.sha512`-nya sekaligus. Sebelum provider berjalan di production, tanda tangan `.asc` semua JAR (JAR plugin lebih dulu, karena kodenya berjalan saat build) diverifikasi terhadap berkas KEYS proyeknya, dengan sidik jari kunci dicatat di `docs/sources.md` (TD-159 butir 9).
8. Pemindaian osv-scanner atas `pom.xml` tidak mencakup dependensi scope test (dokumentasi osv-scanner: "Test dependencies are not supported yet in the computed dependency graph for Maven pom.xml", SRC-1596) maupun plugin build dan dependensinya: halaman yang sama tidak menyebut plugin, dan plugin di `<build><plugins>` bukan bagian graf dependensi proyek (analisis review keamanan a283bd5, belum diuji dengan osv-scanner). Kode plugin berjalan saat build; ADR ini hanya menjamin integritasnya, bukan bebas kerentanan. Karena itu setiap perekaman ulang daftar checksum disertai pemeriksaan manual versi semua plugin dan dependensi test terhadap OSV (osv.dev), hasilnya dicatat di bagian hasil perekaman ADR ini (temuan N4 review keamanan a283bd5; TD-159 butir 9).

## Batasan

- Menjamin artefak sama dengan yang direkam, bukan bahwa rekaman pertama bersih. Perekaman pertama diperiksa menurut "Perekaman pertama" di bawah.
- JAR ekstensi Maven inti dan Maven itu sendiri berasal dari image ber-digest, bukan dari daftar.
- Argumen baris perintah dapat menimpa `maven.config`; skrip verifikasi menjadi pengendalinya dan termasuk review T1.
- Baris ganda dengan hash berbeda: baris terakhir menang, hanya peringatan. Baris salah bentuk diabaikan dengan peringatan. Skrip verifikasi menolak path ganda dan baris yang tidak berbentuk `128 heksadesimal, dua spasi, path`.
- Isi `originAware` mengikat daftar ke ID repositori (`central`), bukan ke URL-nya. Mirror beralamat lain dengan ID sama tetap diterima, tetapi hash tetap mengikat. Sejak Amandemen 1 unduhan memang lewat mirror Google ber-ID `central`.
- Artefak yang tidak sesuai tetap tertinggal di repositori lokal (hanya hasilnya yang dikosongkan), sehingga repositori lokal dibuang sesudah build gagal; uji negatif memakai salinan baru per kasus.
- Plugin lifecycle di luar `verify` (mis. `mvn clean`) tidak ada di daftar dan akan ditolak `failIfMissing`. Menambah goal berarti merekam ulang dan memeriksa silang baris barunya.

## Perekaman pertama

Central mewajibkan `.md5` dan `.sha1`; `.sha256` dan `.sha512` opsional [SRC-1229]. Karena itu SHA-512 rekaman tidak selalu dapat dibandingkan langsung. Langkah, dijalankan sekali saat daftar dibuat dan diulang pada setiap baris baru atau berubah:

1. Daftar direkam dari repositori lokal kosong (butir 4).
2. Untuk setiap baris, berkas `<path>` diunduh ulang langsung dari `https://repo.maven.apache.org/maven2/` dengan alat selain Maven (curl) ke direktori baru, lalu SHA-512-nya dihitung dan harus sama dengan baris daftar.
3. Checksum terbitan Central untuk `<path>` diunduh terpisah dan dibandingkan dengan berkas langkah 2: `.sha512` bila ada; bila tidak, `.sha256`; bila tidak, `.sha1`. Yang tidak ada (404) dicatat; galat jaringan menggagalkan, bukan dianggap tidak ada.
4. Hasil per baris dilaporkan ke reviewer T1: SHA-512 / SHA-256 / hanya SHA-1, beserta jumlahnya. Satu ketidakcocokan atau satu baris tanpa checksum sama sekali menghentikan perekaman.

Yang tidak dibuktikan langkah ini: checksum terbitan Central berada di layanan yang sama dengan artefaknya, sehingga tidak melindungi dari Central yang disusupi sebelum perekaman. Baris "hanya SHA-1" memberi bukti keutuhan lemah (tabrakan SHA-1 diketahui). Tanda tangan `.asc` tidak diverifikasi karena daftar kunci penerbit tepercaya belum ada; itu keputusan terpisah.

**Hasil perekaman pertama (2026-12-02):** 280 baris, tanpa SNAPSHOT dan tanpa path ganda. Ke-280 unduhan curl cocok dengan SHA-512 daftar. Checksum terbitan Central: SHA-512 untuk 128 baris, SHA-256 untuk 0, hanya SHA-1 untuk 152 baris (sebagian besar `org/apache`: plugin Maven, surefire, resolver, httpclient; juga commons-codec, commons-io, slf4j, org.sonatype, javax.inject, bsh, zstd-jni; 43 di antaranya JAR). Ketidakcocokan 0, baris tanpa checksum 0. Untuk ke-152 baris, `.sha512` dan `.sha256` sama-sama 404. Baris hanya SHA-1 diterima untuk merge dan staging (Keputusan butir 7).

**Perekaman ulang 2026-12-03 (KEPUTUSAN-795, A32-T4):** dependensi `jakarta.ws.rs:jakarta.ws.rs-api:3.1.0` scope provided ditambahkan atas persetujuan user, direkam dengan `record=true` di image Maven ber-digest dari repositori lokal kosong (dijalankan orkestrator). Tepat 4 baris baru, 280 baris lama tidak berubah (284 baris): `jakarta/ws/rs/jakarta.ws.rs-api/3.1.0/jakarta.ws.rs-api-3.1.0.jar`, `jakarta/ws/rs/jakarta.ws.rs-api/3.1.0/jakarta.ws.rs-api-3.1.0.pom`, `jakarta/ws/rs/all/3.1.0/all-3.1.0.pom`, `org/eclipse/ee4j/project/1.0.7/project-1.0.7.pom`. Langkah 2 dan 3 diulang terpisah oleh orkestrator dan developer A32-T4 [SRC-1598]: keempat unduhan curl cocok dengan SHA-512 daftar; `.sha512` dan `.sha256` 404 untuk keempatnya, `.sha1` Central cocok, jadi keempatnya hanya SHA-1 (masuk TD-159 butir 9). Ketidakcocokan 0. Pemeriksaan OSV butir 8 atas seluruh 198 koordinat daftar (bukan hanya baris baru) lewat API querybatch osv.dev [SRC-1599]: ketiga koordinat baru 0 kerentanan; 6 koordinat lama punya catatan OSV: `io.opentelemetry:opentelemetry-api` 1.62.0 JAR (GHSA-ccrj-gw8r-854m, sudah TD-170), `org.codehaus.plexus:plexus-utils` 3.6.0 JAR dependensi plugin build (GHSA-6fmv-xxpf-w3cw, traversal direktori di `extractFile`; TD-172), serta empat yang di daftar hanya berupa POM sehingga kodenya tidak diunduh atau dijalankan: `jackson-core` dan `jackson-databind` 2.20.1, `commons-io` 2.11.0, `io.airlift:aircompressor` 0.27.

## Pemeriksaan sumber (berkas mentah dibuka langsung 2026-12-01 dan 2026-12-02, bukan ringkasan model)

| Klaim | Berkas (tag maven-resolver-1.9.27 / maven-3.9.16) | Status |
|---|---|---|
| Maven 3.9.16 memakai Resolver 1.9.27 | maven `pom.xml` (`resolverVersion` 1.9.27) | diperiksa |
| Ketidakcocokan dan entri hilang (`failIfMissing`) membuat `setFile(null)`, lalu `ArtifactResolutionException` | TrustedChecksumsArtifactResolverPostProcessor, DefaultArtifactResolver.resolve | diperiksa, dan teruji (pesan `trusted checksum mismatch` / `Missing from summaryFile trusted checksum(s) [SHA-512]`) |
| Direktori atau berkas daftar hilang = peta kosong, lalu gagal | SummaryFileTrustedChecksumsSource | diperiksa dan teruji |
| SNAPSHOT dilewati tanpa `snapshots=true`; `record` melewati validasi | TrustedChecksumsArtifactResolverPostProcessor | diperiksa |
| `scope` bawaan `all`; ada sejak 1.9.25 | idem, Javadoc | diperiksa |
| Nama kunci algoritma yang dibaca 1.9.27: `aether.artifactResolver.postProcessor.trustedChecksums.checksumAlgorithms` (bawaan `SHA-1`) | TrustedChecksumsArtifactResolverPostProcessor (`CONF_NAME_CHECKSUM_ALGORITHMS`) | diperiksa; pesan galat menyebut `[SHA-512]`, jadi nilai terbaca |
| Artefak dari repositori lokal (cache) juga diperiksa | DefaultArtifactResolver.resolve | diperiksa dan teruji (kasus offline dari repositori benih ditolak, artefak bertanda `(present)`) |
| `${session.rootDirectory}` untuk basedir di Maven 3.9.x | halaman expected-checksums | teruji: build lulus, dan lulus juga saat mvn dijalankan dari `/` dengan `-f` |
| POM, POM induk, BOM, plugin, dan dependensi plugin ikut diperiksa | post-processor berlaku untuk setiap `ArtifactRequest` | teruji: POM keycloak-core, keycloak-parent, jackson-bom, JAR dan POM maven-compiler-plugin, dan JAR plexus-compiler-api ditolak saat hash diubah atau baris dihapus |

## Hasil uji (2026-12-02, `scripts/test/test-keycloak-provider.sh`, 2 kontrol positif + 22 kasus merah, semua sesuai)

- Kontrol positif: online dari repositori kosong (4 test Java lulus), lalu offline dari salinan repositori dengan mvn dijalankan dari `/`.
- Hash diubah dan baris dihapus untuk JAR dan POM `keycloak-core` 26.8.2, POM induk `keycloak-parent` 26.8.2, BOM yang diimpor `jackson-bom` 2.21.7, JAR dan POM `maven-compiler-plugin` 3.16.0, JAR dependensi plugin `plexus-compiler-api` 2.17.0, dan JAR provider `surefire-junit-platform` 3.6.1 (diselesaikan saat test berjalan): 16 kasus, semuanya merah dengan pesan Resolver dan koordinat artefak itu di baris log yang sama.
- Daftar dihapus: merah (`Missing from summaryFile ...`).
- POM proyek diubah (junit 6.1.2, online): merah karena artefak 6.1.2 tidak ada di daftar.
- Path ganda, baris salah bentuk, `maven.config` diubah, berkas `.mvn` tambahan: ditolak skrip pemeriksaan.

Butir "belum terbukti" draf (POM induk, BOM, plugin, dan dependensi plugin diperiksa; provider surefire terekam; basedir `${session.rootDirectory}`; empat uji negatif) kini teruji seperti di atas. Tidak diuji: mutasi isi JAR di repositori benih (cache diracuni), yang secara logika setara dengan hash diubah.

## Alternatif

- A. Trusted checksums (dipilih): bawaan Maven, tanpa dependensi baru.
- B. Plugin pihak ketiga pengunci dependensi: menambah dependensi, dan plugin itu sendiri diunduh sebelum dapat memeriksa.
- C. Vendoring semua JAR: terkuat, tetapi menambah biner ke repo publik dan beban pembaruan.
- D. Tanpa lock, hanya versi tepat: tidak setara dengan Cargo dan pnpm.

## Amandemen 1 (2026-12-03): mirror Google Maven Central untuk unduhan

Dasar: keputusan user `[USER]` 2026-12-03 pukul 22:09 UTC lewat Telegram, jawaban "A" atas usulan "pakai mirror resmi Maven Central (salinan resmi, mis. milik Google) untuk CI; setiap berkas tetap diperiksa terhadap kunci checksum yang sama sehingga keamanan tidak turun; perlu amandemen ADR-035; alamat mirror diverifikasi ke sumber resmi sebelum dipasang". Pemicu: CI gagal HTTP 429 dari `repo.maven.apache.org` pada permintaan pertama (run 47150335319, 47134871120, 47103107738, 47087790530) meskipun ulangan KEPUTUSAN-826 sudah dipasang (TD-194). Laporan ke user (bukan persetujuan baru): pada 2026-12-03 pukul 23:23 UTC orkestrator menyampaikan lewat Telegram bahwa mirror ini tercantum di metadata Central tetapi "not an officially supported Google product"; keamanan tetap dijaga hash, risikonya hanya ketersediaan (temuan F2 review rantai pasok 15efe55). Keputusan teknis: KEPUTUSAN-861 sampai KEPUTUSAN-865.

1. Settings Maven yang ditulis `scripts/keycloak-provider-check.sh` dan tahap `provider` `infra/keycloak/Dockerfile` kini persis `<settings><mirrors><mirror><id>central</id><mirrorOf>central</mirrorOf><url>https://maven-central.storage-download.googleapis.com/maven2/</url></mirror><mirror><id>blocked-external</id><mirrorOf>external:*,!central</mirrorOf><url>http://0.0.0.0/</url><blocked>true</blocked></mirror></mirrors></settings>` (sebelumnya `<settings/>`). Mirror kedua (KEPUTUSAN-865, temuan F3) menolak setiap repositori eksternal selain `central` sebelum dihubungi: `-gs` menggantikan settings global image, sehingga pemblokir HTTP bawaan Maven (`maven-default-http-blocker`, `external:http:*`, SRC-1667) ikut hilang dan repositori dari POM pihak ketiga sebelumnya masih dihubungi sebelum ditolak `failIfMissing`. Elemen `blocked` ada sejak Maven 3.8.0 (SRC-1666); sintaks `external:*` dan `!id` menurut SRC-1663. Berlaku sama untuk verify lokal dan CI (KEPUTUSAN-862).
2. Alamat diverifikasi ke dua sumber primer: berkas Repository Metadata milik Central sendiri mencantumkan mirror `google-maven-central` dengan alamat ini [SRC-1661], dan halaman mirror Google memberi contoh settings yang sama [SRC-1662]. HTTPS.
3. ID mirror wajib `central`. Daftar `checksums-central.sha512` terikat ID repositori (Batasan butir originAware). Diuji: mirror yang sama dengan ID `google-maven-central` merah "Missing from summaryFile trusted checksum(s) [SHA-512]" pada artefak pertama [SRC-1665]. `mirrorOf` persis `central`, bukan `*`: repositori lain dari POM pihak ketiga (bila ada) tetap memakai ID-nya sendiri dan ditolak `failIfMissing` karena tidak punya daftar.
4. Kunci tidak berubah: `--strict-checksums`, `.mvn/maven.config`, dan daftar 284 baris tetap persis. Ke-284 berkas dari mirror diunduh dengan curl dan SHA-512-nya sama dengan daftar (cocok 284, beda 0) [SRC-1664]. Enforcer `requireNoRepositories` memeriksa repositori di POM, bukan mirror di settings, jadi tidak terdampak (build lulus dengan aturan itu aktif).
5. Tanpa cadangan otomatis ke Central: Maven hanya memakai satu mirror per repositori [SRC-1663]; menjalankan ulang dengan Central di tingkat skrip akan menyamarkan sebab kegagalan dan menggandakan waktu pada kegagalan checksum yang sebenarnya. Kembali ke Central adalah perubahan satu baris settings di kedua berkas beserta testnya (TD-214).
6. Uji (KEPUTUSAN-863): `scripts/test/test-keycloak-provider.sh` memeriksa teks settings (tepat satu penulisan, isi persis) dengan 7 mutasi yang wajib ditolak (ID lain, `mirrorOf` `*`, `http://`, `<settings/>`, mirror pemblokir dibuang, `blocked` false, `external:http:*`), dan kasus merah baru "hash diubah, diunduh lewat mirror": JAR `keycloak-core` dibuang dari benih lalu diunduh online lewat mirror dengan hash daftar diubah, merah `trusted checksum mismatch`. `web/scripts/keycloak-image.test.ts` mewajibkan settings yang sama di Dockerfile, tepat satu penulisan `>/tmp/settings.xml`, dengan mutasi "mirror central dibuang", "ID mirror bukan central", "mirror pemblokir dibuang", "pemblokir tidak memblokir", dan "penulisan settings kedua". Bukti terpisah [SRC-1665]: dengan `repo.maven.apache.org` diblokir, build dari repositori kosong lulus lewat mirror (284 berkas terunduh) dan kontrol `<settings/>` merah "Connection refused".

Yang dijamin dan tidak dijamin:
- Dijamin oleh daftar, bukan oleh mirror: setiap berkas yang diterima sama byte demi byte dengan rekaman yang diperiksa silang ke `repo.maven.apache.org` (Perekaman pertama). Mirror yang disusupi atau usang tidak dapat menyelipkan berkas lain.
- Tidak dijamin: ketersediaan. Halaman Google menyatakan "This is not an officially supported Google product" [SRC-1662], dan dokumentasi Maven menyatakan mirror dalam daftar "may not have the same contents and we don't support them in any way" [SRC-1663]. Mirror Americas disinkronkan 12 kali sehari [SRC-1662], jadi artefak yang baru terbit di Central dapat belum tersedia; perekaman ulang daftar tetap memeriksa silang ke `repo.maven.apache.org` (langkah 2 Perekaman pertama tidak berubah). Kerahasiaan pola unduhan tidak berubah sifatnya (pihak ketiga lain, Google, melihat koordinat yang diunduh; kode dan data sintetis saja).
