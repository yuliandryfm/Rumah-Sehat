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

/**
 * Kode aplikasi Back Office (CR-063, keputusan pemilik 2026-12-19 opsi A; kontrak `AdminProfileApp` di
 * `openapi/backoffice.json`). Urutan = urutan tampilan kartu "Pilih aplikasi" dan pemilih aplikasi.
 */
export const KODE_APLIKASI = ["patient_app", "practitioner_app", "corporate_web", "partner_portal", "public_site", "general"] as const;

export type KodeAplikasi = (typeof KODE_APLIKASI)[number];

export interface InfoAplikasi {
  readonly kode: KodeAplikasi;
  /** Segmen URL beranda aplikasi: `/aplikasi/<slug>`. */
  readonly slug: string;
  readonly nama: string;
  /** Satu kalimat untuk kartu "Pilih aplikasi". */
  readonly deskripsi: string;
  readonly ikon: "group" | "stethoscope" | "domain" | "storefront" | "description" | "stacks";
}

/** Aplikasi Back Office dan pengelompokan menunya (CR-063): nama dari keputusan pemilik, deskripsi dari menu anggotanya. */
export const APLIKASI: readonly InfoAplikasi[] = [
  { kode: "patient_app", slug: "pasien", nama: "Aplikasi Pasien", ikon: "group", deskripsi: "Akun pasien, verifikasi identitas, keluhan, dan permintaan hak subjek data." },
  { kode: "practitioner_app", slug: "tenaga-kesehatan", nama: "Aplikasi Tenaga Kesehatan", ikon: "stethoscope", deskripsi: "Verifikasi pendaftaran tenaga kesehatan." },
  { kode: "corporate_web", slug: "korporat", nama: "Web Korporat", ikon: "domain", deskripsi: "Verifikasi dan data perusahaan klien, pesanan korporat, pemulihan akses HR, dan invoice korporat." },
  { kode: "partner_portal", slug: "rekanan", nama: "Portal Rekanan", ikon: "storefront", deskripsi: "Pendaftaran rekanan, layanan dan harga rekanan, keuangan rekanan, dan pemantauan integrasi." },
  { kode: "public_site", slug: "situs", nama: "Situs Ruang Sehat", ikon: "description", deskripsi: "Konten situs Ruang Sehat." },
  { kode: "general", slug: "umum", nama: "Umum", ikon: "stacks", deskripsi: "Keuangan platform, pajak, master layanan, parameter bisnis, audit log, dan kelola admin." },
];

/** Info aplikasi menurut kode. */
export function infoAplikasi(kode: KodeAplikasi): InfoAplikasi {
  const a = APLIKASI.find((x) => x.kode === kode);
  if (a === undefined) throw new Error("aplikasi tidak dikenal");
  return a;
}

/** Path beranda aplikasi. */
export function pathAplikasi(kode: KodeAplikasi): string {
  return `/aplikasi/${infoAplikasi(kode).slug}`;
}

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
  /** Aplikasi Back Office pemilik menu (CR-063); tanpa nilai hanya untuk menu `"semua"` (Beranda). */
  readonly aplikasi?: KodeAplikasi;
}

/**
 * Daftar menu (Beranda dan Konten/CMS, F1-T95): menu fitur (misalnya antrean Verifikator, F1-T64) ditambahkan oleh task
 * fiturnya bersama halamannya, supaya tidak ada tautan ke halaman yang belum ada.
 */
