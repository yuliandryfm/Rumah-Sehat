# Audit visual web korporat (`web/korporat`)

Tanggal: 2026-12-07. Persona: Senior UI/UX Designer (B2B SaaS) + Frontend Director. Hanya membaca; tidak ada berkas repo yang diubah.
Dasar: `docs/06-design-guideline.md` v1.5 (DG), `docs/design/brief-web-korporat.md` v0.2 (brief), `web/packages/ui/src/{tokens,ui}.css`, `web/korporat/src/**`, `infra/keycloak/themes/ruang-sehat-korporat/login/resources/css/korporat.css` (tema KC).
Commit yang dibaca: `2cb92e2` (branch `tahap-08-fase-1`).

## Diagnosis singkat

Tokennya sudah benar dan lulus kontras. Masalahnya ada di **lapisan komposisi**: tidak ada kerangka aplikasi yang jelas, tidak ada pola kepala halaman, lebar konten berbeda di setiap halaman, tabel masih "tabel HTML polos", dan formulir memakai kontrol bawaan peramban. Paket UI hanya punya 7 komponen (Button, TextField, Checkbox, Badge, Alert, Card, Skeleton). Komponen yang membuat aplikasi B2B terlihat matang belum ada: PageHeader, DataTable, Toolbar, EmptyState, Dialog, Stepper, RadioCard, Tabs, Pagination, dan ikon. Karena itu setiap halaman menyusun sendiri dari `<h1>`, `<dl>`, dan `<table>` mentah.

Ada juga patahan antara dua permukaan: halaman masuk (tema KC CR-044, desain user) memakai logo, foto, Instrument Sans/Alata, dan tata letak dua kolom. Begitu HR masuk, yang tampil adalah teks "Ruang Sehat · Member area" dan font sistem. Kesan "pemula" sebagian besar berasal dari lompatan ini.

## Temuan (urut dampak)

