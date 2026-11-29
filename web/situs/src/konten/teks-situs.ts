import type { KategoriLayanan } from "./struktur.ts";
import type { TeksSitusApi } from "./tipe.ts";

/**
 * Teks pemasaran situs yang dapat diedit dari CMS (CR-043, KEPUTUSAN-500 s.d. KEPUTUSAN-504): kartu mengambang hero,
 * teks pita unduh (bawaan dan per halaman), banner keamanan Kontak, dan nama tab layanan. Label tombol dan menu tetap
 * di kode. Teks polos, dirender sebagai teks React (tanpa HTML).
 *
 * Nilai bawaan di bawah adalah teks mockup yang disetujui user apa adanya (`[USER]` 2026-11-28 "A (pakai teks
 * mockup apa adanya)", KEPUTUSAN-494; klaim bisnisnya milik user): "gratis" (keputusan bisnis user), "Pantau status
 * penanganan keluhan" (PRD US-1103), "undangan lewat email" (PRD AB-85). Sama persis dengan data awal migrasi
 * `20261128600000_content_cms_site_text.sql` (dijaga `teks-situs.test.ts`). Dipakai bila CMS tidak punya versi
 * tayang slotnya, isinya tidak lolos pemeriksaan bentuk, atau backend tidak terjangkau: situs tidak pernah kosong.
 */

export interface TeksBand {
  judul: string;
  isi: string;
}

export interface KartuMengambang {
  label: string;
  isi: string;
}

export interface LabelTab {
  /** Tab "Semua" penggeser Beranda. */
  semua: string;
  /** Tab "Semua layanan" halaman Layanan. */
  semuaLayanan: string;
  /** Nama tab per kategori; pemetaan kartu ke kategori tetap di kode (`kategoriLayanan`). */
  kategori: Readonly<Record<KategoriLayanan, string>>;
}

export interface TeksSitus {
  kartuHero: readonly [KartuMengambang, KartuMengambang];
  band: {
    bawaan: TeksBand;
    /** Kunci = jalur halaman (`/layanan`, `/kontak`, `/untuk-perusahaan`). */
    halaman: Readonly<Record<string, TeksBand>>;
  };
  bannerKeamanan: TeksBand;
  tab: LabelTab;
}

export const TEKS_BAWAAN: TeksSitus = {
  kartuHero: [
    { label: "Chat & Video Privat", isi: "Resep digital resmi" },
    { label: "Biaya MCU terlihat awal", isi: "100% Transparan" },
  ],
  band: {
    bawaan: {
      judul: "Mulai hidup lebih sehat bersama Ruang Sehat",
      isi: "Tersedia gratis untuk perangkat Android dan iOS. Semua layanan kesehatan terpadu dalam genggaman.",
    },
    halaman: {
      "/layanan": {
        judul: "Semua layanan dipesan dan dipakai di aplikasi Ruang Sehat",
        isi: "Unduh aplikasi untuk mulai. Tersedia gratis untuk perangkat Android dan iOS.",
      },
      "/kontak": {
        judul: "Ajukan keluhan lebih cepat lewat aplikasi",
        isi: "Pantau status penanganan keluhan langsung dari aplikasi Ruang Sehat di Android dan iOS.",
      },
      "/untuk-perusahaan": {
        judul: "Aplikasi Ruang Sehat untuk peserta",
        isi: "Karyawan menerima undangan lewat email dan memakai aplikasi Ruang Sehat untuk jadwal serta hasil pemeriksaan.",
      },
    },
  },
  bannerKeamanan: {
    judul: "Jaga keamanan akun Anda",
    isi: "Demi keamanan, jangan pernah mengirim password, kode OTP, atau nomor kartu Anda kepada siapa pun, termasuk kepada tim Ruang Sehat.",
  },
  tab: {
    semua: "Semua",
    semuaLayanan: "Semua layanan",
    kategori: { konsultasi: "Konsultasi", "klinik-lab": "Klinik & Lab", "home-belanja": "Home & Belanja" },
  },
};

