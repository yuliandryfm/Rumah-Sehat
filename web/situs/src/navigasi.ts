/**
 * Sembilan halaman situs (docs/wireframes/s01-situs-publik.html; US-1801). Path adalah pilihan
 * implementasi awal; halaman-halamannya dibuat di F1-T96 dan F1-T97 (sampai itu tautan ke halaman
 * yang belum ada menampilkan halaman tidak ditemukan).
 */
export interface ItemNavigasi {
  href: string;
  label: string;
}

/**
 * Halaman Promo (CR-058, KEPUTUSAN-1702): daftar promo kanal situs yang sedang tayang. Di luar sembilan
 * halaman BR-130, tetapi tampil di navigasi utama atas keputusan pemilik.
 */
export const NAV_PROMO: ItemNavigasi = { href: "/promo", label: "Promo" };

export const NAV_UTAMA: readonly ItemNavigasi[] = [
  { href: "/", label: "Beranda" },
  { href: "/tentang-kami", label: "Tentang Kami" },
  { href: "/layanan", label: "Layanan" },
  { href: "/untuk-perusahaan", label: "Untuk Perusahaan" },
  { href: "/rekanan", label: "Rekanan" },
  { href: "/artikel", label: "Artikel" },
  NAV_PROMO,
  { href: "/kontak", label: "Kontak" },
];

/** Tombol ajakan di navigasi (halaman kedelapan). */
export const NAV_UNDUH: ItemNavigasi = { href: "/unduh", label: "Unduh aplikasi" };

/** Halaman kesembilan, ditautkan dari footer. */
export const NAV_KEBIJAKAN: ItemNavigasi = { href: "/kebijakan", label: "Kebijakan privasi & syarat" };

/** Sembilan halaman BR-130 (tanpa Promo, yang ditambahkan CR-058). */
export const SEMBILAN_HALAMAN: readonly ItemNavigasi[] = [...NAV_UTAMA.filter((n) => n.href !== NAV_PROMO.href), NAV_UNDUH, NAV_KEBIJAKAN];
