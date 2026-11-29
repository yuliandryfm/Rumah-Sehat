import type { GambarKartu, NamaIkonLayanan } from "./struktur.ts";

/**
 * Foto statis situs (TD-69, KEPUTUSAN-481): 13 foto dari paket desain Stitch yang diserahkan user (`[USER]`
 * Telegram 2026-11-28 16:34 "foto stitch ada di file tersebut, eksekusi ya"; sudah dinyatakan hasil generate dan
 * bebas lisensi). Berkas WebP 1200 px (kualitas 80) di `web/situs/public/foto/`, disajikan dari origin situs
 * sehingga CSP `img-src 'self'` tetap cukup. Tempat dan teks alternatif mengikuti desain Stitch; setiap pemakaian
 * tetap melewati `fotoLokalDiizinkan` dan wajib beralt (lihat `komponen/FotoStatis.tsx` dan `PanelKartu.tsx`).
 * Foto vaksinasi memuat papan meja berteks nama perusahaan fiktif ("PT. SINERGI MAJU", TD-73 butir 8); berkas tidak
 * diubah.
 *
 * Tidak ada foto statis untuk artikel: gambar artikel hanya dari kolom gambar CMS (konten artikel, `adaGambar`),
 * tidak pernah dipetakan lewat judul atau kata kunci di kode (arahan koordinator, tinjauan T1 CR-043).
 */

const foto = (nama: string, alt: string, lebar: number, tinggi: number): GambarKartu => ({ src: `/foto/${nama}.webp`, alt, lebar, tinggi });

const KARTU = (nama: string, alt: string): GambarKartu => foto(nama, alt, 1200, 670);

/** Foto kartu layanan per ikon (halaman Layanan dan detail layanan). */
export const FOTO_LAYANAN: Readonly<Partial<Record<NamaIkonLayanan, GambarKartu>>> = {
  konsultasi: KARTU("layanan-konsultasi-dokter", "Dokter melayani konsultasi video online dengan pasien"),
  psikolog: KARTU("layanan-konsultasi-psikolog", "Psikolog mendampingi sesi konseling privat secara online"),
  klinik: KARTU("layanan-pendaftaran-klinik", "Admin klinik menyambut pasien yang mendaftar lewat aplikasi"),
  lab: KARTU("layanan-pendaftaran-lab", "Perawat dan analis laboratorium memeriksa sampel diagnostik"),
  biaya: KARTU("layanan-informasi-biaya-mcu-lab", "Admin klinik menjelaskan rincian biaya MCU dan lab kepada pasien"),
  "home-visit": KARTU("layanan-home-visit", "Perawat memberikan layanan pemeriksaan home visit di rumah pasien"),
  belanja: KARTU("layanan-belanja-produk-kesehatan-layanan", "Pelanggan menerima paket vitamin dan produk kesehatan di rumah"),
  korporat: KARTU("untuk-perusahaan-vaksinasi-mcu-massal", "Tim karyawan perusahaan mengikuti program vaksinasi dan MCU massal"),
};

/** Penggeser layanan Beranda: sama dengan halaman Layanan kecuali kartu belanja (foto varian Beranda, sesuai desain). */
export const FOTO_BERANDA_LAYANAN: Readonly<Partial<Record<NamaIkonLayanan, GambarKartu>>> = {
  ...FOTO_LAYANAN,
  belanja: KARTU("layanan-belanja-produk-kesehatan-beranda", "Apoteker menyerahkan paket vitamin dan produk kesehatan kepada pelanggan"),
};

/** Foto di luar kartu layanan. */
export const FOTO = {
  heroBeranda: foto("hero-beranda-konsultasi-dari-rumah", "Pasien berkonsultasi kesehatan dengan nyaman dari rumah menggunakan aplikasi Ruang Sehat", 1200, 896),
  korporatBeranda: foto("untuk-perusahaan-program-kesehatan-karyawan", "Tim karyawan perusahaan yang sehat dan produktif", 1200, 896),
  korporatHero: foto("untuk-perusahaan-program-kesehatan-karyawan", "Tim karyawan perusahaan mengikuti program kesehatan karyawan bersama Ruang Sehat", 1200, 896),
  korporatVaksinasi: foto("untuk-perusahaan-vaksinasi-mcu-massal", "Karyawan perusahaan mengikuti program vaksinasi dan MCU massal", 1200, 670),
  tentangKami: foto("tentang-kami-platform-penghubung-kesehatan", "Dokter dan pasien berkomunikasi melalui layanan kesehatan Ruang Sehat", 1200, 670),
  // Pengganti sementara (CR-046, KEPUTUSAN-520): foto khusus Tentang Kami foto kedua dan Rekanan belum ada; memakai ulang foto yang ada.
  tentangKamiStaf: foto("layanan-pendaftaran-klinik", "Petugas pendaftaran klinik melayani pasien yang mendaftar lewat aplikasi di meja pendaftaran", 1200, 670),
  rekananHero: foto("layanan-informasi-biaya-mcu-lab", "Petugas klinik menunjukkan rincian layanan di tablet kepada pasien di ruang pendaftaran", 1200, 670),
} as const satisfies Record<string, GambarKartu>;

/**
 * Galeri halaman Rekanan, urutan tampil. PENGGANTI SEMENTARA (CR-046, KEPUTUSAN-520, `[USER]` 2026-11-29 "A"):
 * foto rekanan yang sebenarnya belum ada, jadi memakai ulang foto layanan Stitch yang paling sesuai subjeknya.
 * Teks alternatif hanya menggambarkan isi foto, bukan menyebut rekanan tertentu. Ganti saat foto asli tiba (TD-69).
 */
export const FOTO_REKANAN: readonly GambarKartu[] = [
  foto("layanan-konsultasi-dokter", "Dokter berkonsultasi lewat video dengan pasien dari ruang praktik", 1200, 670),
  foto("layanan-pendaftaran-lab", "Perawat dan analis laboratorium memeriksa sampel diagnostik", 1200, 670),
  foto("layanan-belanja-produk-kesehatan-beranda", "Apoteker menyerahkan paket produk kesehatan kepada pelanggan di apotek", 1200, 670),
  foto("layanan-pendaftaran-klinik", "Petugas klinik berkoordinasi dengan pasien di meja pendaftaran", 1200, 670),
];
