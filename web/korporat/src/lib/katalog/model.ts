import type { ButirKatalog, JenisPaket } from "./klien.ts";

/** Urutan dan nama jenis paket di katalog (US-1905 AC1: paket tampil per jenis). */
export const JENIS_PAKET: readonly { readonly kunci: JenisPaket; readonly label: string }[] = [
  { kunci: "mass_vaccination", label: "Vaksinasi" },
  { kunci: "mass_mcu", label: "Medical check-up (MCU)" },
  { kunci: "mass_lab", label: "Pemeriksaan lab" },
];

export interface KelompokKatalog {
  readonly kunci: JenisPaket;
  readonly label: string;
  readonly butir: readonly ButirKatalog[];
}

/** Mengelompokkan butir per jenis paket mengikuti [`JENIS_PAKET`]; kelompok kosong tidak ditampilkan. */
export function kelompokkan(butir: readonly ButirKatalog[]): readonly KelompokKatalog[] {
  return JENIS_PAKET.map((j) => ({ ...j, butir: butir.filter((b) => b.package_kind === j.kunci) })).filter(
    (k) => k.butir.length > 0,
  );
}

/** Rupiah tanpa desimal dengan pemisah ribuan titik, misalnya `Rp110.000` (tanpa bergantung ICU peramban). */
export function formatRupiah(n: number): string {
  const digit = String(Math.abs(Math.trunc(n))).replace(/\B(?=(\d{3})+(?!\d))/g, ".");
  return `${n < 0 ? "-" : ""}Rp${digit}`;
}

/** Lokasi layanan untuk HR: tempat rekanan selalu ada; di kantor perusahaan hanya bila rekanan dapat on-site. */
export function teksLokasi(b: ButirKatalog): string {
  const tempat = `${b.partner_name}, ${b.partner_city}, ${b.partner_province}`;
  return b.onsite_available ? `${tempat}; dapat juga di kantor perusahaan` : tempat;
}

/** Kapasitas paket untuk HR, misalnya `peserta 10–50 orang` (KEPUTUSAN-576). */
export function teksPeserta(b: ButirKatalog): string {
  return `peserta ${String(b.min_participants)}–${String(b.max_participants)} orang`;
}

/** Kapasitas paket ringkas untuk chip kartu katalog, misalnya `10–50 peserta`. */
export function teksKapasitas(b: ButirKatalog): string {
  return `${String(b.min_participants)}–${String(b.max_participants)} peserta`;
}