| # | Masalah | Bukti (file:baris) | Perbaikan |
| --- | --- | --- | --- |
| 1 | **Kerangka aplikasi tanpa identitas.** Kepala hanya berisi teks logo dan tombol Keluar, tanpa logo SVG, nama perusahaan, atau identitas HR. Tombol "Keluar" bergaris (secondary) menjadi elemen paling menonjol di layar | `KerangkaKorporat.tsx:29` (teks logo), `:16-19` (identitas belum ada, endpoint profil `[TIDAK DIKETAHUI]`), `FormKeluar.tsx:20` (Keluar = `variant="secondary"`), `korporat.css:24` | Sidebar 240 px: logo SVG proyek (sudah ada, `docs/design/aset/logo-ruang-sehat.svg`, dipakai tema KC), nama produk, blok perusahaan + badge status. Kepala 56 px: breadcrumb di kiri, avatar inisial + nama HR + "Keluar" sebagai tombol teks di kanan. Nama perusahaan/HR butuh endpoint profil (TD terkait F1-T108) |
| 2 | **Ukuran kerangka menyimpang dari DG §8.** Navigasi 220 px dan kepala 64 px, sedangkan DG menetapkan 240 px dan 56 px | `korporat.css:19` vs DG §8 baris "Web ≥ 1280 px" | Kembalikan ke 240/56 (patuh DG, tanpa persetujuan baru) |
| 3 | **Navigasi teks polos.** Tanpa ikon, jarak antar-item 2 px, dan item "segera hadir" tampil sebagai teks dalam kurung yang terlihat seperti salah ketik | `korporat.css:26-29`, `NavSamping.tsx:22-24` | Ikon 20 px + label, tinggi 40 px, jarak 4 px. Label "segera hadir" tetap ada (CR-039) tetapi dalam lencana kecil netral di kanan. Teks tidak berubah, hanya bentuknya. Ikon: DG §3.5 menyatakan sumber SVG `[TIDAK DIKETAHUI]`; tema KC sudah membawa Material Symbols berlisensi Apache 2.0 (`resources/img/LICENSE-material-symbols-apache-2.0.txt`), kandidat paling murah |
| 4 | **Lebar konten acak antar halaman.** Beranda 560, bagian 640, konfirmasi 520, detail 760, sedangkan tabel memakai lebar penuh. Di layar 1440 px, halaman Beranda/Tim HR menempel di kiri dengan ±700 px kosong di kanan | `korporat.css:48` (560), `:60` (640), `:67` (520), `:73` (760), `:30` (`kp-main` tanpa batas), `:63` (tabel penuh) | Satu kontainer isi `max-width: 1200px` dengan padding 32 px (DG §3.4 `space.8`). Formulir dibatasi kolom 720 px di dalamnya; tabel dan kepala halaman memakai lebar kontainer |
| 5 | **Tidak ada pola kepala halaman.** `<h1>` saja, tanpa kalimat penjelas atau aksi utama. Di Daftar Pesanan **tidak ada tombol "Buat pesanan"** | `DaftarPesanan.tsx:59-61`, `DaftarTagihan.tsx:60-62`, `KatalogKorporat.tsx:43-49`, `korporat.css:31,61` (`align-items:flex-start` membuat tombol sejajar atas, bukan sejajar judul) | Komponen PageHeader: breadcrumb (opsional), judul `type.titleLg` 24/32, satu kalimat `text.secondary`, dan aksi di kanan (maksimal satu tombol utama, DG §4), sejajar tengah terhadap blok judul |
| 6 | **Katalog praktis tidak terjangkau (bug IA, bukan sekadar visual).** Menu tidak memuat Katalog, dan satu-satunya tautan ke `/katalog` ada di keadaan kosong Daftar Pesanan. Setelah pesanan pertama dibuat, HR tidak punya jalan untuk memesan lagi. Beranda perusahaan Aktif mengarah ke "Undang rekan HR" | `navigasi.ts:16-26`, `DaftarPesanan.tsx:64-74` (satu-satunya `href="/katalog"`), `lib/beranda/model.ts:30` | Tombol utama "Buat pesanan" di kepala halaman Pesanan (dan sebagai langkah berikutnya di Beranda Aktif). Menu tetap lima item sesuai Q32, jadi tidak perlu persetujuan menu baru. Perubahan tujuan tombol Beranda perlu dicek terhadap KEPUTUSAN-430–433 |
| 7 | **Hierarki tipografi datar.** Di Beranda, `h1` "Beranda" dan `h2` judul status berukuran sama (24 px). Nama jenis paket di Katalog tampil sebagai `caption` 12 px abu-abu, padahal itu judul kelompok. Informasi harga wajib-baca memakai `bodySm` | `korporat.css:31` dan `:49` (keduanya `--t-title-lg`), `Beranda.tsx:61,78`; `KatalogKorporat.tsx:60` + `korporat.css:65` (caption = judul kelompok); `KatalogKorporat.tsx:46-49` | h1 `titleLg` 24, judul bagian `title` 18, judul kartu `subtitle` 16, isi `body` 14, metadata `bodySm` 13. Judul kelompok katalog dijadikan `<h2>` `title`. DG §3.3 melarang `caption` untuk info wajib-baca |
| 8 | **Tabel belum memenuhi DG §4 "Tabel (web)".** Kepala tanpa latar `bg.neutral`. Angka dan uang rata kiri tanpa angka tabular (DG §3.3). Tidak ada hover baris. Caption berisi kalimat teknis ("terbaru di atas"). Tabel harga di Detail Pesanan tanpa wadah, sementara tabel lain berwadah | `korporat.css:63-66`; `DaftarTagihan.tsx:103`, `DetailTagihan.tsx:179-181,190-204` (uang rata kiri); `DaftarPesanan.tsx:78` (caption); `DetailPesanan.tsx:111` dan `FormPesanan.tsx:231` (tanpa `kp-tabel-bungkus`) | Kepala `bg.neutral` + `bodySm` 600 `text.secondary` (K2 4,88). Baris ±52 px, hover `bg.neutral`. Kolom angka `text-align:right; font-variant-numeric: tabular-nums`. Kolom utama dua baris (judul + keterangan 13 px), misalnya paket + rekanan. Caption dijadikan `rs-sr-only` |
| 9 | **Tidak ada toolbar daftar** (cari, filter status, jumlah, paginasi); yang ada hanya "Muat lebih banyak". Brief KR-25/KR-27 meminta filter status, pencarian, dan paginasi | `DaftarPesanan.tsx:17-22` (TD-351), `:112-117`; `DaftarTagihan.tsx:119-125` | Tab status dengan jumlah, kotak cari, dan "Menampilkan 1–10 dari 24" + paginasi. Bergantung data server (TD-351) |
| 10 | **Keadaan kosong tidak konsisten dan tidak mengikuti DG §5.2** (lingkaran mint + ikon + judul + satu kalimat + satu aksi). Katalog kosong memakai Alert info. Tagihan kosong tanpa aksi. Pesanan kosong hanya `h2` + `p` | `KatalogKorporat.tsx:52-56`, `DaftarTagihan.tsx:69-74`, `DaftarPesanan.tsx:64-74` | Komponen EmptyState sesuai DG §5.2, di tengah wadah tabel |
| 11 | **Formulir pesan memakai kontrol bawaan peramban.** `<fieldset>` dengan garis bawaan, radio polos dengan spasi `{" "}`, dan kelas `kp-fieldset` yang sudah ada tidak dipakai. Tidak ada penanda langkah, padahal brief KR-22 memintanya | `FormPesanan.tsx:288-325`; `korporat.css:95` (tidak dipakai di sini) | RadioCard (judul + keterangan + batas `border.control`, terpilih: batas 2 px `primary` + titik) dan Stepper 4 langkah (lihat `mockup-wizard.html`) |
| 12 | **Tombol utama dinonaktifkan untuk validasi. Ini melanggar DG §4 / KEPUTUSAN-168** ("Tombol utama **tidak** dinonaktifkan untuk validasi isian"). "Konfirmasi pesanan" terkunci sampai kotak syarat dicentang. Tombol abu-abu dengan teks `border.control` terlihat rusak | `FormPesanan.tsx:266-276` | Tombol selalu aktif. Bila ditekan tanpa centang, tampil galat di kotak centang dan fokus pindah ke sana (DG §5.3) |
| 13 | **Konfirmasi destruktif dan formulir undangan disisipkan di alur halaman, bukan Dialog.** Panel "Nonaktifkan …?" muncul **di bawah tabel**, sehingga di daftar panjang tidak terlihat. Formulir undangan mendorong tabel ke bawah. Setiap baris memuat tombol bergaris penuh "Nonaktifkan" | `KelolaHr.tsx:258-273`, `:159-192`, `:235-243` | Dialog DG §4 (`elevation.3`, fokus masuk/kembali). Aksi baris berupa tombol teks atau menu "⋯" |
| 14 | **Halaman detail berupa satu kolom panjang tanpa kepala.** Judul = nama paket (nomor pesanan belum ada). Status ditulis "Status pesanan:" + badge di baris sendiri. "Kembali ke daftar" ada di **bawah** halaman. DG §8 meminta pola daftar + panel berdampingan di ≥ 1280 px | `DetailPesanan.tsx:51-55,84-88,176`; `DetailTagihan.tsx:110-119` | Kepala: breadcrumb di atas, judul + badge sebaris, aksi di kanan. Isi dua kolom: kiri ringkasan + linimasa, kanan kartu "Rincian harga" dan "Invoice" |
| 15 | **Ritme spasi seragam 12 px.** Jarak antar-bagian sama dengan jarak antar-baris, sehingga tidak ada pengelompokan visual | `korporat.css:48,60,91` (`gap: var(--s3)`), `:74` (h2 hanya `margin-top` 16) | Skala tiga tingkat: dalam grup 8–12, antar-grup 24, antar-bagian 32 (semuanya token `space.*`) |
| 16 | **Nada status tidak konsisten dengan brief.** Invoice "Terbit" memakai nada `warning`, sedangkan brief KR-27 mengusulkan `info`. DG §5.6 belum memuat status korporat. Tidak ditebak: perlu dicek ke KEPUTUSAN terkait | `lib/pesanan/model.ts:32` vs `brief-web-korporat.md` KR-27 | Tambahkan baris status korporat (pesanan/invoice/undangan) ke DG §5.6 setelah diputuskan |

