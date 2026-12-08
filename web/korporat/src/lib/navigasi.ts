import type { IconName } from "@rs/ui";

/**
 * Menu member area HR (CR-039, keputusan user Q32 dan 5 menu "Ya", 2026-11-27): Beranda, Pesanan, Peserta,
 * Tagihan, Tim HR, dengan nama sehari-hari; ditambah Profil perusahaan (CR-054, `[USER]` 2026-12-07 03:26 UTC). Menu hanya kemudahan tampilan: otorisasi dan isolasi data
 * perusahaan tetap di API Rust (ADR-012, ADR-028), jadi menyembunyikan atau menampilkan menu bukan kontrol akses.
 * Item tanpa `href` (fitur belum ada) tampil abu-abu bertuliskan "segera hadir", bukan tautan dan tidak hilang.
 * `href` hanya boleh diisi bersama halamannya, supaya tidak ada tautan ke halaman yang belum ada.
 */
export interface ItemMenu {
  readonly label: string;
  /** Kosong = fitur belum ada ("segera hadir"). */
  readonly href?: string;
  /** Rute lain yang masih bagian dari item ini (menandai menu aktif); `href` sendiri sudah termasuk. */
  readonly cakup?: readonly string[];
  /** Ikon dekoratif di depan label (audit desain korporat #3); label teks tetap satu-satunya nama. */
  readonly ikon: IconName;
}

export const MENU: readonly ItemMenu[] = [
  // Status verifikasi (/verifikasi) dicapai dari Beranda, jadi Beranda tetap menu aktif di sana.
  { label: "Beranda", href: "/", cakup: ["/verifikasi"], ikon: "home" },
  // Daftar dan detail pesanan (KR-25/KR-26, CR-047 Paket 2); /pesanan/{id} ikut aktif lewat awalan rute. Katalog dicapai
  // dari "Buat pesanan" di kepala daftar pesanan (audit desain korporat #6), jadi Pesanan tetap menu aktif di sana.
  { label: "Pesanan", href: "/pesanan", cakup: ["/katalog"], ikon: "receipt_long" },
  // Daftar, tambah, dan detail peserta perusahaan (CR-051 P2, US-1918); /peserta/{id} ikut aktif lewat awalan rute.
  { label: "Peserta", href: "/peserta", ikon: "group" },
  // Daftar dan detail invoice (KR-27/KR-28, CR-047 Paket 5b); /tagihan/{id} ikut aktif lewat awalan rute.
  { label: "Tagihan", href: "/tagihan", ikon: "request_quote" },
  // Rute tetap /kelola-hr; hanya label dan judul yang berganti dari "Kelola HR".
  { label: "Tim HR", href: "/kelola-hr", ikon: "supervisor_account" },
  // Profil perusahaan hanya baca (CR-054 paket 1, permintaan pemilik 2026-12-07); terbuka juga untuk perusahaan belum Aktif.
  { label: "Profil perusahaan", href: "/profil-perusahaan", ikon: "domain" },
];

/** Teks pengganti tautan pada item yang belum ada. */
export const LABEL_SEGERA_HADIR = "segera hadir";

/** Satu butir jejak halaman (breadcrumb). Butir terakhir = halaman sekarang (tanpa `href`). */
export interface ButirJejak {
  readonly label: string;
  readonly href?: string;
}

const BERANDA: ButirJejak = { label: "Beranda", href: "/" };
const PESANAN: ButirJejak = { label: "Pesanan", href: "/pesanan" };
const PESERTA: ButirJejak = { label: "Peserta", href: "/peserta" };
const GRUP: ButirJejak = { label: "Grup", href: "/peserta/grup" };
const TAGIHAN: ButirJejak = { label: "Tagihan", href: "/tagihan" };
const TIM_HR: ButirJejak = { label: "Tim HR", href: "/kelola-hr" };

const sekarang = (label: string): ButirJejak => ({ label });

/**
 * Jejak halaman di kepala (mockup yang disetujui user, 2026-12-07). Label sama dengan judul dokumen tiap halaman
 * (`metadata.title`) dan nama menu; struktur mengikuti menu aktif (`cakup`). Jalur tak dikenal = jejak kosong (tidak
 * menebak). Segmen ID di URL tidak pernah ditampilkan.
 */
export function jejakHalaman(jalur: string): readonly ButirJejak[] {
  const s = jalur.split("/").filter((b) => b.length > 0);
  const [a, b, c] = s;
  if (s.length === 0) return [sekarang("Beranda")];
  if (a === "verifikasi" && s.length === 1) return [BERANDA, sekarang("Status verifikasi")];
  if (a === "katalog" && s.length === 1) return [PESANAN, sekarang("Katalog layanan")];
  if (a === "pesanan") {
    if (s.length === 1) return [sekarang("Pesanan")];
    // Wizard pesanan (CR-051 U-8a, mockup wizard): "Pesanan > Buat pesanan", juga saat dibuka dari katalog.
    if (b === "baru" && s.length === 2) return [PESANAN, sekarang("Buat pesanan")];
    if (s.length === 2) return [PESANAN, sekarang("Detail pesanan")];
    if (c === "dibuat" && s.length === 3) return [PESANAN, sekarang("Pesanan dibuat")];
    if (c === "peserta" && s.length === 3) return [PESANAN, sekarang("Peserta pesanan")];
    return [];
  }
  if (a === "peserta") {
    if (s.length === 1) return [sekarang("Peserta")];
    if (b === "grup") {
      if (s.length === 2) return [PESERTA, sekarang("Grup")];
      if (s.length === 3) return [PESERTA, GRUP, sekarang("Detail grup")];
      return [];
    }
    if (b === "tambah" && s.length === 2) return [PESERTA, sekarang("Tambah peserta")];
    // Impor peserta dari berkas CSV (CR-051 P5, US-1907).
    if (b === "impor" && s.length === 2) return [PESERTA, sekarang("Impor peserta")];
    if (s.length === 2) return [PESERTA, sekarang("Detail peserta")];
    return [];
  }
  if (a === "tagihan") {
    if (s.length === 1) return [sekarang("Tagihan")];
    if (s.length === 2) return [TAGIHAN, sekarang("Detail invoice")];
    return [];
  }
  if (a === "profil-perusahaan" && s.length === 1) return [sekarang("Profil perusahaan")];
  if (a === "kelola-hr") {
    if (s.length === 1) return [sekarang("Tim HR")];
    if (b === "pemulihan-akses" && s.length === 2) return [TIM_HR, sekarang("Permintaan pemulihan rekan")];
    return [];
  }
  return [];
}
