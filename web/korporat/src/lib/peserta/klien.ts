import {
  RC,
  bacaData,
  bacaGalat,
  bacaHalaman,
  createKorporatClient,
  pesanPerIsian,
  type HalamanApi,
  type KorporatComponents,
} from "@rs/api-client";
import { BASIS_BFF, galat, type Gagal, type Hasil, type OpsiKlien } from "../hr/klien.ts";

type S = KorporatComponents["schemas"];

export type RingkasanPeserta = S["CorporateParticipantSummaryDto"];
export type DetailPeserta = S["CorporateParticipantDto"];
export type IsianTambahPeserta = S["CorporateParticipantCreateRequest"];
export type IsianUbahPeserta = S["CorporateParticipantUpdateRequest"];
export type HasilHapusPeserta = S["CorporateParticipantDeletedDto"];

/** Galat simpan/hapus: galat umum ditambah pesan per isian dari server (`errors[]`, ADR-034). */
export interface GagalPeserta extends Gagal {
  readonly isian: Readonly<Record<string, string>>;
}
export type HasilPeserta<T> = { readonly ok: true; readonly data: T } | GagalPeserta;

/** Hasil tambah: `baru` = peserta dibuat (201); `false` = kiriman ulang yang mengembalikan peserta yang sama (200, KU-05). */
export interface HasilTambah {
  readonly peserta: DetailPeserta;
  readonly baru: boolean;
}

/** Kode 409 peserta (docs/05-response-codes.md, CR-051 P1). */
export const KODE_PESERTA_DUPLIKAT = RC.pesertaDuplikat;
export const KODE_PESERTA_SUDAH_DIUBAH = RC.pesertaSudahDiubah;
export const KODE_ID_SUDAH_DIPAKAI = RC.kunciIdempotensiDipakai;

/** Pesan konflik versi (US-1918 AC9): sebab dan langkah berikutnya, tanpa data peserta. */
export const PESAN_SUDAH_DIUBAH =
  "Data peserta ini sudah diubah HR lain sejak Anda membukanya. Muat ulang untuk melihat data terbaru, lalu ulangi perubahan Anda.";

/** Teks per kode, dipilih dari kode (bukan isi respons mentah). */
const PESAN_KODE_PESERTA: Record<string, string> = {
  [KODE_PESERTA_DUPLIKAT]: "Isian yang ditandai sudah dipakai peserta lain di perusahaan Anda. Periksa lalu ubah isian itu.",
  [KODE_PESERTA_SUDAH_DIUBAH]: PESAN_SUDAH_DIUBAH,
  [KODE_ID_SUDAH_DIPAKAI]:
    "Peserta dari formulir ini sudah tersimpan sebelumnya dengan data berbeda. Periksa daftar peserta sebelum menambah lagi.",
};

const PESAN_STATUS_PESERTA: Record<number, string> = {
  404: "Peserta tidak ditemukan atau sudah dihapus.",
  422: "Periksa isian yang ditandai lalu coba lagi.",
};

/** Galat API peserta: pesan dipilih dari kode/status, galat per isian dari `errors[]` untuk `422` dan `3126`. */
export function galatPeserta(status: number, badan: unknown): GagalPeserta {
  const umum = galat(status, badan);
  const kode = umum.kode;
  const pesan = (kode === null ? undefined : PESAN_KODE_PESERTA[kode]) ?? PESAN_STATUS_PESERTA[status] ?? umum.pesan;
  const perIsian = status === 422 || kode === KODE_PESERTA_DUPLIKAT ? pesanPerIsian(bacaGalat(badan)) : {};
  return { ...umum, pesan, isian: perIsian };
}

export type { Gagal, Hasil, HalamanApi };

interface Respons {
  readonly data?: unknown;
  readonly error?: unknown;
  readonly response: Response;
}

/** Jumlah peserta per halaman daftar (US-1918 AC1: bawaan 20, server maksimum 100). */
export const UKURAN_HALAMAN = 20;

export interface CariPeserta {
  /** Teks pencarian (nama, email, nomor HP, nomor induk karyawan); kosong = semua. */
  readonly q?: string;
  /** `nextCursor` halaman sebelumnya. */
  readonly cursor?: string;
  /** Hanya anggota grup ini (CR-051 P3); tidak bersama `tanpaGrup`. */
  readonly grupId?: string;
  /** Hanya peserta yang belum masuk grup mana pun. */
  readonly tanpaGrup?: boolean;
  /** Ukuran halaman bila bukan {@link UKURAN_HALAMAN} (mis. pemilih anggota). */
  readonly limit?: number;
}

