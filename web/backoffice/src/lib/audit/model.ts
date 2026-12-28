import type { BackofficeComponents } from "@rs/api-client";
import { formatWib } from "../verifikasi/model.ts";

type S = BackofficeComponents["schemas"];

/** Satu baris daftar dan detail event audit (US-1502; `audit_log/dto.rs`, `openapi/backoffice.json`). */
export type ItemAudit = S["AuditEventSummaryDto"];
export type DetailAudit = S["AuditEventDetailDto"];
export type StatusSinkron = S["AuditSyncStatusDto"];

/** Filter halaman Audit Log (PRD US-1502 AC1); semua opsional, nilai kosong berarti tidak disaring. */
export interface FilterAudit {
  /** Waktu lokal WIB dari isian `datetime-local` (`YYYY-MM-DDTHH:mm`). */
  readonly dari: string;
  readonly sampai: string;
  readonly aktor: string;
  readonly peran: string;
  readonly jenisEvent: string;
  readonly jenisObjek: string;
  readonly idObjek: string;
  readonly subjek: string;
  readonly hasil: "" | "success" | "failure";
  readonly ip: string;
}

export const FILTER_KOSONG: FilterAudit = {
  dari: "",
  sampai: "",
  aktor: "",
  peran: "",
  jenisEvent: "",
  jenisObjek: "",
  idObjek: "",
  subjek: "",
  hasil: "",
  ip: "",
};

/** Event PRD §7.1 (E-01 sampai E-18), nama ringkas untuk tampilan. Kode dari API memakai `e_01` dan seterusnya. */
export const LABEL_EVENT: Readonly<Record<string, string>> = {
  e_01: "E-01 Login berhasil",
  e_02: "E-02 Login gagal",
  e_03: "E-03 Logout",
  e_04: "E-04 Akun dan kredensial",
  e_05: "E-05 Akses data pasien sensitif",
  e_06: "E-06 Catatan klinis, resep, dan hasil lab",
  e_07: "E-07 Verifikasi identitas",
  e_08: "E-08 Pembayaran, refund, dan klaim",
  e_09: "E-09 Status layanan dan pesanan",
  e_10: "E-10 Kelola akun dan rekanan",
  e_11: "E-11 Hak akses atau peran",
  e_12: "E-12 Ekspor atau unduh data",
  e_13: "E-13 Persetujuan dan hak subjek data",
  e_14: "E-14 Pengaturan uang dan aturan",
  e_15: "E-15 Anggota keluarga",
  e_16: "E-16 Hapus lunak dan anonimisasi",
  e_17: "E-17 Pengiriman data ke pihak luar",
  e_18: "E-18 Impor peserta korporat",
};

export const URUTAN_EVENT: readonly string[] = Object.keys(LABEL_EVENT);

export const LABEL_HASIL: Readonly<Record<string, string>> = { success: "Sukses", failure: "Gagal" };

export const LABEL_AKTOR: Readonly<Record<string, string>> = {
  account: "Akun",
  system: "Sistem",
  partner_system: "Sistem rekanan",
  ruang_sehat_system: "Sistem Ruang Sehat",
};

export function labelEvent(kode: string): string {
  return LABEL_EVENT[kode] ?? kode;
}

const UUID = /^[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}$/;
const KODE = /^[a-z][a-z0-9_]{0,63}$/;
const ID_OBJEK = /^[A-Za-z0-9._:-]{1,128}$/;
const WAKTU_LOKAL = /^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}$/;

/** Waktu lokal WIB (`2027-03-01T08:00`) menjadi RFC 3339 dengan offset (`2027-03-01T08:00:00+07:00`); AB-42. */
export function waktuWibKeIso(lokal: string): string {
  return `${lokal}:00+07:00`;
}

/**
 * Waktu lokal WIB dari isian filter (`2027-03-01T08:00`) untuk dibaca staf, format tanggal Back Office yang sama dengan
 * kolom waktu (`formatWib`, mis. `1 Mar 2027, 08.00 WIB`; TD-2621). Nilai yang tidak lengkap (tidak lolos
 * `periksaFilter`) ditampilkan apa adanya dengan pemisah spasi, tidak diubah menjadi "-".
 */
