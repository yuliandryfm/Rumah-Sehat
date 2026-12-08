# Redesign Back Office: dua arah desain (2026-12-08)

Status: **usulan desain, belum disetujui owner**. Tidak ada kode produksi, token, atau tema Keycloak yang diubah.

Permintaan owner (Telegram 2026-12-08 01:38 UTC): "saya juga mau redesign back office, mulai dari login hingga setelahnya. konsepnya mirip web korporat, tetapi haru ada yg beda biar tidak membingungkan" `[USER]`.

Artinya: halaman masuk sampai semua halaman sesudah masuk didesain ulang. Rasanya harus satu keluarga dengan web korporat hasil restyle ed2d6c2 (kepala dan sidebar arah A "Korporat tegas", isi arah B "Hangat modern", watermark kanan bawah, `[DOK: 06-design-guideline.md §3.4b]`). Bedanya harus terlihat sekilas, supaya staf Ruang Sehat dan HR perusahaan tidak tertukar aplikasi.

## Isi folder

| Berkas | Isi |
|---|---|
| `arah-1/arah-1.html` | Mockup arah 1 "Konsol malam" (empat layar lewat hash: `#masuk`, `#antrean`, `#detail`, `#mutasi`) |
| `arah-2/arah-2.html` | Mockup arah 2 "Meja kerja terang" (layar yang sama) |
| `arah-N/0X-<layar>-desktop.png`, `-ponsel.png` | Cuplikan Playwright, lebar 1440 dan 390, halaman penuh |
| `bersama.css`, `bersama.js` | Dasar mockup bersama: memuat token produksi asli `web/packages/ui/src/tokens.css`, Instrument Sans dari berkas woff2 korporat yang sama, sprite ikon, pemilih layar |
| `cuplikan.mjs` | Pembuat cuplikan (image resmi Playwright v1.65.2 yang sama dengan `scripts/e2e-korporat.sh`, tanpa jaringan, tanpa dependensi baru) |
| `kontras.mjs`, `kontras.txt` | Pemeriksaan kontras WCAG: 56 pasangan, 0 gagal |

Cara membuat ulang (dari akar repo):

```
node docs/design/backoffice-2026-12/kontras.mjs
docker run --rm --network none --user "$(id -u):$(id -g)" -e HOME=/tmp \
  -v "$PWD:/w" -v "$(realpath web/node_modules/.pnpm/playwright-core@1.65.2/node_modules/playwright-core):/pw:ro" \
  -w /w mcr.microsoft.com/playwright@sha256:d25b33f3d4d72b7cdc149823ebe8ced8df5d9cd2ceb543cfc92e1bfac071d2e5 \
  node docs/design/backoffice-2026-12/cuplikan.mjs
```

Layar yang dicuplik untuk tiap arah:
1. Halaman masuk (tema Keycloak realm `admin`). Arah 1 memperlihatkan langkah 1 (email dan password), arah 2 langkah 2 (kode autentikator, TOTP 30 detik `[DOK: infra/keycloak/realms/admin.json]`). Kedua langkah memakai gaya yang sama di arahnya masing-masing.
2. Kerangka (kepala + sidebar menu peran Verifikator) di Antrean verifikasi identitas.
3. Panel detail dan keputusan (Setujui/Tolak, alasan, keterangan) untuk pengajuan KK anak.
4. Tabel keuangan Mutasi bank dengan menu peran Keuangan.

Semua data sintetis: nama berakhiran "Contoh Datauji", NIK termasking `3171********0003`, email `@datauji.invalid`, perusahaan "PT ... Contoh Datauji". Label kolom, status mutasi, teks bantuan verifikasi, dan menu per sub-peran diambil dari kode yang berjalan (`PanelVerifikasi.tsx`, `DaftarMutasi.tsx`, `lib/navigasi.ts`) `[DOK]`.

## Yang sama dengan web korporat (satu keluarga merek)

- Instrument Sans untuk judul dan nama merek. Isi tetap memakai font sistem.
- Logo, teal merek `primary` #087F78 / `primaryStrong` #065F59 untuk tombol utama, tautan, dan pilihan. Nada badge status juga sama (DG §5.6).
- Kerangka kepala + navigasi samping, bilah kiri 4 px pada menu aktif, badge dan chip berbentuk pil, panel bersudut membulat.
- Semua token dasar dipakai apa adanya. Warna baru hanya ditambahkan untuk kerangka (`--c-bo1-*` / `--c-bo2-*`).

## Penanda pembeda (lebih dari dua di tiap arah)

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

## Kontras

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

## Perbandingan dan rekomendasi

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

## Perilaku baru di mockup (perlu persetujuan, bukan sekadar gaya)

Butir berikut menambah perilaku. Semuanya hanya di frontend dan bisa dipisah dari restyle:
- Pintasan keyboard (J/K pindah baris, Enter buka, A setujui, R fokus ke alasan), arah 1.
- "Buka pengajuan berikutnya setelah memutuskan" (aktif bawaan di mockup).
- Angka antrean di menu selain Persetujuan Keuangan, juga hitungan per filter (KTP 9, KK 3). Apakah endpoint daftar yang ada sudah mengembalikan total `[TIDAK DIKETAHUI]` (dicek saat implementasi). Kalau belum, angka ini ditunda dan backend tidak diubah.
- Jam WIB di kepala (DG: backoffice dalam WIB, KEPUTUSAN-171).
- Kepala hanya menampilkan email dan sub-peran, karena profil `GET /backoffice/v1/me` hanya berisi email dan sub-peran `[DOK: KerangkaBackoffice.tsx]`. Nama tampilan tidak dipakai supaya tidak perlu backend.

## Perkiraan implementasi (arah 1)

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

## Pertanyaan terbuka untuk owner

1. Arah mana yang dipakai: **Arah 1 Konsol malam** (rekomendasi) atau **Arah 2 Meja kerja terang**?
2. Chip peran berwarna dari arah 2 ikut dibawa ke arah 1? **Ya** / **Tidak**.
3. Perilaku baru, pilih yang mau dipakai: pintasan keyboard, buka pengajuan berikutnya otomatis, angka antrean di menu (kalau datanya sudah ada). Atau **semua ditunda**, restyle saja dulu?
4. Kalimat penunjuk di halaman masuk ("HR perusahaan? Halaman ini bukan untuk Anda.") ditampilkan? **Ya** / **Tidak**. Kalau ya, perlu menyebut alamat Member Area HR? Alamat produksinya belum ada di dokumen.
5. Watermark tidak dipakai di Back Office (pembeda dari korporat). **Setuju** / **Ingin watermark lain**.
