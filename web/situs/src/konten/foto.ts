import type { GambarKartu, NamaIkonLayanan } from "./struktur.ts";

/**
 * Foto statis situs (TD-69, KEPUTUSAN-481): 13 foto dari paket desain Stitch yang diserahkan user (`[USER]`
 * Telegram 2026-11-28 16:34 "foto stitch ada di file tersebut, eksekusi ya"; sudah dinyatakan hasil generate dan
 * bebas lisensi). Berkas WebP 1200 px (kualitas 80) di `web/situs/public/foto/`, disajikan dari origin situs
 * sehingga CSP `img-src 'self'` tetap cukup. Tempat dan teks alternatif mengikuti desain Stitch; setiap pemakaian
 * tetap melewati `fotoLokalDiizinkan` dan wajib beralt (lihat `komponen/FotoStatis.tsx` dan `PanelKartu.tsx`).
 * Foto vaksinasi memuat papan meja berteks nama perusahaan fiktif ("PT. SINERGI MAJU", TD-73 butir 8); berkas tidak
 * diubah.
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
  artikelPanduanKonsultasi: foto("artikel-panduan-konsultasi-online", "Panduan memilih konsultasi online atau datang ke klinik", 1200, 670),
} as const satisfies Record<string, GambarKartu>;

/**
 * Foto kartu artikel: hanya untuk artikel yang judulnya memang tentang panduan konsultasi online (pola yang sama
 * dengan `ikonUntukJudul`: kata kunci judul, bukan tebakan). Artikel lain, dan artikel yang punya gambar dari CMS,
 * tidak mendapat foto statis.
 */
export function fotoArtikelUntukJudul(judul: string): GambarKartu | null {
  return /konsultasi online/i.test(judul) ? FOTO.artikelPanduanKonsultasi : null;
}
