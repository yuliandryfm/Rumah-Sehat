import { createBackofficeClient, RC, bacaData, bacaGalat, bacaHalaman, pesanPerIsian } from "@rs/api-client";
import { BASIS_BFF, type OpsiKlien } from "../verifikasi/klien.ts";
import { TEKS, type AlasanTolak, type BadanCatat, type BadanVerifikasi, type DetailPemulihan, type DokumenUrl, type ItemPemulihan, type Saringan } from "./model.ts";
import { PESAN_SESI_BERAKHIR } from "../sesi.ts";

export interface Gagal {
  readonly ok: false;
  readonly status: number;
  readonly kode: string | null;
  readonly pesan: string;
  /** Pesan per isian dari `errors[]` (422). */
  readonly isian: Readonly<Record<string, string>>;
}
export type Hasil<T> = { readonly ok: true; readonly data: T } | Gagal;

/** Konteks pesan: formulir catat dan persetujuan punya teks khusus (rancangan §3.4). */
export type KonteksGalat = "umum" | "catat" | "setujui";

/** Teks per kode respons (rancangan §3.4 tabel kode; `docs/05-response-codes.md`). */
const PESAN_KODE: Record<string, string> = {
  [RC.csrfDitolak]: "Permintaan tidak dapat diverifikasi. Muat ulang halaman lalu coba lagi.",
  [RC.konflikStatus]: TEKS.statusBerubah,
  [RC.pemulihanPemisahanTugas]: TEKS.pemisahanTugas,
  [RC.pemulihanNomorKantorBaruDiubah]: TEKS.nomorKantorBaruDiubah,
  [RC.pemulihanBukanPendaftar]: TEKS.hanyaPendaftar,
  [RC.pemulihanKonfirmasiRekanDitunggu]: TEKS.konfirmasiRekanDitunggu,
};

const PESAN_STATUS: Record<number, string> = {
  401: PESAN_SESI_BERAKHIR,
  403: TEKS.tanpaAkses,
  404: TEKS.tidakDitemukan,
  422: "Isian tidak valid. Periksa isian lalu coba lagi.",
  429: "Terlalu banyak permintaan. Coba lagi sebentar lagi.",
  503: "Layanan sedang tidak tersedia. Coba lagi nanti.",
};

/**
 * Galat dari respons API (ADR-034). Teks dipilih dari kode dan status, bukan dari isi respons mentah, dan isi galat
 * tidak pernah dicatat ke console (bisa memuat data pribadi). Formulir catat: 404 = fitur belum dinyalakan,
 * `3117` = email akun HR sama dengan email akun petugas, 429 = batas per akun. Persetujuan: 422 = bukti belum dibuka
 * atau kecocokan nama belum dinyatakan.
 */
export function galatPemulihan(status: number, badan: unknown, konteks: KonteksGalat = "umum"): Gagal {
  const g = bacaGalat(badan);
  const kode = g.kode;
  let khusus: string | undefined;
  if (konteks === "catat") {
    if (status === 404) khusus = TEKS.fiturMati;
    else if (status === 409 && kode === RC.pemulihanPemisahanTugas) khusus = TEKS.emailSendiri;
    else if (status === 429) khusus = TEKS.batasAkun;
  } else if (konteks === "setujui" && status === 422) {
    khusus = TEKS.buktiDuluan;
  }
  const pesan = khusus ?? (kode === null ? undefined : PESAN_KODE[kode]) ?? PESAN_STATUS[status] ?? "Permintaan gagal. Coba lagi.";
  return { ok: false, status, kode, pesan, isian: status === 422 ? pesanPerIsian(g) : {} };
}

export interface Halaman {
  readonly items: readonly ItemPemulihan[];
  readonly hasMore: boolean;
  readonly nextCursor: string | null;
}