## Kelemahan di guideline itu sendiri (usulan untuk user, **tidak** diterapkan diam-diam)

| # | Butir DG | Masalah | Usulan |
| --- | --- | --- | --- |
| G1 | §3.3 / KEPUTUSAN-164: font sistem untuk korporat | Halaman masuk korporat (CR-044, desain user) memakai Instrument Sans + Alata dan warna `#00645E` (`korporat.css` tema KC baris 25-45), sedangkan aplikasi memakai font sistem dan `#087F78` (`tokens.css:12,32`). HR melihat dua merek berbeda dalam satu sesi | **Pilihan A (rekomendasi):** web korporat memakai Instrument Sans (berkas woff2 sudah ada di repo, OFL) untuk judul saja; isi tetap font sistem. **B:** tetap font sistem dan menerima patahan. Mockup ini memakai B (patuh DG) |
| G2 | §3.1: badge info dan sukses sama-sama berlatar mint | "Terjadwal" (info) dan "Selesai/Lunas" (sukses) hampir tak terbedakan di tabel; perbedaannya hanya warna teks dan simbol | Latar sukses tersendiri (misalnya hijau sangat muda) dengan pasangan kontras baru di `pnpm kontras`. Mockup tetap memakai mint (patuh DG) |
| G3 | §3.4 `radius.xl` 16 untuk kartu | Cocok untuk ubin mobile. Di permukaan B2B padat, wadah tabel 16 px terasa "konsumer" | Token web `radius.lg` 12 untuk wadah tabel/panel data. Mockup tetap 16 (patuh DG) |
| G4 | §4 dan §8 belum mengatur pola kerangka B2B | Belum ada spesifikasi PageHeader, Toolbar, DataTable (kepadatan, kolom dua baris, aksi baris), Stepper, RadioCard, Dialog web, kontainer 1200 px | Tambahan komponen ke DG §4 (perluasan, bukan pengubahan nilai) |
| G5 | §3.5 ikon web `[TIDAK DIKETAHUI]` | Tanpa ikon, navigasi dan tombol terlihat mentah | Tetapkan Material Symbols (sudah berlisensi di tema KC) sebagai sumber ikon web |

