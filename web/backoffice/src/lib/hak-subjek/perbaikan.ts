import { createBackofficeClient, bacaData, bacaGalat, type BackofficeComponents } from "@rs/api-client";
import { BASIS_BFF, galat, type Gagal, type Hasil, type OpsiKlien } from "./klien.ts";

type S = BackofficeComponents["schemas"];

/** Data diri subjek permintaan perbaikan (US-1603 AC5). */
export type DataSubjek = S["DsrSubjectProfileDto"];
/** Hasil perbaikan. */
export type HasilPerbaikan = S["DsrCorrectionDto"];
export type JenisKelamin = DataSubjek["sex"];
export type StatusIdentitas = DataSubjek["identity_status"];
export type FieldPerbaikan = HasilPerbaikan["changed_fields"][number];

export interface IsianPerbaikan {
  readonly namaLengkap: string;
  readonly tanggalLahir: string;
  readonly jenisKelamin: JenisKelamin;
}

export const LABEL_KELAMIN: Record<JenisKelamin, string> = { male: "Laki-laki", female: "Perempuan" };

export const LABEL_IDENTITAS: Record<StatusIdentitas, string> = {
  not_uploaded: "Belum diunggah",
  pending: "Menunggu verifikasi",
  approved: "Disetujui",
  rejected: "Ditolak",
};

export const NADA_IDENTITAS: Record<StatusIdentitas, "neutral" | "warning" | "success" | "danger"> = {
  not_uploaded: "neutral",
  pending: "warning",
  approved: "success",
  rejected: "danger",
};

export const LABEL_FIELD: Record<FieldPerbaikan, string> = {
  full_name: "nama lengkap",
  birth_date: "tanggal lahir",
  sex: "jenis kelamin",
};

/** Teks per kode galat isian (bukan teks mentah dari API). */
const PESAN_ISIAN: Record<string, string> = {
  "full_name:required": "Nama lengkap wajib diisi.",
  "full_name:out_of_range": "Nama lengkap paling banyak 100 karakter.",
  "full_name:invalid_format": "Nama lengkap hanya boleh berisi huruf, spasi, titik, koma, apostrof, dan tanda hubung.",
  "birth_date:invalid_format": "Tanggal lahir harus tanggal yang sah.",
  "birth_date:out_of_range": "Tanggal lahir tidak boleh di masa depan atau lebih dari 120 tahun lalu.",
  "birth_date:below_minimum_age": "Pemilik akun belum mencapai usia minimum dengan tanggal lahir ini.",
  "birth_date:age_group_changed":
    "Tanggal lahir ini memindahkan anggota keluarga antara anak dan dewasa, sehingga dokumen dan persetujuannya tidak sesuai lagi. Minta pasien menghapus lalu menambahkan ulang anggota keluarga ini.",
  "sex:invalid_format": "Pilih jenis kelamin.",
};

const PESAN_KONFLIK =
  "Data diri tidak dapat dibuka atau diperbaiki: permintaan sudah tidak berstatus Diproses, atau data subjek sudah terhapus. Halaman dimuat ulang.";

/** Galat respons perbaikan: pemetaan dasar hak subjek ditambah kode isian data diri. */
export function galatPerbaikan(status: number, badan: unknown): Gagal {
  const dasar = galat(status, badan);
  const isian: Record<string, string> = { ...dasar.isian };
  for (const e of bacaGalat(badan).errors) {
    const teks = PESAN_ISIAN[`${e.field}:${e.code}`];
    if (teks !== undefined) isian[e.field] = teks;
  }
  const pertama = Object.values(isian)[0];
  const pesan = pertama ?? (status === 409 ? PESAN_KONFLIK : dasar.pesan);
  return { ...dasar, pesan, isian };
}

export interface KlienPerbaikan {
  /** Membuka data diri subjek (tercatat E-05 di server). */
  dataSubjek(id: string): Promise<Hasil<DataSubjek>>;
  /** Menyimpan perbaikan (penggantian penuh nama, tanggal lahir, jenis kelamin). */
  perbaiki(id: string, isian: IsianPerbaikan): Promise<Hasil<HasilPerbaikan>>;
}

interface Respons {
  readonly data?: unknown;
  readonly error?: unknown;
  readonly response: Response;
}

/** Klien perbaikan data subjek dari browser lewat BFF; token CSRF sesi di `X-CSRF-Token`. */
export function buatKlienPerbaikan(csrfToken: string, opsi: OpsiKlien = {}): KlienPerbaikan {
  const fetchBff = opsi.fetch;
  const c = createBackofficeClient({
    baseUrl: opsi.basis ?? BASIS_BFF,
    headers: { "x-csrf-token": csrfToken },
    ...(fetchBff === undefined ? {} : { fetch: (r: Request) => fetchBff(r) }),
  });
  const kerjakan = async <T>(p: Promise<Respons>): Promise<Hasil<T>> => {
    let r: Respons;
    try {
      r = await p;
    } catch {
      return galatPerbaikan(503, null);
    }
    if (!r.response.ok) return galatPerbaikan(r.response.status, r.error);
    return { ok: true, data: bacaData(r.data) as T };
  };
  const path = (id: string) => ({ params: { path: { request_id: id } } });
  return {
    dataSubjek: (id) => kerjakan<DataSubjek>(c.GET("/backoffice/v1/data-subject-requests/{request_id}/subject-profile", path(id))),
    perbaiki: (id, isian) =>
      kerjakan<HasilPerbaikan>(
        c.PUT("/backoffice/v1/data-subject-requests/{request_id}/subject-profile", {
          ...path(id),
          body: { full_name: isian.namaLengkap, birth_date: isian.tanggalLahir, sex: isian.jenisKelamin },
        }),
      ),
  };
}

/** Field yang akan berubah menurut isian (nama dibandingkan setelah dipangkas, seperti di server). */
export function fieldBerubah(awal: DataSubjek, isian: IsianPerbaikan): FieldPerbaikan[] {
  const out: FieldPerbaikan[] = [];
  if (isian.namaLengkap.trim() !== awal.full_name) out.push("full_name");
  if (isian.tanggalLahir !== awal.birth_date) out.push("birth_date");
  if (isian.jenisKelamin !== awal.sex) out.push("sex");
  return out;
}

/** Perbaikan ini membuka verifikasi ulang identitas (US-105 AC3): nama atau tanggal lahir berubah saat Disetujui. */
export function memicuVerifikasiUlang(awal: DataSubjek, berubah: readonly FieldPerbaikan[]): boolean {
  return awal.identity_status === "approved" && (berubah.includes("full_name") || berubah.includes("birth_date"));
}

/** Daftar field untuk kalimat ("nama lengkap dan tanggal lahir"). */
export function daftarField(f: readonly FieldPerbaikan[]): string {
  const l = f.map((x) => LABEL_FIELD[x]);
  if (l.length <= 1) return l.join("");
  return `${l.slice(0, -1).join(", ")} dan ${l[l.length - 1] ?? ""}`;
}