export interface KlienPemulihan {
  /** Antrean (urutan dan cursor KEPUTUSAN-954); tanpa isian pemohon. */
  antrean(saringan: Saringan, cursor?: string): Promise<Hasil<Halaman>>;
  /** Membuka detail: E-05 tercatat di server. Hanya dipanggil saat staf memilih baris (K-13). */
  detail(id: string): Promise<Hasil<DetailPemulihan>>;
  /** Mencatat permintaan dari telepon/email (Layanan Pelanggan); 202 seragam. */
  catat(badan: BadanCatat): Promise<Hasil<null>>;
  ambil(id: string): Promise<Hasil<null>>;
  verifikasi(id: string, badan: BadanVerifikasi): Promise<Hasil<null>>;
  /** URL bukti kewenangan berumur pendek (rahasia: tidak disimpan, tidak dicatat). */
  buktiUrl(id: string): Promise<Hasil<DokumenUrl>>;
  /** `cocok` hanya untuk J3 (`registrant_match`); J1 tanpa badan isian. */
  setujui(id: string, cocok?: boolean): Promise<Hasil<null>>;
  tolak(id: string, alasan: AlasanTolak): Promise<Hasil<null>>;
  tutupPenyalahgunaan(id: string): Promise<Hasil<null>>;
  batalkan(id: string): Promise<Hasil<null>>;
}

interface Respons {
  readonly data?: unknown;
  readonly error?: unknown;
  readonly response: Response;
}

/** Klien dari browser lewat BFF; token CSRF sesi di `X-CSRF-Token` (token OIDC tidak ada di browser). */
export function buatKlienPemulihan(csrfToken: string, opsi: OpsiKlien = {}): KlienPemulihan {
  const fetchBff = opsi.fetch;
  const c = createBackofficeClient({
    baseUrl: opsi.basis ?? BASIS_BFF,
    headers: { "x-csrf-token": csrfToken },
    ...(fetchBff === undefined ? {} : { fetch: (r: Request) => fetchBff(r) }),
  });
  const kerjakan = async <T>(p: Promise<Respons>, ambil: (data: unknown, r: Respons) => T, konteks?: KonteksGalat): Promise<Hasil<T>> => {
    let r: Respons;
    try {
      r = await p;
    } catch {
      return galatPemulihan(503, null, konteks);
    }
    if (!r.response.ok) return galatPemulihan(r.response.status, r.error, konteks);
    return { ok: true, data: ambil(bacaData(r.data), r) };
  };
  const path = (id: string) => ({ params: { path: { request_id: id } } });
  const kosong = () => null;
  return {
    antrean: (saringan, cursor) =>
      kerjakan(
        c.GET("/backoffice/v1/corporate-access-recovery-requests", {
          params: {
            query: {
              limit: 20,
              ...(saringan.status === undefined ? {} : { status: saringan.status }),
              ...(saringan.investigate === true ? { investigate: true } : {}),
              ...(cursor === undefined ? {} : { cursor }),
            },
          },
        }),
        (_d, r) => bacaHalaman<ItemPemulihan>(r.data),
      ),
    detail: (id) => kerjakan(c.GET("/backoffice/v1/corporate-access-recovery-requests/{request_id}", path(id)), (d) => d as DetailPemulihan),
    catat: (badan) => kerjakan(c.POST("/backoffice/v1/corporate-access-recovery-requests", { body: badan }), kosong, "catat"),
    ambil: (id) => kerjakan(c.POST("/backoffice/v1/corporate-access-recovery-requests/{request_id}/claim", path(id)), kosong),
    verifikasi: (id, badan) =>
      kerjakan(c.POST("/backoffice/v1/corporate-access-recovery-requests/{request_id}/verifications", { ...path(id), body: badan }), kosong),
    buktiUrl: (id) =>
      kerjakan(c.POST("/backoffice/v1/corporate-access-recovery-requests/{request_id}/authority-proof-url", path(id)), (d) => d as DokumenUrl),
    setujui: (id, cocok) =>
      kerjakan(
        c.POST("/backoffice/v1/corporate-access-recovery-requests/{request_id}/approve", {
          ...path(id),
          body: cocok === undefined ? {} : { registrant_match: cocok },
        }),
        kosong,
        "setujui",
      ),
    tolak: (id, alasan) =>
      kerjakan(c.POST("/backoffice/v1/corporate-access-recovery-requests/{request_id}/reject", { ...path(id), body: { reason: alasan } }), kosong),
    tutupPenyalahgunaan: (id) => kerjakan(c.POST("/backoffice/v1/corporate-access-recovery-requests/{request_id}/close-as-abuse", path(id)), kosong),
    batalkan: (id) => kerjakan(c.POST("/backoffice/v1/corporate-access-recovery-requests/{request_id}/cancel", path(id)), kosong),
  };
}