## Konten baru di mockup yang belum punya dasar dokumen (perlu CR)

- **Kelompok peserta** (wizard langkah 3 dan menu Peserta): PRD/brief mengatur peserta **per pesanan lewat impor CSV/XLSX** (KR-30–KR-34), dan menu Peserta masih "segera hadir". Daftar peserta lintas pesanan dan kelompok adalah fitur baru, jadi perlu CR di `docs/backlog.md`, termasuk dampak privasi (ADR-028, BR-143).
- **Peserta dipilih sebelum invoice:** brief KR-22 memakai *jumlah* peserta saat memesan, dan peserta diimpor setelah pesanan dibuat. Wizard yang memilih orang di langkah 3 mengubah urutan alur itu.
- **Masking email/HP di daftar** (`budi.s***@contoh.co.id`, `0812****7788`) adalah usulan minimisasi (DG P4). DG §6 baru mengatur masking NIK dan rekening.
- Nomor pesanan di mockup (`PSN-…`) dan nomor invoice hanya contoh. Formatnya `[TIDAK DIKETAHUI]` (brief KR-24). Semua nama orang, perusahaan, rekanan, dan paket adalah data sintetis. Harga tidak ditampilkan karena belum ada harga nyata.

## Mockup

- `mockup-pesanan.html` / `.png`: kerangka + daftar pesanan.
- `mockup-wizard.html` / `.png`: buat pesanan, langkah 3 Peserta.
- `mockup-peserta.html` / `.png`: menu Peserta dengan panel kelompok.
- `mockup.css`: hanya nilai token DG §3 (warna, skala tipe, `space.*`, radius, elevation), font sistem, tanpa CDN.
- Render PNG 1440×900 (dan `*-penuh.png` satu halaman penuh) dengan image `mcr.microsoft.com/playwright:v1.65.2-noble@sha256:d25b33f3…71d2e5` (digest dari `scripts/e2e-korporat.sh:150`), `--network none`, `playwright-core` 1.65.2 dari `web/node_modules` di-mount baca-saja. Catatan render: di dalam image, `system-ui` jatuh ke WenQuanYi yang tidak punya huruf tebal. Khusus tangkapan layar, font diganti Liberation Sans (metrik setara Arial, anggota tumpukan DG §3.3). Di Windows/macOS HR, tampilannya memakai Segoe UI/SF sesuai tumpukan DG. Dalam penuh halaman, navigasi samping tampak berhenti di 900 px karena `position: sticky; height: 100vh` (perilaku normal di peramban).

## Pembaruan 2026-12-07: logo di kepala (permintaan user, Telegram 00:28 UTC "logo ruang sehat letakan di header")