/** Batas panjang per kunci: sama dengan backend (`domain.rs`, `TextSlot::fields`). */
const BATAS: Readonly<Record<string, Readonly<Record<string, number>>>> = {
  hero_cards: { card1_label: 80, card1_value: 80, card2_label: 80, card2_value: 80 },
  download_band_default: { title: 120, text: 300 },
  download_band_services: { title: 120, text: 300 },
  download_band_contact: { title: 120, text: 300 },
  download_band_for_business: { title: 120, text: 300 },
  security_banner: { title: 120, text: 300 },
  service_tabs: { all: 40, all_services: 40, consultation: 40, clinic_lab: 40, home_shopping: 40 },
};

// Karakter kendali, karakter format tak terlihat (Cf), pemisah baris/paragraf, spasi selain U+0020, dan tanda
// HTML. Pemeriksaan kedua setelah backend: isi yang tidak lolos tidak dipakai (slot kembali ke bawaan).
const TERLARANG = /[\p{Cc}\p{Cf}\p{Zl}\p{Zp}<>]|[^\S ]/u;

/** Isian slot yang sah (semua kunci slot, string tidak kosong, dalam batas, teks polos), atau `null`. */
function isianSah(slot: string, fields: Readonly<Record<string, string>>): Readonly<Record<string, string>> | null {
  const batas = BATAS[slot];
  if (batas === undefined) return null;
  const hasil: Record<string, string> = {};
  for (const [kunci, maks] of Object.entries(batas)) {
    const nilai = fields[kunci];
    if (typeof nilai !== "string") return null;
    const bersih = nilai.trim();
    if (bersih === "" || Array.from(bersih).length > maks || TERLARANG.test(bersih)) return null;
    hasil[kunci] = bersih;
  }
  return hasil;
}

/**
 * Menggabungkan teks tayang dari CMS dengan bawaan, per slot: slot yang tidak ada, tidak lengkap, terlalu panjang,
 * atau memuat karakter terlarang memakai bawaan slot itu seluruhnya (tidak pernah setengah-setengah atau kosong).
 */
export function selesaikanTeks(dariCms: readonly TeksSitusApi[]): TeksSitus {
  const per = new Map<string, Readonly<Record<string, string>>>();
  for (const t of dariCms) {
    // Bentuk dari jaringan tidak dipercaya: `fields` yang bukan objek diabaikan.
    const mentah: unknown = t.fields;
    const sah = typeof mentah === "object" && mentah !== null ? isianSah(t.slot, mentah as Record<string, string>) : null;
    if (sah !== null && !per.has(t.slot)) per.set(t.slot, sah);
  }
  const b = TEKS_BAWAAN;
  const band = (slot: string, lalu: TeksBand): TeksBand => {
    const f = per.get(slot);
    return f === undefined ? lalu : { judul: f["title"] ?? lalu.judul, isi: f["text"] ?? lalu.isi };
  };
  const hero = per.get("hero_cards");
  const tab = per.get("service_tabs");
  const halamanBawaan = b.band.halaman;
  return {
    kartuHero:
      hero === undefined
        ? b.kartuHero
        : [
            { label: hero["card1_label"] ?? b.kartuHero[0].label, isi: hero["card1_value"] ?? b.kartuHero[0].isi },
            { label: hero["card2_label"] ?? b.kartuHero[1].label, isi: hero["card2_value"] ?? b.kartuHero[1].isi },
          ],
    band: {
      bawaan: band("download_band_default", b.band.bawaan),
      halaman: {
        "/layanan": band("download_band_services", halamanBawaan["/layanan"] ?? b.band.bawaan),
        "/kontak": band("download_band_contact", halamanBawaan["/kontak"] ?? b.band.bawaan),
        "/untuk-perusahaan": band("download_band_for_business", halamanBawaan["/untuk-perusahaan"] ?? b.band.bawaan),
      },
    },
    bannerKeamanan: band("security_banner", b.bannerKeamanan),
    tab:
      tab === undefined
        ? b.tab
        : {
            semua: tab["all"] ?? b.tab.semua,
            semuaLayanan: tab["all_services"] ?? b.tab.semuaLayanan,
            kategori: {
              konsultasi: tab["consultation"] ?? b.tab.kategori.konsultasi,
              "klinik-lab": tab["clinic_lab"] ?? b.tab.kategori["klinik-lab"],
              "home-belanja": tab["home_shopping"] ?? b.tab.kategori["home-belanja"],
            },
          },
  };
}
