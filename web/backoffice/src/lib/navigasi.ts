/**
 * Navigasi backoffice menurut sub-peran admin Ruang Sehat (PRD §3.1 `[UP-18]`, ADR-012 butir 1).
 * Menu hanya kemudahan tampilan: otorisasi data tetap di API Rust (ADR-012), jadi menyembunyikan menu
 * bukan kontrol akses.
 */
export const SUB_PERAN = [
  "Super Admin",
  "Verifikator",
  "Layanan Pelanggan",
  "Keuangan",
  "Konten",
  "Auditor",
  "Petugas PDP",
] as const;

export type SubPeran = (typeof SUB_PERAN)[number];

export interface ItemNav {
  readonly href: string;
  readonly label: string;
  /** Sub-peran yang melihat menu ini; `"semua"` untuk setiap admin yang sudah masuk. */
  readonly untuk: "semua" | readonly SubPeran[];
  /**
   * Label tab pendek (CR-055, arah 4 hijau) untuk ponsel dan saat tab banyak. Selalu bagian dari `label` (huruf besar/
   * kecil diabaikan), supaya nama aksesibel (= `label`) memuat teks yang terlihat (WCAG 2.5.3). Tanpa nilai = `label`.
   */
  readonly labelPendek?: string;
}

/**
 * Daftar menu (Beranda dan Konten/CMS, F1-T95): menu fitur (misalnya antrean Verifikator, F1-T64) ditambahkan oleh task
 * fiturnya bersama halamannya, supaya tidak ada tautan ke halaman yang belum ada.
 */
export const ITEM_NAV: readonly ItemNav[] = [
  { href: "/", label: "Beranda", untuk: "semua" },
  { href: "/konten", label: "Konten", untuk: ["Konten"] },
  { href: "/verifikasi", label: "Verifikasi identitas", labelPendek: "Identitas", untuk: ["Verifikator"] },
  { href: "/verifikasi-perusahaan", label: "Verifikasi perusahaan", labelPendek: "Perusahaan", untuk: ["Verifikator"] },
  { href: "/perusahaan", label: "Daftar perusahaan", untuk: ["Verifikator"] },
  { href: "/perubahan-data-perusahaan", label: "Perubahan data perusahaan", labelPendek: "Perubahan data", untuk: ["Verifikator"] },
  { href: "/audit-log", label: "Audit log", untuk: ["Auditor", "Super Admin"] },
  { href: "/keluhan", label: "Keluhan pasien", labelPendek: "Keluhan", untuk: ["Layanan Pelanggan"] },
  { href: "/pesanan-korporat", label: "Pesanan korporat", labelPendek: "Pesanan", untuk: ["Layanan Pelanggan"] },
  { href: "/pemulihan-akses", label: "Pemulihan akses HR", labelPendek: "Pemulihan", untuk: ["Layanan Pelanggan", "Verifikator"] },
  { href: "/hak-subjek", label: "Hak subjek data", labelPendek: "Hak subjek", untuk: ["Petugas PDP"] },
  { href: "/invoice-korporat", label: "Invoice korporat", labelPendek: "Invoice", untuk: ["Keuangan"] },
  { href: "/mutasi-bank", label: "Mutasi bank", untuk: ["Keuangan"] },
  { href: "/penyelesaian-kasus", label: "Penyelesaian kasus", labelPendek: "Kasus", untuk: ["Keuangan"] },
  { href: "/penutupan-pesanan", label: "Penutupan pesanan", labelPendek: "Penutupan", untuk: ["Keuangan"] },
  { href: "/persetujuan-keuangan", label: "Persetujuan Keuangan", labelPendek: "Persetujuan", untuk: ["Keuangan", "Super Admin"] },
  { href: "/rekonsiliasi-pembayaran", label: "Rekonsiliasi pembayaran", labelPendek: "Rekonsiliasi", untuk: ["Keuangan"] },
  { href: "/pendaftaran-rekanan", label: "Pendaftaran rekanan", labelPendek: "Pendaftaran", untuk: ["Verifikator"] },
  { href: "/verifikasi-nakes", label: "Verifikasi tenaga kesehatan", labelPendek: "Tenaga kesehatan", untuk: ["Verifikator"] },
  { href: "/rekanan-keuangan", label: "Keuangan rekanan", labelPendek: "Rekanan", untuk: ["Keuangan", "Verifikator"] },
  { href: "/pengaturan-pajak", label: "Pengaturan pajak", labelPendek: "Pajak", untuk: ["Keuangan"] },
  { href: "/biaya-pembayaran", label: "Biaya pembayaran", labelPendek: "Biaya", untuk: ["Keuangan"] },
  // TD-341: master jenis layanan untuk Super Admin (tulis master) dan Keuangan (tanda PPN); yang lain hanya membaca lewat API.
  { href: "/layanan-master", label: "Master jenis layanan", labelPendek: "Jenis layanan", untuk: ["Super Admin", "Keuangan"] },
  // TD-758: layanan dan harga rekanan hanya Super Admin ("satu pintu", KEPUTUSAN-578); sengaja tidak untuk Verifikator.
  { href: "/rekanan-layanan", label: "Layanan dan harga rekanan", labelPendek: "Harga rekanan", untuk: ["Super Admin"] },
  { href: "/akun-pasien", label: "Akun pasien", labelPendek: "Pasien", untuk: ["Layanan Pelanggan", "Super Admin"] },
  { href: "/kelola-admin", label: "Kelola admin", labelPendek: "Admin", untuk: ["Super Admin"] },
  { href: "/parameter-bisnis", label: "Parameter bisnis", labelPendek: "Parameter", untuk: ["Super Admin"] },
];

/** Menu yang tampil untuk sub-peran tertentu; tanpa sub-peran yang dikenal hanya menu `"semua"`. */
export function menuUntuk(subPeran: readonly string[], daftar: readonly ItemNav[] = ITEM_NAV): readonly ItemNav[] {
  return daftar.filter((i) => i.untuk === "semua" || i.untuk.some((s) => subPeran.includes(s)));
}

/** Lebih dari batas ini: label pendek juga di desktop dan email staf disembunyikan (mockup Beranda 8 tab; label panjang terpotong pada 5 tab, cuplikan CR-055). */
export const BATAS_TAB_PANJANG = 3;