- Kepala (56 px) dibuat selebar layar di ketiga mockup. Di kiri, selebar kolom navigasi 240 px, ada logo resmi `docs/design/aset/logo-ruang-sehat.svg`. Berkasnya disalin apa adanya ke `logo-ruang-sehat.svg` di folder ini (byte-identik, dicek dengan `cmp`, tidak digambar ulang), ditampilkan 32×32 sebagai `<img alt="">` dekoratif. Di sebelahnya ada teks "Ruang Sehat" (16/20, 700) dan di bawahnya "Member Area HR" (12/16, `text.secondary`). Pola ini sama dengan `web/situs/src/komponen/Logo.tsx`: lambang dekoratif, nama merek selalu berupa teks. Seluruh blok merek menjadi tautan ke Beranda dengan label aksesibel.
- Breadcrumb mulai sejajar tepi isi (x = 272 px). Avatar, nama HR, dan "Keluar" tetap di kanan. Navigasi samping kini dimulai di bawah kepala (kartu perusahaan di paling atas).
- Logo berada di atas latar putih, jadi varian putih (`logo-putih.svg` tema KC) tidak diperlukan. Varian itu dipakai bila kepala kelak berlatar gelap (`primaryStrong`).
- Untuk implementasi: temuan #1 diperbarui. `KerangkaKorporat.tsx:29` (teks "Ruang Sehat · Member area") diganti logo sebaris dari jalur `JALUR_LOGO` yang sudah ada di `web/situs`. Sebaiknya jalur ini dipindah ke `web/packages/ui` agar korporat dan situs memakai sumber yang sama (DG §3.5 menempatkan ikon/logo web di paket UI).

## Pembaruan 2026-12-07: mockup Beranda (permintaan user "desain beranda mana?", Telegram 00:53 UTC)

- `mockup-beranda.html` (+ `.png` 1440×900, `-penuh.png`): perusahaan **Aktif**. Isinya, dari atas:
  - sapaan + nama perusahaan + tanggal, dengan tombol utama "Buat pesanan";
  - alert peringatan untuk invoice lewat jatuh tempo (teks mengikuti KR-29, tanpa unggah bukti transfer);
  - empat ubin: Menunggu pembayaran, Lunas menunggu jadwal, Terjadwal (dengan jadwal terdekat), dan Peserta/kelompok bertanda **CR-051**;
  - "Pesanan terbaru" (5 baris) berdampingan dengan "Invoice perlu dibayar" (nomor, nada status, pesanan, jatuh tempo, total, dan total belum dibayar);
  - kartu Tim HR dengan tautan "Undang rekan HR";
  - catatan privasi (BR-143);
  - kotak "catatan sumber data" untuk tim.
- `mockup-beranda-belum-aktif.html` (+ `mockup-beranda-belum-aktif.png`, `-penuh.png`): perusahaan **Menunggu verifikasi**, keadaan "diperiksa".
  - Badge, judul, dua kalimat, dan tombol "Lihat status pemeriksaan" persis sama dengan `lib/beranda/model.ts` (KEPUTUSAN-431). Di sampingnya ada linimasa 4 tahap aktivasi ("3 dari 3 dokumen").
  - Tiga kartu "Setelah perusahaan aktif" berisi teks statis, ditambah catatan privasi.
  - Kartu perusahaan di navigasi samping berbadge "! Menunggu verifikasi". Menu Pesanan, Peserta, dan Tagihan berlencana "setelah aktif" (usulan; kode sekarang menampilkan tautan biasa, sedangkan API menjawab 403).
- Data yang benar-benar ada:
  - `GET /v1/corporate/orders` dan `GET /v1/corporate/invoices` hanya berbasis kursor (`cursor`, `limit`), **tanpa saringan status dan tanpa hitungan**. Ubin jumlah per status butuh endpoint ringkasan pesanan di server (TD-351) dan tidak boleh dihitung dari halaman pertama.
  - Invoice perlu dibayar bisa diturunkan dari daftar invoice, tetapi tetap perlu saringan status di server bila daftar melebihi satu halaman.
  - Jumlah HR dari `GET /v1/corporate/members`. Nama perusahaan dari `GET /v1/corporate/documents`.
  - Nama HR untuk sapaan belum ada endpoint-nya (F1-T108).
  - CR-051 tidak ditemukan di repo (`grep` di `docs/` kosong). Ubin Peserta hanya tampil bila CR-051 ada.
- **Bertentangan dengan keputusan user yang berlaku, perlu persetujuan ulang:**
  - KEPUTUSAN-431 (Beranda = satu kartu, satu tombol; "kartu angka … dihapus dari Beranda").
  - KEPUTUSAN-440 (`[USER]` CR-039 Q1 = A: Beranda Aktif memakai SATU tombol utama "Undang rekan HR"; opsi tombol kedua ditolak).
  - Arahan Q32 "sederhana dan memandu, bukan dasbor angka".
  - Mockup Aktif mengganti tombol utama menjadi "Buat pesanan", menambah ubin angka, dan menurunkan "Undang rekan HR" menjadi tautan teks. Keadaan belum aktif tetap patuh KEPUTUSAN-431.
