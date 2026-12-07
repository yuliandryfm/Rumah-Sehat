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
import type { RingkasanPeserta } from "../peserta/klien.ts";

type S = KorporatComponents["schemas"];

export type Grup = S["CorporateParticipantGroupDto"];
export type RujukanGrup = S["CorporateParticipantGroupRefDto"];
export type HasilHapusGrup = S["CorporateParticipantGroupDeletedDto"];
export type HasilUbahAnggota = S["CorporateParticipantGroupMembersChangedDto"];

/** Galat simpan/hapus grup: galat umum ditambah pesan per isian dari server (`errors[]`, ADR-034). */
export interface GagalGrup extends Gagal {
  readonly isian: Readonly<Record<string, string>>;
}
export type HasilGrup<T> = { readonly ok: true; readonly data: T } | GagalGrup;

/** Kode 409 grup (docs/05-response-codes.md, CR-051 P3). */
export const KODE_GRUP_NAMA_DUPLIKAT = RC.grupNamaDuplikat;
export const KODE_GRUP_SUDAH_DIUBAH = RC.grupSudahDiubah;
export const KODE_ID_SUDAH_DIPAKAI = RC.kunciIdempotensiDipakai;

/**
 * Teks layar menurut kode (KEPUTUSAN-1516), dipilih dari kode, bukan isi respons: 3128 memakai pesan terdaftar
 * (`docs/05-response-codes.md`); 3129 memakai kalimat layar tetap yang menyebut sebab dan langkah berikutnya.
 */
export const PESAN_NAMA_DUPLIKAT = "Nama grup sudah dipakai grup lain di perusahaan Anda";
export const PESAN_GRUP_SUDAH_DIUBAH =
  "Nama grup berubah sejak Anda membukanya. Muat ulang untuk melihat nama terbaru, lalu ulangi perubahan Anda.";
/** 404 saat menambah anggota: satu peserta terpilih sudah dihapus (grup tetap ada, KU-04). */
export const PESAN_PESERTA_TIDAK_ADA = "Salah satu peserta yang dipilih sudah tidak ada. Muat ulang daftar.";

const PESAN_KODE_GRUP: Record<string, string> = {
  [KODE_GRUP_NAMA_DUPLIKAT]: PESAN_NAMA_DUPLIKAT,
  [KODE_GRUP_SUDAH_DIUBAH]: PESAN_GRUP_SUDAH_DIUBAH,
  [KODE_ID_SUDAH_DIPAKAI]: "Grup dari formulir ini sudah tersimpan sebelumnya dengan nama lain. Periksa daftar grup sebelum membuat lagi.",
};

const PESAN_STATUS_GRUP: Record<number, string> = {
  404: "Grup atau peserta tidak ditemukan atau sudah dihapus.",
  422: "Periksa isian yang ditandai lalu coba lagi.",
};

/** Galat API grup: pesan dipilih dari kode/status; galat per isian dari `errors[]` untuk `422` dan `3128`. */
export function galatGrup(status: number, badan: unknown): GagalGrup {
  const umum = galat(status, badan);
  const kode = umum.kode;
  const pesan = (kode === null ? undefined : PESAN_KODE_GRUP[kode]) ?? PESAN_STATUS_GRUP[status] ?? umum.pesan;
  const perIsian = status === 422 || kode === KODE_GRUP_NAMA_DUPLIKAT ? pesanPerIsian(bacaGalat(badan)) : {};
  return { ...umum, pesan, isian: perIsian };
}

export type { Gagal, Hasil, HalamanApi };

interface Respons {
  readonly data?: unknown;
  readonly error?: unknown;
  readonly response: Response;
}

/** Grup per halaman di daftar grup (server: bawaan 20, maksimum 100). */
export const UKURAN_HALAMAN_GRUP = 20;
/** Anggota per halaman di detail grup. */
export const UKURAN_HALAMAN_ANGGOTA = 20;
/** Batas ID per kiriman tambah/keluarkan anggota (server: 500, KEPUTUSAN-1424). */
export const ANGGOTA_MAKS_PER_KIRIMAN = 500;
/** Batas grup per peserta saat dibuat (server: 50). */
export const GRUP_MAKS_PER_PESERTA = 50;