export const ITEM_NAV: readonly ItemNav[] = [
  { href: "/", label: "Beranda", untuk: "semua" },
  { href: "/konten", label: "Konten", untuk: ["Konten"], aplikasi: "public_site" },
  { href: "/verifikasi", label: "Verifikasi identitas", labelPendek: "Identitas", untuk: ["Verifikator"], aplikasi: "patient_app" },
  { href: "/verifikasi-perusahaan", label: "Verifikasi perusahaan", labelPendek: "Perusahaan", untuk: ["Verifikator"], aplikasi: "corporate_web" },
  { href: "/perusahaan", label: "Daftar perusahaan", untuk: ["Verifikator"], aplikasi: "corporate_web" },
  { href: "/perubahan-data-perusahaan", label: "Perubahan data perusahaan", labelPendek: "Perubahan data", untuk: ["Verifikator"], aplikasi: "corporate_web" },
  { href: "/audit-log", label: "Audit log", untuk: ["Auditor", "Super Admin"], aplikasi: "general" },
  { href: "/keluhan", label: "Keluhan pasien", labelPendek: "Keluhan", untuk: ["Layanan Pelanggan"], aplikasi: "patient_app" },
  { href: "/pesanan-korporat", label: "Pesanan korporat", labelPendek: "Pesanan", untuk: ["Layanan Pelanggan"], aplikasi: "corporate_web" },
  { href: "/pemulihan-akses", label: "Pemulihan akses HR", labelPendek: "Pemulihan", untuk: ["Layanan Pelanggan", "Verifikator"], aplikasi: "corporate_web" },
  { href: "/hak-subjek", label: "Hak subjek data", labelPendek: "Hak subjek", untuk: ["Petugas PDP"], aplikasi: "patient_app" },
  { href: "/invoice-korporat", label: "Invoice korporat", labelPendek: "Invoice", untuk: ["Keuangan"], aplikasi: "corporate_web" },
  { href: "/mutasi-bank", label: "Mutasi bank", untuk: ["Keuangan"], aplikasi: "general" },
  { href: "/penyelesaian-kasus", label: "Penyelesaian kasus", labelPendek: "Kasus", untuk: ["Keuangan"], aplikasi: "general" },
  { href: "/penutupan-pesanan", label: "Penutupan pesanan", labelPendek: "Penutupan", untuk: ["Keuangan"], aplikasi: "general" },
  { href: "/persetujuan-keuangan", label: "Persetujuan Keuangan", labelPendek: "Persetujuan", untuk: ["Keuangan", "Super Admin"], aplikasi: "general" },
  { href: "/rekonsiliasi-pembayaran", label: "Rekonsiliasi pembayaran", labelPendek: "Rekonsiliasi", untuk: ["Keuangan"], aplikasi: "general" },
  // TD-1205 (KEPUTUSAN-2029): dana pasien yang perlu dikembalikan manual sampai mesin refund ada.
  { href: "/refund-pasien", label: "Refund pasien manual", labelPendek: "Refund", untuk: ["Keuangan"], aplikasi: "general" },
  // TD-2060 (US-808 AC2-AC5; AB-32, AB-35): tindak lanjut refund Gagal/Perlu dicek dan kewajiban rekanan, hanya Keuangan.
  { href: "/refund-tindak-lanjut", label: "Tindak lanjut refund", labelPendek: "Tindak lanjut", untuk: ["Keuangan"], aplikasi: "general" },
  { href: "/kewajiban-rekanan", label: "Kewajiban rekanan", labelPendek: "Kewajiban", untuk: ["Keuangan"], aplikasi: "general" },
  // US-811 AC1, AC3 (bagian pasien): laporan transaksi pasien; Super Admin membaca, hanya Keuangan mengekspor.
  { href: "/laporan-transaksi", label: "Laporan transaksi pasien", labelPendek: "Transaksi", untuk: ["Keuangan", "Super Admin"], aplikasi: "general" },
  { href: "/pendaftaran-rekanan", label: "Pendaftaran rekanan", labelPendek: "Pendaftaran", untuk: ["Verifikator"], aplikasi: "partner_portal" },
  { href: "/verifikasi-nakes", label: "Verifikasi tenaga kesehatan", labelPendek: "Tenaga kesehatan", untuk: ["Verifikator"], aplikasi: "practitioner_app" },
  { href: "/rekanan-keuangan", label: "Keuangan rekanan", labelPendek: "Rekanan", untuk: ["Keuangan", "Verifikator"], aplikasi: "partner_portal" },
  { href: "/pengaturan-pajak", label: "Pengaturan pajak", labelPendek: "Pajak", untuk: ["Keuangan"], aplikasi: "general" },
  { href: "/biaya-pembayaran", label: "Biaya pembayaran", labelPendek: "Biaya", untuk: ["Keuangan"], aplikasi: "general" },
  // TD-341: master jenis layanan untuk Super Admin (tulis master) dan Keuangan (tanda PPN); yang lain hanya membaca lewat API.
  { href: "/layanan-master", label: "Master jenis layanan", labelPendek: "Jenis layanan", untuk: ["Super Admin", "Keuangan"], aplikasi: "general" },
  // TD-758: layanan dan harga rekanan hanya Super Admin ("satu pintu", KEPUTUSAN-578); sengaja tidak untuk Verifikator.
  { href: "/rekanan-layanan", label: "Layanan dan harga rekanan", labelPendek: "Harga rekanan", untuk: ["Super Admin"], aplikasi: "partner_portal" },
  // US-1405 (KEPUTUSAN-2042): pemantauan dan ubah status integrasi rekanan, Super Admin dan Verifikator.
  { href: "/integrasi-rekanan", label: "Pemantauan integrasi", labelPendek: "Integrasi", untuk: ["Super Admin", "Verifikator"], aplikasi: "partner_portal" },
  { href: "/akun-pasien", label: "Akun pasien", labelPendek: "Pasien", untuk: ["Layanan Pelanggan", "Super Admin"], aplikasi: "patient_app" },
  { href: "/kelola-admin", label: "Kelola admin", labelPendek: "Admin", untuk: ["Super Admin"], aplikasi: "general" },
  { href: "/parameter-bisnis", label: "Parameter bisnis", labelPendek: "Parameter", untuk: ["Super Admin"], aplikasi: "general" },
];

