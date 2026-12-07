import type { RujukanGrup } from "./klien.ts";

/** Rute grup di dalam menu Peserta (CR-051 §6.3): tab "Grup", bukan menu samping baru. */
export const RUTE_DAFTAR_GRUP = "/peserta/grup";
export const ruteGrup = (id: string): string => `${RUTE_DAFTAR_GRUP}/${encodeURIComponent(id)}`;
/** Daftar grup dengan pemberitahuan "grup dihapus" sesudah hapus dari detail (tanpa data di URL). */
export const RUTE_SESUDAH_HAPUS_GRUP = "/peserta/grup?dihapus=1";

export const PANJANG_NAMA_GRUP_MAKS = 100;

export const PESAN_NAMA_GRUP = {
  wajib: "Nama grup wajib diisi",
  panjang: "Nama grup paling banyak 100 karakter",
} as const;

const panjang = (s: string): number => Array.from(s).length;
// eslint-disable-next-line no-control-regex
const KONTROL = /[\u0000-\u001f\u007f-\u009f]/u;

/** Pemeriksaan nama grup di layar (US-1919 AC3); server tetap penentu, termasuk keunikan (3128). `null` = sah. */
export function periksaNamaGrup(nama: string): string | null {
  const t = nama.trim();
  if (t === "") return PESAN_NAMA_GRUP.wajib;
  if (panjang(t) > PANJANG_NAMA_GRUP_MAKS || KONTROL.test(t)) return PESAN_NAMA_GRUP.panjang;
  return null;
}

/** Grup peserta selain grup yang sedang dibuka (kolom "Juga di grup"). */
export const grupLain = (groups: readonly RujukanGrup[], kecuali: string): readonly RujukanGrup[] =>
  groups.filter((g) => g.corporate_participant_group_id !== kecuali);

/** Dua nama grup pertama untuk sel tabel, sisanya sebagai jumlah ("+N"). */
export function ringkasGrup(groups: readonly RujukanGrup[], tampil = 2): { readonly nama: readonly string[]; readonly sisa: number } {
  return { nama: groups.slice(0, tampil).map((g) => g.name), sisa: Math.max(0, groups.length - tampil) };
}