export interface KlienGrup {
  /** Grup perusahaan sesi, urut nama, dengan jumlah anggota (US-1919 AC1). */
  daftar(opsi?: { readonly cursor?: string; readonly limit?: number }): Promise<Hasil<HalamanApi<Grup>>>;
  detail(id: string): Promise<Hasil<Grup>>;
  /** Buat grup; `corporate_participant_group_id` UUIDv7 dari klien untuk idempotensi (AC2). */
  buat(id: string, nama: string): Promise<HasilGrup<Grup>>;
  /** Ganti nama dengan `version` dari daftar atau detail (AC4). */
  gantiNama(id: string, versi: number, nama: string): Promise<HasilGrup<Grup>>;
  /** Hapus lunak dengan alasan wajib (AC7). */
  hapus(id: string, alasan: string): Promise<HasilGrup<HasilHapusGrup>>;
  /** Anggota grup, urut nama, kontak tersamar (AC8). */
  anggota(id: string, cari?: { readonly q?: string; readonly cursor?: string }): Promise<Hasil<HalamanApi<RingkasanPeserta>>>;
  tambahAnggota(id: string, idPeserta: readonly string[]): Promise<HasilGrup<HasilUbahAnggota>>;
  keluarkanAnggota(id: string, idPeserta: readonly string[]): Promise<HasilGrup<HasilUbahAnggota>>;
}

/** Klien dari browser lewat BFF; sama dengan klien peserta (CSRF di header, `no-store`, tanpa penyimpanan peramban). */
export function buatKlienGrup(csrfToken: string, opsi: OpsiKlien = {}): KlienGrup {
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
    if (!r.response.ok) return galatGrup(r.response.status, r.error);
    return { ok: true, data: ambil(r) };
  };
  const kirim = async <T>(p: Promise<Respons>, ambil: (r: Respons) => T): Promise<HasilGrup<T>> => {
    let r: Respons;
    try {
      r = await p;
    } catch {
      return { ...galat(503, null), isian: {} };
    }
    if (!r.response.ok) return galatGrup(r.response.status, r.error);
    return { ok: true, data: ambil(r) };
  };
  const path = (id: string) => ({ params: { path: { corporate_participant_group_id: id } } });
  return {
    daftar: (o = {}) =>
      kerjakan(
        c.GET("/v1/corporate/participant-groups", {
          params: { query: { limit: o.limit ?? UKURAN_HALAMAN_GRUP, ...(o.cursor === undefined ? {} : { cursor: o.cursor }) } },
        }),
        (r) => bacaHalaman<Grup>(r.data),
      ),
    detail: (id) =>
      kerjakan(c.GET("/v1/corporate/participant-groups/{corporate_participant_group_id}", path(id)), (r) => bacaData(r.data) as Grup),
    buat: (id, nama) =>
      kirim(
        c.POST("/v1/corporate/participant-groups", { body: { corporate_participant_group_id: id, name: nama } }),
        (r) => bacaData(r.data) as Grup,
      ),
    gantiNama: (id, versi, nama) =>
      kirim(
        c.PUT("/v1/corporate/participant-groups/{corporate_participant_group_id}", { ...path(id), body: { version: versi, name: nama } }),
        (r) => bacaData(r.data) as Grup,
      ),
    hapus: (id, alasan) =>
      kirim(
        c.POST("/v1/corporate/participant-groups/{corporate_participant_group_id}/delete", { ...path(id), body: { delete_reason: alasan } }),
        (r) => bacaData(r.data) as HasilHapusGrup,
      ),
    anggota: (id, cari = {}) =>
      kerjakan(
        c.GET("/v1/corporate/participant-groups/{corporate_participant_group_id}/members", {
          params: {
            path: { corporate_participant_group_id: id },
            query: {
              limit: UKURAN_HALAMAN_ANGGOTA,
              ...(cari.q === undefined || cari.q === "" ? {} : { q: cari.q }),
              ...(cari.cursor === undefined ? {} : { cursor: cari.cursor }),
            },
          },
        }),
        (r) => bacaHalaman<RingkasanPeserta>(r.data),
      ),
    tambahAnggota: (id, idPeserta) =>
      kirim(
        c.POST("/v1/corporate/participant-groups/{corporate_participant_group_id}/members", {
          ...path(id),
          body: { corporate_participant_ids: [...idPeserta] },
        }),
        (r) => bacaData(r.data) as HasilUbahAnggota,
      ),
    keluarkanAnggota: (id, idPeserta) =>
      kirim(
        c.POST("/v1/corporate/participant-groups/{corporate_participant_group_id}/members/remove", {
          ...path(id),
          body: { corporate_participant_ids: [...idPeserta] },
        }),
        (r) => bacaData(r.data) as HasilUbahAnggota,
      ),
  };
}
