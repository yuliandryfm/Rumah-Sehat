import type { BackofficeComponents } from "@rs/api-client";

type S = BackofficeComponents["schemas"];
export type Konten = S["ContentDto"];
export type Kanal = S["Channel"];
export type JenisKonten = S["ContentType"];
export type StatusTampil = S["DisplayStatus"];
export type HalamanSitus = S["SitePage"];
export type GalatIsian = S["FieldErrorSchema"];
export type PermintaanKonten = S["ContentRequest"];
export type SlotTeks = S["TextSlot"];

/** Label tampilan (wireframe C14). Nama status final mengikuti PRD §3.6 `[TIDAK DIKETAHUI]` bila berbeda. */
export const LABEL_STATUS: Record<StatusTampil, string> = {
  draft: "Draf",
  scheduled: "Tayang (terjadwal)",
  live: "Tayang",
  ended: "Selesai",
  archived: "Diarsipkan",
  deleted: "Terhapus",
};

/** Nada badge per status (design guideline §5.6): Draf netral, Tayang sukses. */
export const NADA_STATUS: Record<StatusTampil, "neutral" | "info" | "success" | "warning" | "danger"> = {
  draft: "neutral",
  scheduled: "info",
  live: "success",
  ended: "neutral",
  archived: "warning",
  deleted: "danger",
};

export const LABEL_KANAL: Record<Kanal, string> = {
  app: "Aplikasi",
  site: "Situs",
  app_and_site: "Aplikasi dan situs",
};

export const LABEL_JENIS: Record<JenisKonten, string> = {
  banner: "Banner",
  info_page: "Halaman info",
  article: "Artikel",
  promo: "Promo",
  site_text: "Teks situs",
};

/** Nama halaman situs mengikuti wireframe C14 (BR-130). */
export const LABEL_HALAMAN: Record<HalamanSitus, string> = {
  home: "Beranda",
  about: "Tentang Kami",
  services: "Layanan",
  for_business: "Untuk Perusahaan",
  partners: "Rekanan",
  articles: "Artikel/berita",
  contact: "Kontak",
  download_app: "Unduh aplikasi",
  privacy_terms: "Kebijakan privasi & syarat",
};

export const URUTAN_STATUS: readonly StatusTampil[] = ["draft", "scheduled", "live", "ended", "archived", "deleted"];
export const URUTAN_KANAL: readonly Kanal[] = ["app", "site", "app_and_site"];
export const URUTAN_JENIS: readonly JenisKonten[] = ["banner", "info_page", "article", "promo", "site_text"];
export const URUTAN_HALAMAN: readonly HalamanSitus[] = [
  "home",
  "about",
  "services",
  "for_business",
  "partners",
  "articles",
  "contact",
  "download_app",
  "privacy_terms",
];

/** Draf adalah satu-satunya status yang boleh diubah (backend menjawab 409 untuk lainnya). */
export const bolehDiubah = (k: Pick<Konten, "display_status">): boolean => k.display_status === "draft";
export const bolehDijadwalkan = bolehDiubah;
export const bolehDiarsipkan = (k: Pick<Konten, "display_status">): boolean =>
  k.display_status === "draft" || k.display_status === "scheduled";
export const bolehDihapus = (k: Pick<Konten, "display_status">): boolean => k.display_status !== "deleted";

export interface IsianSlot {
  readonly kunci: string;
  readonly label: string;
  /** Batas panjang (karakter), sama dengan backend (`domain.rs`, `TextSlot::fields`). */
  readonly maks: number;
}

export interface SpekSlot {
  readonly label: string;
  /** Halaman situs tempat teks dipakai (diturunkan backend dari slot). */
  readonly halaman: HalamanSitus;
  readonly isian: readonly IsianSlot[];
}

const PITA: readonly IsianSlot[] = [
  { kunci: "title", label: "Judul", maks: 120 },
  { kunci: "text", label: "Teks", maks: 300 },
];

/**
 * Slot teks situs (CR-043): nama, halaman, dan isian wajib per slot. Teks polos satu baris (tanpa HTML, karakter
 * kendali, atau karakter tak terlihat; backend menolaknya). Label tombol dan menu situs tetap di kode situs.
 * Kuncinya dijaga sama dengan skema OpenAPI (`model.test.ts`).
 */
export const SPEK_SLOT: Record<SlotTeks, SpekSlot> = {
  hero_cards: {
    label: "Kartu mengambang hero Beranda",
    halaman: "home",
    isian: [
      { kunci: "card1_label", label: "Kartu 1: label", maks: 80 },
      { kunci: "card1_value", label: "Kartu 1: nilai", maks: 80 },
      { kunci: "card2_label", label: "Kartu 2: label", maks: 80 },
      { kunci: "card2_value", label: "Kartu 2: nilai", maks: 80 },
    ],
  },
  download_band_default: { label: "Pita unduh bawaan", halaman: "download_app", isian: PITA },
  download_band_services: { label: "Pita unduh halaman Layanan", halaman: "services", isian: PITA },
  download_band_contact: { label: "Pita unduh halaman Kontak", halaman: "contact", isian: PITA },
  download_band_for_business: { label: "Pita unduh halaman Untuk Perusahaan", halaman: "for_business", isian: PITA },
  security_banner: { label: "Banner keamanan halaman Kontak", halaman: "contact", isian: PITA },
  service_tabs: {
    label: "Nama tab layanan",
    halaman: "services",
    isian: [
      { kunci: "all", label: "Tab Semua (Beranda)", maks: 40 },
      { kunci: "all_services", label: "Tab Semua layanan (halaman Layanan)", maks: 40 },
      { kunci: "consultation", label: "Tab Konsultasi", maks: 40 },
      { kunci: "clinic_lab", label: "Tab Klinik & Lab", maks: 40 },
      { kunci: "home_shopping", label: "Tab Home & Belanja", maks: 40 },
    ],
  },
};
export const URUTAN_SLOT = Object.keys(SPEK_SLOT) as SlotTeks[];

/** Hasil format dipakai sebagai teks (React meng-escape); tidak pernah dimasukkan ke HTML mentah. */
export function formatWaktu(iso: string | null | undefined): string {
  if (iso === null || iso === undefined) return "-";
  const d = new Date(iso);
  if (Number.isNaN(d.getTime())) return "-";
  return d.toLocaleString("id-ID", { dateStyle: "medium", timeStyle: "short", timeZone: "Asia/Jakarta" });
}
