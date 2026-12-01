// Satu-satunya tempat web membaca format respons API (docs/API-STANDARD.md, ADR-034). Klien layar memakai fungsi di
// sini dan konstanta `RC`; tidak ada yang membaca bidang envelope atau menulis angka kode sendiri.

/** Kode respons yang dipakai layar. `amplop.test.ts` memastikan setiap kode terdaftar di docs/05-response-codes.md. */
export const RC = {
  sukses: "2000000",
  dataTidakValid: "4220001",
  jenisBerkasTidakDidukung: "4150001",
  terlaluBanyakPermintaan: "4290001",
  belumLogin: "4010001",
  tidakDiizinkan: "4030001",
  akunNonaktif: "4010002",
  csrfDitolak: "4030101",
  tidakDitemukan: "4040001",
  konflikStatus: "4090001",
  aksiAkunSendiri: "4090101",
  superAdminTerakhir: "4090102",
  auditorTerakhir: "4090103",
  hrAktifTerakhir: "4090105",
  teksPersetujuanBerubah: "4090106",
  nibTerdaftar: "4090110",
  emailHrDipakai: "4090111",
  dokumenTidakDapatDikelola: "4090112",
  dokumenBelumLengkap: "4090113",
  dokumenBerubah: "4090114",
  ajukanUlangBelumLengkap: "4090115",
  nibDipakaiAktif: "4090116",
  nikTerpakai: "4090203",
  sudahDiputuskan: "4090204",
  pemisahanTugas: "4090205",
  kodeLayananDipakai: "4090501",
  hargaBerubah: "4090502",
  layananMasihDipilih: "4090503",
  penerusanTiketNonaktif: "4031101",
} as const;

/** Galat satu isian (`errors[]`). Bidang yang tidak berupa teks dilewati. */
export interface GalatIsianApi {
  readonly field: string;
  readonly message: string;
  readonly code: string;
}

/** Isi galat yang sudah disaring; isi respons tidak dipercaya. */
export interface GalatApi {
  readonly kode: string | null;
  readonly pesan: string | null;
  readonly errors: readonly GalatIsianApi[];
}

export interface HalamanApi<T> {
  readonly items: readonly T[];
  readonly hasMore: boolean;
  readonly nextCursor: string | null;
}

function objek(nilai: unknown): Record<string, unknown> {
  return typeof nilai === "object" && nilai !== null && !Array.isArray(nilai) ? (nilai as Record<string, unknown>) : {};
}

const teks = (nilai: unknown): string | null => (typeof nilai === "string" && nilai !== "" ? nilai : null);

/** Galat dari isi respons mana pun (isi yang bukan format API menghasilkan `kode: null`). */
export function bacaGalat(badan: unknown): GalatApi {
  const b = objek(badan);
  const errors: GalatIsianApi[] = [];
  for (const e of Array.isArray(b["errors"]) ? (b["errors"] as unknown[]) : []) {
    const { field, message, code } = objek(e);
    if (typeof field === "string" && typeof message === "string") errors.push({ field, message, code: teks(code) ?? "" });
  }
  return { kode: teks(b["response_code"]), pesan: teks(b["response_description"]), errors };
}

/** Pesan pertama per isian dari `errors[]`. */
export function pesanPerIsian(galat: GalatApi): Record<string, string> {
  const isian: Record<string, string> = {};
  for (const e of galat.errors) {
    if (!(e.field in isian)) isian[e.field] = e.message;
  }
  return isian;
}

/** `data` dari isi respons sukses. */
export function bacaData(badan: unknown): unknown {
  return objek(badan)["data"];
}

/** Butir daftar dari isi respons, atau `null` bila bentuknya bukan daftar. */
export function bacaDaftar(badan: unknown): readonly unknown[] | null {
  const d = bacaData(badan);
  return Array.isArray(d) ? (d as unknown[]) : null;
}

/** Butir daftar dari isi respons (kosong bila bentuknya bukan daftar). */
export function bacaItems(badan: unknown): readonly unknown[] {
  return bacaDaftar(badan) ?? [];
}

/** Daftar berpaginasi kursor. */
export function bacaHalaman<T>(badan: unknown): HalamanApi<T> {
  const meta = objek(objek(badan)["meta"]);
  return { items: bacaItems(badan) as readonly T[], hasMore: meta["has_more"] === true, nextCursor: teks(meta["next_cursor"]) };
}