export function formatWaktuLokalWib(lokal: string): string {
  return WAKTU_LOKAL.test(lokal) ? formatWib(waktuWibKeIso(lokal)) : lokal.replace("T", " ");
}

/**
 * Batas atas rentang (inklusif di server): menit yang dipilih mencakup seluruh menitnya, jadi detik dan
 * mikrodetik terakhir ikut (`2027-03-02T08:00` menjadi `...08:00:59.999999+07:00`, presisi `timestamptz`).
 */
export function waktuWibAkhirKeIso(lokal: string): string {
  return `${lokal}:59.999999+07:00`;
}

export type GalatFilter = Partial<Record<keyof FilterAudit, string>>;

/**
 * Pemeriksaan sisi klien sebelum mencari (kemudahan, bukan kontrol keamanan: server memvalidasi ulang dan menolak
 * masukan yang salah dengan `422`). Mengembalikan pesan per isian yang salah.
 */
export function periksaFilter(f: FilterAudit): GalatFilter {
  const g: { -readonly [K in keyof FilterAudit]?: string } = {};
  const t = (v: string) => v.trim();
  if (f.dari !== "" && !WAKTU_LOKAL.test(f.dari)) g.dari = "Isi tanggal dan jam yang lengkap.";
  if (f.sampai !== "" && !WAKTU_LOKAL.test(f.sampai)) g.sampai = "Isi tanggal dan jam yang lengkap.";
  if (g.dari === undefined && g.sampai === undefined && f.dari !== "" && f.sampai !== "" && f.dari > f.sampai) {
    g.sampai = "Akhir rentang tidak boleh sebelum awal.";
  }
  if (t(f.aktor) !== "" && !UUID.test(t(f.aktor))) g.aktor = "ID akun harus berupa UUID.";
  if (t(f.subjek) !== "" && !UUID.test(t(f.subjek))) g.subjek = "ID subjek data harus berupa UUID.";
  if (t(f.peran) !== "" && !KODE.test(t(f.peran))) g.peran = "Peran berupa kode huruf kecil, angka, dan garis bawah, misalnya verifier.";
  if (t(f.jenisObjek) !== "" && !KODE.test(t(f.jenisObjek))) g.jenisObjek = "Jenis objek berupa kode huruf kecil, angka, dan garis bawah.";
  if (t(f.idObjek) !== "" && !ID_OBJEK.test(t(f.idObjek))) g.idObjek = "ID objek hanya huruf, angka, titik, titik dua, garis bawah, dan tanda hubung.";
  if (t(f.ip) !== "" && !/^[0-9a-fA-F:.]{2,45}$/.test(t(f.ip))) g.ip = "Alamat IP tidak valid.";
  return g;
}

/** Query API dari filter; hanya isian yang terisi yang dikirim. */
export function queryDariFilter(f: FilterAudit): Record<string, string> {
  const q: Record<string, string> = {};
  const set = (k: string, v: string) => {
    if (v.trim() !== "") q[k] = v.trim();
  };
  if (f.dari !== "") q["occurred_from"] = waktuWibKeIso(f.dari);
  if (f.sampai !== "") q["occurred_to"] = waktuWibAkhirKeIso(f.sampai);
  set("actor_account_id", f.aktor);
  set("actor_role", f.peran);
  set("event_code", f.jenisEvent);
  set("object_type", f.jenisObjek);
  set("object_id", f.idObjek);
  set("subject_id", f.subjek);
  set("outcome", f.hasil);
  set("source_ip", f.ip);
  return q;
}

/** Waktu selalu berlabel WIB dengan detik (audit butuh ketelitian), format tetap supaya tidak bergantung zona peramban. */
export function formatWibDetik(iso: string | null | undefined): string {
  if (iso === null || iso === undefined) return "-";
  const d = new Date(iso);
  if (Number.isNaN(d.getTime())) return "-";
  const bagian = new Intl.DateTimeFormat("id-ID", {
    timeZone: "Asia/Jakarta",
    day: "numeric",
    month: "short",
    year: "numeric",
    hour: "2-digit",
    minute: "2-digit",
    second: "2-digit",
    hourCycle: "h23",
  }).format(d);
  return `${bagian} WIB`;
}