/** Menu yang tampil untuk sub-peran tertentu; tanpa sub-peran yang dikenal hanya menu `"semua"`. */
export function menuUntuk(subPeran: readonly string[], daftar: readonly ItemNav[] = ITEM_NAV): readonly ItemNav[] {
  return daftar.filter((i) => i.untuk === "semua" || i.untuk.some((s) => subPeran.includes(s)));
}

/**
 * Aplikasi pemilik halaman di `jalur` (CR-063, pilihan aplikasi berbasis URL): `/aplikasi/<slug>` atau halaman menu
 * aplikasi itu (termasuk subhalaman). `null` untuk halaman lintas aplikasi ("Pilih aplikasi" di `/`).
 */
export function aplikasiDariJalur(jalur: string, daftar: readonly ItemNav[] = ITEM_NAV): KodeAplikasi | null {
  const m = /^\/aplikasi\/([^/]+)\/?$/.exec(jalur);
  if (m !== null) return APLIKASI.find((a) => a.slug === m[1])?.kode ?? null;
  const item = daftar.find((i) => i.href !== "/" && (jalur === i.href || jalur.startsWith(`${i.href}/`)));
  return item?.aplikasi ?? null;
}

/** Menu aplikasi `aplikasi` untuk sub-peran: Beranda aplikasi lalu menu aplikasi itu yang boleh dilihat sub-peran. */
export function menuAplikasi(subPeran: readonly string[], aplikasi: KodeAplikasi, daftar: readonly ItemNav[] = ITEM_NAV): readonly ItemNav[] {
  const beranda: ItemNav = { href: pathAplikasi(aplikasi), label: "Beranda", untuk: "semua", aplikasi };
  return [beranda, ...menuUntuk(subPeran, daftar).filter((i) => i.untuk !== "semua" && i.aplikasi === aplikasi)];
}

/** Jumlah menu fitur (tanpa Beranda) aplikasi `aplikasi` untuk sub-peran: angka di kartu "Pilih aplikasi". */
export function jumlahMenuAplikasi(subPeran: readonly string[], aplikasi: KodeAplikasi, daftar: readonly ItemNav[] = ITEM_NAV): number {
  return menuAplikasi(subPeran, aplikasi, daftar).length - 1;
}

/** Lebih dari batas ini: label pendek juga di desktop dan email staf disembunyikan (mockup Beranda 8 tab; label panjang terpotong pada 5 tab, cuplikan CR-055). */
export const BATAS_TAB_PANJANG = 3;
