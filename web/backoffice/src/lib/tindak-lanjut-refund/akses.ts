/** Bentuk minimum profil sesi admin yang dibaca penjaga halaman (`ProfilAdmin.subPeran`). */
interface ProfilSubPeran {
  readonly subPeran: readonly string[];
}

/**
 * Penjaga halaman server tindak lanjut refund dan kewajiban rekanan (TD-2060): hanya sub-peran Keuangan menerima layar
 * data, sama dengan `policy::refund_finance` di API Rust. Profil yang gagal diambil (`null`) diperlakukan tertutup:
 * layar data tidak dirender. Bukan pengganti otorisasi API (ADR-012).
 */
export function bolehKeuangan(profil: ProfilSubPeran | null): boolean {
  return profil?.subPeran.includes("Keuangan") ?? false;
}
