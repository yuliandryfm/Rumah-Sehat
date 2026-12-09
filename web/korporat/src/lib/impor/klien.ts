import { RC, bacaData, bacaGalat, type KorporatComponents } from "@rs/api-client";
import { BASIS_BFF, galat, type Gagal, type OpsiKlien } from "../hr/klien.ts";
import { JENIS_XLSX } from "./model.ts";

type S = KorporatComponents["schemas"];

export type PratinjauImpor = S["CorporateParticipantImportPreviewDto"];
export type BarisImpor = S["CorporateParticipantImportRowDto"];
export type JumlahImpor = S["CorporateParticipantImportCountsDto"];
export type HasilImpor = S["CorporateParticipantImportDto"];

/** Kode 409 impor (docs/05-response-codes.md): hasil per baris berubah sejak pratinjau (CR-051 P5). */
export const KODE_IMPOR_BERUBAH = RC.imporPesertaBerubah;
export const KODE_ID_IMPOR_DIPAKAI = RC.kunciIdempotensiDipakai;

/** Galat impor: galat umum ditambah galat seluruh berkas (`errors[]` isian `file`, AC3) bila ada. */
export interface GagalImpor extends Gagal {
  /** Kode galat berkas (`malformed`, `header_not_recognized`, ...), `null` bila bukan galat berkas. */
  readonly kodeBerkas: string | null;
}
export type HasilKlien<T> = { readonly ok: true; readonly data: T } | GagalImpor;

export interface Konfirmasi {
  /** Hasil impor; `baru` = dibuat sekarang (201), `false` = kiriman ulang yang mengembalikan hasil yang sama (200). */
  readonly hasil: HasilImpor;
  readonly baru: boolean;
}

const PESAN_KODE: Record<string, string> = {
  [KODE_IMPOR_BERUBAH]:
    "Data peserta atau anggota grup berubah sejak pratinjau dibuat. Pratinjau terbaru sudah dimuat; periksa lagi lalu konfirmasi.",
  [KODE_ID_IMPOR_DIPAKAI]: "Impor ini sudah tercatat sebelumnya dengan berkas lain. Muat pratinjau baru lalu konfirmasi.",
};

const PESAN_STATUS: Record<number, string> = {
  404: "Grup tujuan tidak ditemukan atau sudah dihapus. Pilih grup lain atau impor tanpa grup.",
  413: "Berkas lebih dari 2 MB. Bagi menjadi beberapa berkas berisi paling banyak 2.000 peserta.",
  415: "Format berkas tidak didukung. Gunakan Buku Kerja Excel (.xlsx) tanpa password, atau CSV UTF-8. Berkas .xls lama, .xlsb, dan .ods tidak diterima.",
  422: "Berkas tidak dapat diproses. Periksa berkas lalu coba lagi.",
};

/** Galat API impor. Pesan berkas dari server dibentuk dari kode dan nomor baris saja (tanpa isi sel). */
export function galatImpor(status: number, badan: unknown): GagalImpor {
  const umum = galat(status, badan);
  const g = bacaGalat(badan);
  const berkas = status === 422 ? g.errors.find((e) => e.field === "file") : undefined;
  const pesan =
    berkas?.message ?? (umum.kode === null ? undefined : PESAN_KODE[umum.kode]) ?? PESAN_STATUS[status] ?? umum.pesan;
  return { ...umum, pesan, kodeBerkas: berkas?.code ?? null };
}

export interface KlienImpor {
  /** Pratinjau per baris; tidak ada yang tersimpan (AC1). */
  pratinjau(berkas: Blob, grupId: string | null): Promise<HasilKlien<PratinjauImpor>>;
  /** Konfirmasi dengan berkas yang sama, `preview_version`, dan ID impor UUIDv7 dari klien (KU-05). */
  konfirmasi(berkas: Blob, p: { readonly id: string; readonly versi: string; readonly grupId: string | null }): Promise<HasilKlien<Konfirmasi>>;
}

/**
 * Jenis media dari isi berkas, bukan nama: tanda tangan ZIP (`PK\x03\x04`) = XLSX, selain itu CSV. Server tetap
 * menentukan jenis dari isi; label ini hanya gerbang jenis media API.
 */
export async function jenisMedia(berkas: Blob): Promise<string> {
  const awal = new Uint8Array(await berkas.slice(0, 4).arrayBuffer());
  const zip = awal.length === 4 && awal[0] === 0x50 && awal[1] === 0x4b && awal[2] === 0x03 && awal[3] === 0x04;
  return zip ? JENIS_XLSX : "text/csv; charset=utf-8";
}

/**
 * Klien dari browser lewat BFF. Badan = berkas CSV atau XLSX apa adanya (`Content-Type` dari [`jenisMedia`]), parameter di query; token
 * CSRF sesi di `X-CSRF-Token`; `cache: "no-store"`. Berkas tidak pernah disimpan di `localStorage`/`sessionStorage`.
 */
export function buatKlienImpor(csrfToken: string, opsi: OpsiKlien = {}): KlienImpor {
  const basis = opsi.basis ?? BASIS_BFF;
  const ambil = opsi.fetch ?? ((...a: Parameters<typeof fetch>) => fetch(...a));
  const kirim = async <T>(path: string, query: Record<string, string>, berkas: Blob, olah: (r: Response, badan: unknown) => T): Promise<HasilKlien<T>> => {
    const q = new URLSearchParams(query).toString();
    let r: Response;
    let badan: unknown;
    try {
      const jenis = await jenisMedia(berkas);
      r = await ambil(`${basis}${path}${q === "" ? "" : `?${q}`}`, {
        method: "POST",
        headers: { "content-type": jenis, "x-csrf-token": csrfToken, accept: "application/json" },
        body: berkas,
        cache: "no-store",
        credentials: "same-origin",
      });
    } catch {
      return { ...galat(503, null), kodeBerkas: null };
    }
    try {
      badan = await r.json();
    } catch {
      badan = null;
    }
    if (!r.ok) return galatImpor(r.status, badan);
    return { ok: true, data: olah(r, badan) };
  };
  return {
    pratinjau: (berkas, grupId) =>
      kirim(
        "/v1/corporate/participant-import-previews",
        grupId === null ? {} : { participant_group_id: grupId },
        berkas,
        (_r, b) => bacaData(b) as PratinjauImpor,
      ),
    konfirmasi: (berkas, p) =>
      kirim(
        "/v1/corporate/participant-imports",
        {
          participant_import_id: p.id,
          preview_version: p.versi,
          ...(p.grupId === null ? {} : { participant_group_id: p.grupId }),
        },
        berkas,
        (r, b) => ({ hasil: bacaData(b) as HasilImpor, baru: r.status === 201 }),
      ),
  };
}