export interface KlienPeserta {
  /** Peserta perusahaan sesi, urut nama, kontak tersamar (US-1918 AC1-AC2). */
  daftar(cari?: CariPeserta): Promise<Hasil<HalamanApi<RingkasanPeserta>>>;
  /** Detail lengkap satu peserta (E-05 di server, US-1918 AC7). Peserta perusahaan lain dijawab 404 (AC11). */
  detail(id: string): Promise<Hasil<DetailPeserta>>;
  /** Tambah peserta; `corporate_participant_id` UUIDv7 dari klien untuk idempotensi (AC3, AC13). */
  tambah(isian: IsianTambahPeserta): Promise<HasilPeserta<HasilTambah>>;
  /** Ubah seluruh data dengan `version` dari detail (AC8, AC9). */
  ubah(id: string, isian: IsianUbahPeserta): Promise<HasilPeserta<DetailPeserta>>;
  /** Hapus lunak dengan alasan wajib (AC10, KEPUTUSAN-1453). */
  hapus(id: string, alasan: string): Promise<HasilPeserta<HasilHapusPeserta>>;
}

/**
 * Klien dari browser lewat BFF; token CSRF sesi di `X-CSRF-Token` (token OIDC tidak ada di browser). Data peserta
 * hanya disimpan di memori halaman: tidak ada `localStorage`/`sessionStorage`, dan detail diminta `cache: "no-store"`
 * (KEPUTUSAN-1422; BFF dan API juga menjawab `Cache-Control: no-store`).
 */
export function buatKlienPeserta(csrfToken: string, opsi: OpsiKlien = {}): KlienPeserta {
  const fetchBff = opsi.fetch;
  const c = createKorporatClient({
    baseUrl: opsi.basis ?? BASIS_BFF,
    headers: { "x-csrf-token": csrfToken },
    cache: "no-store",
    ...(fetchBff === undefined ? {} : { fetch: (r: Request) => fetchBff(r) }),
  });
  const kerjakan = async <T>(p: Promise<Respons>, ambil: (r: Respons) => T): Promise<Hasil<T>> => {
    let r: Respons;
    try {
      r = await p;
    } catch {
      return galat(503, null);
    }
    if (!r.response.ok) return galatPeserta(r.response.status, r.error);
    return { ok: true, data: ambil(r) };
  };
  const kirim = async <T>(p: Promise<Respons>, ambil: (r: Respons) => T): Promise<HasilPeserta<T>> => {
    let r: Respons;
    try {
      r = await p;
    } catch {
      return { ...galat(503, null), isian: {} };
    }
    if (!r.response.ok) return galatPeserta(r.response.status, r.error);
    return { ok: true, data: ambil(r) };
  };
  return {
    daftar: (cari = {}) =>
      kerjakan(
        c.GET("/v1/corporate/participants", {
          params: {
            query: {
              limit: cari.limit ?? UKURAN_HALAMAN,
              ...(cari.grupId === undefined ? {} : { group_id: cari.grupId }),
              ...(cari.tanpaGrup === true ? { ungrouped: true } : {}),
              ...(cari.q === undefined || cari.q === "" ? {} : { q: cari.q }),
              ...(cari.cursor === undefined ? {} : { cursor: cari.cursor }),
            },
          },
        }),
        (r) => bacaHalaman<RingkasanPeserta>(r.data),
      ),
    detail: (id) =>
      kerjakan(
        c.GET("/v1/corporate/participants/{corporate_participant_id}", {
          params: { path: { corporate_participant_id: id } },
        }),
        (r) => bacaData(r.data) as DetailPeserta,
      ),
    tambah: (isian) =>
      kirim(c.POST("/v1/corporate/participants", { body: isian }), (r) => ({
        peserta: bacaData(r.data) as DetailPeserta,
        baru: r.response.status === 201,
      })),
    ubah: (id, isian) =>
      kirim(
        c.PUT("/v1/corporate/participants/{corporate_participant_id}", {
          params: { path: { corporate_participant_id: id } },
          body: isian,
        }),
        (r) => bacaData(r.data) as DetailPeserta,
      ),
    hapus: (id, alasan) =>
      kirim(
        c.POST("/v1/corporate/participants/{corporate_participant_id}/delete", {
          params: { path: { corporate_participant_id: id } },
          body: { delete_reason: alasan },
        }),
        (r) => bacaData(r.data) as HasilHapusPeserta,
      ),
  };
}
