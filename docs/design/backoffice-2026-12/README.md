# Redesign Back Office: empat arah desain dalam dua putaran (2026-12-08)

Status: **owner memilih arah 4, versi hijau** (Telegram 2026-12-08 05:50 UTC; lihat bagian "Arah 4 hijau (pilihan pemilik)" tepat di bawah). Arah 1 dan 2 (putaran 1) ditolak owner; arah 3 dan arah 4 biru tidak dipilih. Tidak ada kode produksi, token, atau tema Keycloak yang diubah.

Permintaan owner (Telegram 2026-12-08 01:38 UTC): "saya juga mau redesign back office, mulai dari login hingga setelahnya. konsepnya mirip web korporat, tetapi haru ada yg beda biar tidak membingungkan" `[USER]`.

Artinya: halaman masuk sampai semua halaman sesudah masuk didesain ulang. Rasanya harus satu keluarga dengan web korporat hasil restyle ed2d6c2 (kepala dan sidebar arah A "Korporat tegas", isi arah B "Hangat modern", watermark kanan bawah, `[DOK: 06-design-guideline.md §3.4b]`). Bedanya harus terlihat sekilas, supaya staf Ruang Sehat dan HR perusahaan tidak tertukar aplikasi.

## Isi folder

| Berkas | Isi |
|---|---|
| `arah-1/arah-1.html` | Mockup arah 1 "Konsol malam" (empat layar lewat hash: `#masuk`, `#antrean`, `#detail`, `#mutasi`) |
| `arah-2/arah-2.html` | Mockup arah 2 "Meja kerja terang" (layar yang sama) |
| `arah-3/arah-3.html` | Putaran 2: mockup arah 3 "Aurora" (lima layar: `#masuk`, `#beranda`, `#antrean`, `#detail`, `#mutasi`) |
| `arah-4/arah-4.html` | Putaran 2: mockup arah 4 "Cakrawala" (layar yang sama dengan arah 3) |
| `arah-4-hijau/arah-4-hijau.html` | **Pilihan owner**: arah 4 dengan warna dominan hijau Ruang Sehat dan watermark logo (layar yang sama dengan arah 3) |
| `arah-N/0X-<layar>-desktop.png`, `-ponsel.png` | Cuplikan Playwright, lebar 1440 dan 390, halaman penuh. Arah 1–2: `01-masuk` s.d. `04-mutasi`; arah 3, 4, dan 4 hijau: `01-masuk`, `02-beranda`, `03-antrean`, `04-detail`, `05-mutasi` |
| `bersama.css`, `bersama.js` | Dasar mockup bersama: memuat token produksi asli `web/packages/ui/src/tokens.css`, Instrument Sans dari berkas woff2 korporat yang sama, sprite ikon, pemilih layar |
| `cuplikan.mjs` | Pembuat cuplikan (image resmi Playwright v1.65.2 yang sama dengan `scripts/e2e-korporat.sh`, tanpa jaringan, tanpa dependensi baru) |
| `kontras.mjs`, `kontras.txt` | Pemeriksaan kontras WCAG semua arah (termasuk komposit pendar dan watermark arah 4 hijau): 145 pasangan, 0 gagal |

Cara membuat ulang (dari akar repo):

```
node docs/design/backoffice-2026-12/kontras.mjs
docker run --rm --network none --user "$(id -u):$(id -g)" -e HOME=/tmp \
  -v "$PWD:/w" -v "$(realpath web/node_modules/.pnpm/playwright-core@1.65.2/node_modules/playwright-core):/pw:ro" \
  -w /w mcr.microsoft.com/playwright@sha256:d25b33f3d4d72b7cdc149823ebe8ced8df5d9cd2ceb543cfc92e1bfac071d2e5 \
  node docs/design/backoffice-2026-12/cuplikan.mjs            # semua arah; atau sebut foldernya, mis. arah-4-hijau
```

Dari worktree yang tidak punya `web/node_modules`, arahkan volume `/pw` ke `playwright-core@1.65.2` milik checkout utama (berkas yang sama, hanya baca).

Layar yang dicuplik untuk arah 1 dan 2 (arah 3 dan 4: lihat Putaran 2):
1. Halaman masuk (tema Keycloak realm `admin`). Arah 1 memperlihatkan langkah 1 (email dan password), arah 2 langkah 2 (kode autentikator, TOTP 30 detik `[DOK: infra/keycloak/realms/admin.json]`). Kedua langkah memakai gaya yang sama di arahnya masing-masing.
2. Kerangka (kepala + sidebar menu peran Verifikator) di Antrean verifikasi identitas.
3. Panel detail dan keputusan (Setujui/Tolak, alasan, keterangan) untuk pengajuan KK anak.
4. Tabel keuangan Mutasi bank dengan menu peran Keuangan.

Semua data sintetis: nama berakhiran "Contoh Datauji", NIK termasking `3171********0003`, email `@datauji.invalid`, perusahaan "PT ... Contoh Datauji". Label kolom, status mutasi, teks bantuan verifikasi, dan menu per sub-peran diambil dari kode yang berjalan (`PanelVerifikasi.tsx`, `DaftarMutasi.tsx`, `lib/navigasi.ts`) `[DOK]`.

## Arah 4 hijau (pilihan pemilik)

Keputusan owner, Telegram 2026-12-08 05:50 UTC: "Arah 4, tetapi warna dominan hijau khas Ruang Sehat. kemudian logo ruang sehat menajdi watermark juga perlu." `[USER]`

Berkas: `arah-4-hijau/arah-4-hijau.html` dan sepuluh cuplikan `arah-4-hijau/0X-<layar>-{desktop,ponsel}.png` (`01-masuk`, `02-beranda`, `03-antrean`, `04-detail`, `05-mutasi`; 1440 dan 390).

**Struktur sama persis dengan arah 4**: pita tab atas tanpa navigasi samping, pita bergradien dengan garis arus dan lembar putih yang menumpuk di atasnya, bilah "17 pekerjaan menunggu Anda" berbatang sebaran, kartu antrean di Beranda, layar keputusan dengan baris "Berikutnya: <nama>", halaman masuk TOTP. Markup layar tidak diubah; hanya palet dan watermark.

Yang berubah dibanding arah 4:

| Unsur | Arah 4 (biru) | Arah 4 hijau |
|---|---|---|
| Gradien pita dan halaman masuk | Kobalt #0A1638 → #11296B → #0A4366 | Hijau hutan #03271F → **zamrud jenuh #065A42** → teal merek gelap #08594B |
| Pendar pita | Biru langit 18% kanan atas, teal 16% kiri bawah | **Limau 12%** kanan atas, hijau daun logo #2AA188 16% kiri bawah |
| Aksen di area gelap (label BACK OFFICE, garis tab aktif, angka tab, avatar, titik langsung, garis arus) | Biru langit #7AD7FF | **Hijau limau #C4EF6A** |
| Aksen di area terang (chip KK, strip kartu masuk, bilah baris terpilih, cincin umur, langkah aktif, grafik keputusan) | Kobalt #2448C9 / #E9EFFF | **Zamrud #0B6A45 / #E1F4E8** |
| Kanvas, garis, kepala tabel, baris terpilih/hover | Abu kebiruan | Abu kehijauan (#F3F7F5, #DFE9E4, #F4F8F6, #E6F4EC, #F5FAF7) |
| Bayangan | Bernada biru tua | Bernada hijau hutan |
| Tombol utama di pita ("Catat mutasi") | Teal merek | **Putih, teks `primary-strong`** (teal nyaris menyatu dengan pita hijau); di lembar putih tetap teal |
| Watermark | Tidak ada | **Siluet logo di kanan bawah setiap layar** (lihat di bawah) |

Tombol utama tetap teal merek `--c-primary` #087F78, badge tetap nada DG §5.6, semua token dasar dipakai apa adanya. Warna baru hanya awalan `--c-bo4h-*`.

**Watermark logo.** Cara yang sama dengan web korporat (`BrandWatermark` di `web/packages/ui/src/Logo.tsx`, `.rs-watermark` di `ui.css`, dipasang sekali di `web/korporat/src/app/layout.tsx`): siluet rumah + daun satu warna (jalur `JALUR_LOGO`, tanpa urat), `aria-hidden`, tidak dapat difokus, `pointer-events: none`, lebar `min(520px, 44vw)`, digeser 14% keluar tepi kanan bawah, di belakang isi, disembunyikan saat dicetak, tepat satu per layar.
- Layar kerja (Beranda, Antrean, Detail, Mutasi): `--c-primary` dengan opasitas token produksi `--watermark-opacity` (0,1) di kanvas terang. Pita, lembar, dan kartu opak berlapis di atasnya, jadi **tabel dan panel keputusan tidak pernah tertimpa**; watermark hanya tampak di celah kanvas (kanan bawah Beranda dan Detail, tepi kanan Antrean dan Mutasi). Di ponsel kartu memenuhi lebar, jadi watermark hampir seluruhnya tertutup; ini disengaja demi keterbacaan.
- Halaman masuk (seluruhnya pita gelap): siluet **putih** dengan opasitas `--bo4h-wm-gelap` 0,06, karena teal 10% di atas hijau gelap tidak terlihat.
- Penyimpangan mockup: `position: absolute` terhadap layar, bukan `fixed`, supaya cuplikan halaman penuh menaruhnya di dasar halaman. Implementasi memakai komponen `BrandWatermark` yang sudah ada (`fixed`); varian putih untuk halaman masuk adalah tema Keycloak, bukan komponen React.

**Penanda identitas dibanding web korporat** (keduanya hijau, jadi pembedanya harus dari bentuk dan nada, bukan hue saja):
1. **Tata letak tab atas.** Web korporat memakai kepala + navigasi samping teal gelap menempel di tepi; Back Office tidak punya sidebar sama sekali. Ini pembeda paling kuat dan terlihat dalam sepersekian detik.
2. **Label eksplisit "BACK OFFICE"** berupa pil limau di samping nama merek di setiap layar, ditambah strip "BACK OFFICE · STAF INTERNAL" di kartu masuk. Web korporat berlabel "Member Area HR".
3. **Pita hijau yang lebih pekat dan lebih jenuh dengan garis arus.** Kerangka korporat teal gelap datar (#0A3431 / #0D403C, hue condong biru-hijau, tanpa gradien); pita Back Office bergradien hutan → zamrud yang hue-nya lebih hijau dan lebih jenuh, dengan garis arus limau dan pendar. Isi korporat bergradien hangat mint-peach; kanvas Back Office abu kehijauan dingin tanpa peach dan tanpa ilustrasi.
4. **Aksen limau, bukan mint.** Korporat beraksen mint #6FD9C0 (hijau kebiruan pucat); Back Office beraksen limau #C4EF6A (hijau kekuningan) di area gelap dan zamrud #0B6A45 di area terang.
5. Halaman masuk berbeda bentuk: korporat terbelah dengan foto tim HR; Back Office pita penuh dengan kartu tengah dan kalimat "HR perusahaan? Halaman ini bukan untuk Anda."

Watermark sekarang ada di kedua aplikasi (permintaan owner), jadi tidak lagi menjadi pembeda; baris "watermark" di tabel penanda putaran 2 di bawah berlaku untuk arah 4 biru saja.

**Kontras.** `kontras.mjs` kelompok `arah-4-hijau`, 33 pasangan A4H-01 s.d. A4H-33, semuanya lulus (total 145 pasangan, 0 gagal). Pendar dan watermark adalah lapisan semi-transparan, jadi skrip menghitung kompositnya sendiri dengan `campur()` dari `web/packages/ui/scripts/kontras.mjs` memakai nilai di blok `:root` mockup (`--bo4h-pendar`, `--bo4h-pendar-daun`, `--bo4h-wm-gelap`) dan `--watermark-opacity` dari `tokens.css`, bukan angka salinan tangan. Kasus terketat: teks sekunder pita di gabungan pendar limau + watermark putih 4,58:1 (A4H-28) dan teks sekunder di kanvas + watermark 4,52:1 (A4H-30). Konsekuensi: kalau `--watermark-opacity` dinaikkan, A4H-30 gagal lebih dulu; jalankan ulang skrip. Batas kontrol (`--c-border-control`) tidak diletakkan langsung di kanvas (semua isian ada di dalam kartu opak), jadi tidak diuji di atas watermark.

## Putaran 2: arah 3 "Aurora" dan arah 4 "Cakrawala"

Owner menolak arah 1 dan 2. Telegram 2026-12-08 05:28 UTC: "buat konsep lain, saya mau yg terlihat dinamis, professional dan modern" `[USER]`. Tafsiran desain: kedua arah lama terasa datar dan statis (warna rata, kartu tanpa kedalaman, tanpa tanda "hidup"). Arah 3 dan 4 menambah kedalaman (lapisan, bayangan bertingkat, kaca), gradien atau pendar yang terkendali, tanda status langsung, dan isyarat interaksi (hover, aktif, progres). Kecepatan memindai dan jumlah klik tidak dikorbankan.

Batasan yang tetap berlaku:
- Satu keluarga merek dengan web korporat: Instrument Sans, logo, tombol utama teal `primary` #087F78, nada badge DG §5.6, semua token dasar `tokens.css` dipakai apa adanya. Warna baru hanya awalan `--c-bo3-*` / `--c-bo4-*`.
- Data hanya yang memang ada di sistem (lihat tabel sumber angka Beranda di bawah). Data sintetis: nama berakhiran "Contoh Datauji", NIK termasking, email `@datauji.invalid`.
- Gerak hanya CSS (denyut titik "langsung", transisi hover 180 ms) dan dimatikan untuk `prefers-reduced-motion: reduce`, sama dengan aturan gerak situs `[DOK: 06-design-guideline.md §3.4a]`. Cuplikan menampilkan keadaan hover/aktif sebagai keadaan diam (baris kedua tabel, ubin atau kartu pertama Beranda).

### Cuplikan

| Layar | Arah 3 "Aurora" | Arah 4 "Cakrawala" |
|---|---|---|
| Halaman masuk | `arah-3/01-masuk-desktop.png`, `-ponsel.png` (langkah 1: email dan password) | `arah-4/01-masuk-desktop.png`, `-ponsel.png` (langkah 2: kode autentikator) |
| Beranda staf (Verifikator + Keuangan) | `arah-3/02-beranda-*.png` | `arah-4/02-beranda-*.png` |
| Antrean verifikasi identitas | `arah-3/03-antrean-*.png` | `arah-4/03-antrean-*.png` |
| Detail dan keputusan (KK anak) | `arah-3/04-detail-*.png` | `arah-4/04-detail-*.png` |
| Mutasi bank (Keuangan) | `arah-3/05-mutasi-*.png` | `arah-4/05-mutasi-*.png` |

Kedua langkah masuk memakai gaya yang sama di arahnya masing-masing. Akun dengan dua sub-peran di Beranda sah: Super Admin boleh memberi "satu atau lebih sub-peran" `[DOK: 03-prd.md US-208 AC1]`.

### Arah 3 "Aurora"

- **Kerangka:** navigasi samping grafit #0C0F16 yang **mengambang** (kartu bersudut 20 px, berjarak 12 px dari tepi), dengan pendar ungu di atas dan teal di bawah. Menu dikelompokkan per sub-peran ("Kerja", "Keuangan"), angka antrean di pil, bilah aktif bergradien ungu ke cyan. Kartu "Akun staf" di bawah berisi email, chip sub-peran, dan tombol keluar.
- **Isi:** kanvas terang dingin #F5F6FA, kartu putih dengan bayangan bertingkat. Garis aurora tipis (ungu ke teal) di bawah judul setiap halaman. Pil "Data diperbarui 14.20 WIB" dengan titik berdenyut.
- **Beranda:** hero gelap beraurora dengan empat ubin kaca (satu per antrean). Di bawahnya daftar gabungan "Mulai dari yang paling lama" dan kartu Keuangan.
- **Antrean:** baris 50 px. Kolom "Menunggu" memakai batang umur relatif terhadap pengajuan terlama, bukan terhadap SLA, karena target SLA verifikasi tidak ada di PRD `[TIDAK DIKETAHUI]`. Tombol Periksa muncul pada baris yang di-hover atau terpilih. Seluruh baris tetap bisa diklik.
- **Detail:** master-detail. Daftar antrean ringkas di kiri dengan progres sesi, penampil foto gelap (perbesar, putar, layar penuh) di tengah, data pengajuan di kanan, dan bilah keputusan di bawah.
- **Masuk:** latar aurora berkisi, judul besar "Ruang kerja staf internal Ruang Sehat." di kiri, kartu putih bertepi gradien di kanan.

### Arah 4 "Cakrawala"

- **Kerangka:** **tanpa navigasi samping**. Menu berupa tab di pita atas biru kobalt bergradien (#0A1638 ke #11296B ke #0A4366), dengan garis arus tipis sebagai kesan gerak. Tab aktif berupa kaca dengan garis langit bercahaya. Label BACK OFFICE biru langit di samping logo.
- **Isi:** judul halaman dan angka ringkas (ubin kaca) ada **di dalam pita**. Lembar kerja putih terangkat dan menumpuk 72 px di atas pita, sehingga halaman terlihat berlapis.
- **Beranda:** angka total "17 pekerjaan menunggu Anda" dengan batang sebaran per antrean, empat kartu antrean (masing-masing berisi pengajuan terlama dan tombol "Buka antrean"), kartu Keuangan, dan grafik garis.
- **Antrean:** baris 52 px. Umur ditampilkan sebagai cincin progres kecil, juga relatif terhadap pengajuan terlama. Kolom Menunggu ada di paling kiri karena antrean diurutkan menurut umur.
- **Detail:** dua kolom. Penampil foto besar di kiri, kartu keputusan di kanan: **Setujui satu klik** di atas, "Atau tolak" di bawahnya, dan baris "Berikutnya: <nama>" di kaki kartu. Posisi 1 dari 12 dan progres sesi ada di pita.
- **Masuk:** pita kobalt penuh layar dengan garis arus. Kartu di tengah memuat strip "BACK OFFICE · STAF INTERNAL" dan indikator langkah bertitik.

### Perbandingan keempat arah (sudut pandang staf)

| Kriteria | Arah 1 Konsol malam (ditolak) | Arah 2 Meja kerja terang (ditolak) | **Arah 3 Aurora** | **Arah 4 Cakrawala** |
|---|---|---|---|---|
| Kesan dinamis, profesional, modern (permintaan owner) | Rapi tetapi rata dan statis | Bersih tetapi polos | Kuat: pendar, kaca, bayangan berlapis, tanda "langsung". Area tabel tetap tenang | Kuat: pita bergradien, garis arus, lembar menumpuk. Paling terasa "produk SaaS" |
| Langsung tahu "ini Back Office" | Biru malam + amber | Pita gelap di atas | Grafit + ungu, label BACK OFFICE di navigasi dan halaman masuk | Tanpa sidebar (struktur berbeda dari korporat), pita kobalt, label BACK OFFICE biru langit |
| Masih terasa satu merek dengan korporat | Ya (struktur sama) | Sedang | Ya: struktur kepala + sidebar, tombol teal, Instrument Sans | Cukup: warna dan font sekeluarga, struktur berbeda |
| Baris terlihat tanpa gulir (1440×900, antrean) | ±10 (44 px) | ±8 (48 px) | 10 (50 px), tabel mulai di y≈235 | 10 (52 px), tabel mulai di y≈275 karena pita |
| Klik per keputusan | Paling sedikit (master-detail) | Sedikit (laci) | Sama dengan arah 1: master-detail, pindah pengajuan tanpa kembali ke daftar | Setujui 1 klik. Pindah pengajuan lewat Berikutnya atau J/K, tetapi daftar tidak terlihat di layar detail |
| Staf dengan banyak sub-peran | Kartu "Masuk sebagai" | Chip peran | Terbaik: menu dikelompokkan per sub-peran, daftar vertikal muat banyak menu | Terbatas: 7 tab sudah memenuhi lebar 1440. Super Admin dengan banyak sub-peran butuh menu "Lainnya" |
| Ponsel | Tab ringkas | Tab ringkas | Kepala gelap + tab pil, bilah keputusan menempel di bawah | Pita ringkas + tab pil, tombol Setujui menempel di bawah |
| Biaya implementasi | Kecil | Sedang (laci baru) | Sedang: kerangka baru (sidebar mengambang, hero Beranda); pola master-detail `.bo-verif` dipakai ulang | Sedang–besar: navigasi atas baru, pita per halaman, menu "Lainnya", tata letak detail baru |

### Rekomendasi: Arah 3 "Aurora"

Alasannya dari sisi staf:
1. **Memenuhi "dinamis, profesional, modern" tanpa memperlambat kerja.** Efek visual (pendar, kaca, hero gelap) dipusatkan di bingkai: navigasi, Beranda, dan halaman masuk. Area kerja (tabel dan panel keputusan) tetap putih, padat, dan mudah dipindai.
2. **Paling sedikit klik untuk kerja antrean.** Dengan master-detail, Verifikator memutuskan lalu langsung pindah ke pengajuan berikutnya, dan daftar tetap terlihat. Arah 4 menyembunyikan daftar di layar detail.
3. **Tetap rapi saat peran bertambah.** Menu vertikal per kelompok sub-peran tetap tertata walau satu akun memegang 3–7 sub-peran (PRD US-208 AC1). Tab atas arah 4 akan penuh.
4. **Pembeda jelas tetapi tetap satu keluarga.** Grafit + ungu berbeda hue dari teal-mint korporat, tanpa gradien hangat, ilustrasi, atau watermark korporat. Kerangkanya tetap kepala + navigasi samping seperti permintaan awal owner ("mirip web korporat").

Yang bisa diambil dari arah 4 ke arah 3 tanpa merusak arahnya: batang sebaran "17 pekerjaan menunggu" di hero Beranda, cincin umur sebagai pengganti batang umur, dan baris "Berikutnya: <nama>" di kaki panel keputusan.

### Penanda identitas Back Office dibanding web korporat

| Penanda | Web korporat (sekarang) | Arah 3 Aurora | Arah 4 Cakrawala |
|---|---|---|---|
| Struktur | Kepala + sidebar teal gelap menempel di tepi | Sidebar **grafit mengambang** (kartu terpisah dari tepi), tanpa kepala gelap | **Tanpa sidebar**: tab di pita atas, lembar kerja menumpuk di pita |
| Warna kerangka | Teal gelap #0A3431 / #0D403C | Grafit #0C0F16 + pendar ungu/teal | Kobalt #0A1638 → #11296B → #0A4366 |
| Aksen | Mint #6FD9C0 | **Ungu** #B1A5FF (area gelap) / #5B45D9 (area terang) | **Biru langit** #7AD7FF (area gelap) / kobalt #2448C9 (area terang) |
| Label eksplisit | "Member Area HR" | **BACK OFFICE** ungu di bawah nama merek; pil BACK OFFICE di kartu masuk | Pil **BACK OFFICE** biru langit di setiap layar; strip "BACK OFFICE · STAF INTERNAL" di kartu masuk |
| Identitas pengguna | Nama perusahaan + nama HR | Kartu "Akun staf": email + chip sub-peran | Avatar + email + sub-peran di pita; chip sub-peran di Beranda |
| Isi | Gradien hangat mint-peach, hero berilustrasi, watermark logo | Kanvas dingin, tanpa ilustrasi, tanpa watermark; hero gelap hanya di Beranda | Kanvas dingin, tanpa ilustrasi, tanpa watermark; judul di pita gelap |
| Bentuk | Tombol dan navigasi berbentuk pil penuh | Tombol bersudut 10 px, chip 6–7 px | Tombol dan tab bersudut 10 px |
| Halaman masuk | Terbelah: foto tim HR + daftar manfaat | Latar aurora berkisi, judul besar, kartu bertepi gradien | Pita kobalt penuh dengan garis arus, kartu tengah ber-strip |

### Sumber angka di Beranda (sudah ada di API atau perlu backend)

Di mockup, angka yang belum ada sumbernya diberi tanda bergaris putus **"perlu API"**.

| Angka di Beranda / menu | Sumber | Status |
|---|---|---|
| Jumlah menunggu Verifikasi identitas (12), juga angka di menu | `GET /backoffice/v1/identity-verifications`, paginasi kursor (`limit` 20, `has_more`, tanpa total) `[DOK: openapi/backoffice.json QueueData]` | **Ada sampai 20.** Di atas 20 tampil "20+". Total pasti **perlu API** (field total atau endpoint hitungan) |
| Terlama menunggu (6 j 19 m), KTP 9 · KK 3 | Item pertama antrean (urut terlama, `submitted_at`) dan `document_type` per item | Terlama **ada**. Pecahan KTP/KK ada selama ≤20, selebihnya perlu API |
| Verifikasi perusahaan (2, terlama 1 hari 3 j) | `GET /backoffice/v1/corporate-verifications` (kursor, `submitted_at`) | Sama dengan baris pertama |
| Pemulihan akses HR (1, terlama) | `GET /backoffice/v1/corporate-access-recovery-requests` (kursor, `created_at`, `corporate_legal_name`, `requester_email_masked`) | Sama dengan baris pertama |
| Persetujuan Keuangan (2, "1 diajukan oleh Anda") | `GET /backoffice/v1/finance-approvals`: daftar tanpa paginasi, `requested_by_me`, `requested_at` | **Ada** |
| Mutasi menunggu keputusan, sisa belum dialokasikan, perlu tindak lanjut | `GET /backoffice/v1/bank-statement-summary` (`pending_count`, `unallocated_idr`, `follow_up_count`) | **Ada** |
| Batang alokasi di tabel mutasi | `amount_idr`, `allocated_idr`, `unallocated_idr`, `allocation_state` per mutasi | **Ada** |
| "Mulai dari yang paling lama" (arah 3) / pengajuan terlama per kartu (arah 4) | Item pertama tiap antrean di atas, digabung di frontend | **Ada** (tanpa backend) |
| "Data diperbarui 14.20 WIB" | Jam browser saat data terakhir dimuat | **Ada** (frontend) |
| "3 diputuskan sesi ini" | Penghitung di browser selama sesi | **Ada** (frontend, hilang saat muat ulang) |
| Invoice lewat jatuh tempo (3) | `GET /backoffice/v1/corporate-invoices` tidak punya filter status maupun ringkasan | **Perlu API** |
| Keputusan Anda 7 hari (46, grafik) | Tidak ada endpoint. Audit log memuat keputusan, tetapi menu Audit log hanya untuk Auditor dan Super Admin `[DOK: web/backoffice/src/lib/navigasi.ts]` | **Perlu API** |

Kalau owner belum ingin menambah backend, Beranda tetap utuh tanpa dua kartu bertanda "perlu API", dan angka antrean di atas 20 tampil "20+".

### Perilaku baru di arah 3/4 (perlu persetujuan, semuanya di frontend)

Butir dari putaran 1 tetap berlaku: pintasan J/K/Enter/A/R, buka pengajuan berikutnya otomatis, angka antrean di menu, dan jam WIB. Tambahannya:
- Kotak "Cari atau lompat ke…" (Ctrl K) untuk melompat ke menu atau mencari pengajuan. Lingkup pencariannya perlu diputuskan, karena pencarian lintas antrean bisa memerlukan API.
- Alat penampil foto: perbesar, putar, layar penuh. Pembukaan foto tetap tercatat di audit log seperti sekarang.
- Progres sesi ("3 diputuskan sesi ini") dan baris "Berikutnya: <nama>".
- Beranda staf baru. Saat ini Beranda hanya berisi "Pilih menu di samping untuk memulai." `[DOK: web/backoffice/src/app/(terautentikasi)/page.tsx]`.
- Tombol aksi baris tampil saat hover atau terpilih (arah 3). Baris tetap bisa diklik dan difokus lewat keyboard, jadi aksi tidak tersembunyi bagi pengguna keyboard.

### Kontras putaran 2

`kontras.txt` di putaran 2 **112 pasangan, 0 gagal**: arah 3 35 pasangan, arah 4 21, sisanya arah 1, arah 2, dan bersama (sejak arah 4 hijau ditambah: 145 pasangan, 0 gagal). Untuk latar bergradien, pendar, atau kaca, yang diperiksa adalah **warna komposit terburuk di bawah teks** (`--c-bo3-glow-min`, `--c-bo3-hero-min`, `--c-bo3-kaca-hero`, `--c-bo3-chip-min`, `--c-bo4-pita-min`). Warna itu dihitung dari warna dasar ditambah lapisan transparan paling pekat dan hanya dipakai untuk pemeriksaan.

| Pasangan terendah | Rasio |
|---|---|
| A3-17 ikon ungu di ubin kaca hero (non-teks) | 3,46 |
| A4-20 batang alokasi teal di jalurnya (non-teks) | 3,60 |
| A3-33 batang alokasi teal di jalurnya (non-teks) | 3,94 |
| A3-16 teks sekunder di ubin kaca hero | 4,80 |
| A3-27 teks sekunder di baris terpilih arah 3 | 4,94 |
| A4-13 teks sekunder di baris terpilih arah 4 | 4,99 |

Catatan: batang sebaran warna-warni di Beranda arah 4 bersifat dekoratif karena setiap angkanya tertulis di legenda. Tombol teal "Catat mutasi" di pita kobalt arah 4 dikenali dari labelnya; kalau arah 4 dipilih, sebaiknya tombol itu diberi tepi terang 1 px.

### Perkiraan implementasi (arah 3)

Backend **tidak wajib**. Hanya dua kartu Beranda dan total antrean di atas 20 yang butuh API baru (lihat tabel sumber angka). Frontend kira-kira 2,5 paket:
1. Token `--c-bo3-*`, font, kerangka mengambang, halaman status, serta gaya tabel dan kartu.
2. Beranda staf (agregasi endpoint yang sudah ada, per sub-peran) dan penampil foto.
3. Tema Keycloak realm `admin`. Ini **modul T1**: wajib review penuh + security, dan pesan galat seragam US-103 AC2 tidak boleh berubah.

Pembagian berkasnya sama dengan tabel "Perkiraan implementasi (arah 1)" di putaran 1.

### Pertanyaan terbuka untuk owner (putaran 2)

1. Arah mana yang dipakai: **Arah 3 Aurora** (rekomendasi) atau **Arah 4 Cakrawala**?
2. Beranda staf: **pakai Beranda baru** (angka antrean dan Keuangan) atau **tetap sederhana** seperti sekarang?
3. Dua kartu yang butuh backend ("Invoice lewat jatuh tempo", "Keputusan Anda 7 hari") dan total antrean di atas 20: **tambah API** (task backend baru) atau **tanpa kartu itu dulu** (angka di atas 20 tampil "20+")?
4. Perilaku baru, pilih yang mau dipakai: Ctrl K cari/lompat, alat foto (perbesar/putar/layar penuh), progres sesi + "Berikutnya", pintasan keyboard, buka pengajuan berikutnya otomatis. Atau **semua ditunda**, restyle saja dulu?
5. Kalau memilih arah 3: ambil juga **batang sebaran** dan **"Berikutnya: <nama>"** dari arah 4? **Ya** / **Tidak**.
6. Kalimat "HR perusahaan? Halaman ini bukan untuk Anda." di halaman masuk tetap ditampilkan? **Ya** / **Tidak**.

## Putaran 1 (ditolak owner, Telegram 2026-12-08 05:28 UTC)

Catatan putaran 1 di bawah ini disimpan apa adanya sebagai riwayat.

### Yang sama dengan web korporat (satu keluarga merek)

- Instrument Sans untuk judul dan nama merek. Isi tetap memakai font sistem.
- Logo, teal merek `primary` #087F78 / `primaryStrong` #065F59 untuk tombol utama, tautan, dan pilihan. Nada badge status juga sama (DG §5.6).
- Kerangka kepala + navigasi samping, bilah kiri 4 px pada menu aktif, badge dan chip berbentuk pil, panel bersudut membulat.
- Semua token dasar dipakai apa adanya. Warna baru hanya ditambahkan untuk kerangka (`--c-bo1-*` / `--c-bo2-*`).

### Penanda pembeda (lebih dari dua di tiap arah)

| Penanda | Web korporat (sekarang) | Arah 1 "Konsol malam" | Arah 2 "Meja kerja terang" |
|---|---|---|---|
| Warna kerangka | Teal gelap #0A3431 / #0D403C | **Biru malam** #111C31 / #17243D | **Putih**, dengan pita sistem abu-biru #2E3B4E di paling atas |
| Aksen | Mint #6FD9C0 | **Amber** #F4B740 (garis bawah kepala, bilah menu aktif, angka antrean) | Teal merek (bilah menu aktif); pita gelap sebagai penanda |
| Label eksplisit | "Member Area HR" | Pil amber **BACK OFFICE** di kepala dan di halaman masuk | Pita **BACK OFFICE · Staf internal** selalu tampil di atas semua layar, termasuk halaman masuk |
| Kartu di sidebar | Nama perusahaan | **Masuk sebagai: <sub-peran>** | Judul **Menu <sub-peran>** + chip peran berwarna di kepala (Verifikator biru, Keuangan amber, memakai palet kategori yang sudah lulus kontras) |
| Halaman masuk | Terbelah dua: foto tim HR + daftar manfaat | Satu kartu di **latar biru malam berkisi**, indikator langkah 1/2, tanpa foto | **"Kartu staf"** (pita gelap bertali di atas kartu) di latar abu, tanpa foto |
| Gaya isi | Hangat, lega: gradien mint-peach tebal, hero berilustrasi, baris tabel 60 px | **Padat**: abu dingin rata, judul 22 px sebaris dengan hitungan, baris 44 px, kepala tabel huruf kapital | **Sedang**: abu netral rata, judul 26 px, baris 48 px, ringkasan dalam kartu |
| Watermark | Logo, kanan bawah setiap halaman | **Tidak ada** | **Tidak ada** |
| Detail/keputusan | (tidak ada padanan) | **Master-detail**: daftar antrean ringkas di kiri, panel keputusan di kanan (pola `.bo-verif` 3fr/2fr yang sudah ada) | **Laci kanan** di atas tabel yang diredupkan |

Kalimat di bawah kartu masuk ("HR perusahaan? Halaman ini bukan untuk Anda. Member Area HR memakai halaman masuk tersendiri.") sengaja tidak menyebut alamat Member Area HR, karena domain produksinya belum ada di dokumen `[TIDAK DIKETAHUI]`.

### Kontras

`kontras.txt`: **56 pasangan, 0 gagal**. Teks minimal 4,5:1 (SC 1.4.3; teks tebal kecil tidak diberi keringanan teks besar), non-teks minimal 3:1 (SC 1.4.11). Nilai warna dibaca langsung dari `tokens.css` dan blok `:root` mockup, memakai fungsi `bacaWarna`/`rasioKontras` dari `web/packages/ui/scripts/kontras.mjs`.

| Pasangan terendah | Rasio |
|---|---|
| Batas isian `border-control` di putih (non-teks, token yang sudah ada) | 3,63 |
| A2-09 bilah menu aktif teal di `bo2-aktif` (non-teks) | 3,98 |
| A1-22 bilah baris terpilih teal di `bo1-pilih` (non-teks) | 4,25 |
| A1-21 teks sekunder di kepala tabel arah 1 | 4,63 |
| Badge sukses (token yang sudah ada) | 4,68 |
| A1-10 label BACK OFFICE (#111C31 di amber #F4B740) | 9,47 |

Amber arah 1 hanya dipakai di kerangka. Di isi, nada peringatan tetap memakai `warning` cokelat di atas `warning-bg` krem, jadi amber kerangka tidak terbaca sebagai status.

### Perbandingan dan rekomendasi

| Kriteria (sudut pandang staf) | Arah 1 Konsol malam | Arah 2 Meja kerja terang |
|---|---|---|
| Langsung tahu "ini Back Office, bukan korporat" | Sangat jelas: biru malam + amber berbeda hue dari teal korporat. Pil BACK OFFICE ada di setiap layar | Jelas: kerangka putih kebalikan korporat. Pita BACK OFFICE ada di setiap layar |
| Masih terasa "mirip korporat" seperti permintaan owner | Ya: struktur kepala + sidebar gelap sama persis, hanya warna yang berganti | Sedang: struktur sama, tapi kerangka terang terasa seperti aplikasi lain |
| Memindai antrean dan tabel panjang | Terbaik: baris 44 px, sekitar 10 baris tanpa gulir di 1440×900, kepala tabel kapital | Baik: baris 48 px, sekitar 8 baris |
| Klik per keputusan | Paling sedikit: daftar dan panel tampil berdampingan, pindah pengajuan tanpa kembali ke daftar | Sedikit: laci membuka di atas tabel, tetapi tabel di belakangnya tidak bisa diklik selama laci terbuka |
| Kelelahan mata dalam kerja seharian | Kerangka gelap mengurangi silau di tepi layar, isi tetap terang | Seluruh layar terang. Nyaman di ruangan terang |
| Staf yang punya beberapa peran | Kartu "Masuk sebagai" (bisa memuat beberapa peran) | Lebih kuat: chip peran berwarna di kepala |
| Biaya implementasi | Lebih kecil: pola master-detail `.bo-verif`/`.bo-dua` sudah ada | Lebih besar: laci adalah pola baru (perangkap fokus, Esc, kembali ke baris asal) |

**Rekomendasi: Arah 1 "Konsol malam".** Alasannya dari sisi staf:
1. Arah 1 paling jelas berbeda tetapi tetap "mirip korporat". Staf yang juga pernah melihat Member Area HR (misalnya saat pemulihan akses HR) langsung mengenali warna biru malam dan amber dengan tulisan BACK OFFICE, tanpa kehilangan rasa satu merek.
2. Kerja staf berupa antrean dan tabel berulang. Baris padat dan master-detail mengurangi gulir dan bolak-balik daftar ke detail.
3. Implementasinya paling murah karena memakai ulang pola tata letak yang sudah ada.

Fitur yang bisa diambil dari arah 2 ke arah 1 tanpa merusak arahnya: chip peran berwarna di kepala, dan pita sistem tipis di halaman masuk.

### Perilaku baru di mockup (perlu persetujuan, bukan sekadar gaya)

Butir berikut menambah perilaku. Semuanya hanya di frontend dan bisa dipisah dari restyle:
- Pintasan keyboard (J/K pindah baris, Enter buka, A setujui, R fokus ke alasan), arah 1.
- "Buka pengajuan berikutnya setelah memutuskan" (aktif bawaan di mockup).
- Angka antrean di menu selain Persetujuan Keuangan, juga hitungan per filter (KTP 9, KK 3). Apakah endpoint daftar yang ada sudah mengembalikan total `[TIDAK DIKETAHUI]` (dicek saat implementasi). Kalau belum, angka ini ditunda dan backend tidak diubah.
- Jam WIB di kepala (DG: backoffice dalam WIB, KEPUTUSAN-171).
- Kepala hanya menampilkan email dan sub-peran, karena profil `GET /backoffice/v1/me` hanya berisi email dan sub-peran `[DOK: KerangkaBackoffice.tsx]`. Nama tampilan tidak dipakai supaya tidak perlu backend.

### Perkiraan implementasi (arah 1)

Backend: **tidak perlu**. Satu catatan: angka antrean di menu bergantung pada data yang sudah ada (lihat di atas).

| Bagian | Berkas | Catatan |
|---|---|---|
| Token | `web/packages/ui/src/tokens.css` (+ ±12 baris `--c-bo-*`), `web/packages/ui/scripts/kontras.mjs` (pasangan A1-01–A1-23 dipindah dari `kontras.txt`) | Pola sama dengan `--c-kp-*` |
| Font | `web/backoffice/src/app/font.ts`, `fonts/InstrumentSans-wght.woff2` + `OFL-InstrumentSans.txt` (salinan byte-identik dari korporat, SRC-1000 sudah tercatat) | Bukan dependensi baru |
| Kerangka | `web/backoffice/src/app/layout.tsx`, `backoffice.css` (kerangka + kepadatan tabel), `komponen/KerangkaBackoffice.tsx` (label, kartu peran, avatar, jam), `komponen/NavSamping.tsx` (ikon, angka), `lib/navigasi.ts` (kunci ikon per menu) | Urutan dan aturan menu per sub-peran tidak berubah |
| Halaman | Gaya halaman antrean/detail/tabel lewat kelas `.bo-*` yang sudah ada. Penyesuaian markup kecil di `PanelVerifikasi`, `DaftarMutasi`, dan panel lain yang memakai `.bo-ringkas` (ringkasan sebaris) | Sekitar 10–14 komponen tersentuh ringan |
| Halaman status | `(publik)/masuk-gagal`, `akun-nonaktif`, `sesi-berakhir`, `not-found.tsx`, `error.tsx`, `global-error.tsx` | Memakai gaya halaman masuk |
| Halaman masuk | `infra/keycloak/themes/ruang-sehat/login/` (`login.ftl`, `login-otp.ftl`, `resources/css/ruang-sehat.css`, `messages_id.properties`, font) | **Modul T1** (konfigurasi realm Keycloak): wajib review penuh + security, `keycloak_check.py` hijau. Salinan `tokens.css` di tema harus tetap identik. Pesan galat seragam US-103 AC2 tidak boleh berubah. Tema ini hanya dipakai realm `admin` `[DOK: realms/*.json]` |
| Test | `komponen.test.tsx` (kerangka), test komponen yang menyentuh markup, `web/e2e/backoffice-mutasi.spec.ts` (selektor), cuplikan visual | Tanpa test baru untuk logika bisnis |
| Dokumen | DG `docs/06-design-guideline.md` §3.4c baru + versi 1.7, KEPUTUSAN di decision-log | |

Kira-kira 2 paket kerja: (1) token, font, kerangka, halaman status, dan gaya tabel di web backoffice; (2) tema Keycloak realm `admin` (T1, review terpisah). Arah 2 menambah satu komponen laci baru (dialog non-modal/modal, perangkap fokus) di `@rs/ui` atau backoffice, kira-kira setengah paket lagi.

### Pertanyaan terbuka untuk owner

1. Arah mana yang dipakai: **Arah 1 Konsol malam** (rekomendasi) atau **Arah 2 Meja kerja terang**?
2. Chip peran berwarna dari arah 2 ikut dibawa ke arah 1? **Ya** / **Tidak**.
3. Perilaku baru, pilih yang mau dipakai: pintasan keyboard, buka pengajuan berikutnya otomatis, angka antrean di menu (kalau datanya sudah ada). Atau **semua ditunda**, restyle saja dulu?
4. Kalimat penunjuk di halaman masuk ("HR perusahaan? Halaman ini bukan untuk Anda.") ditampilkan? **Ya** / **Tidak**. Kalau ya, perlu menyebut alamat Member Area HR? Alamat produksinya belum ada di dokumen.
5. Watermark tidak dipakai di Back Office (pembeda dari korporat). **Setuju** / **Ingin watermark lain**.
