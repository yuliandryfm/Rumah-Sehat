import { createBackofficeClient, RC, bacaData, bacaGalat, bacaHalaman, type BackofficeComponents } from "@rs/api-client";
import type { DetailKeluhan, ItemKeluhan, StatusTiket } from "./model.ts";
import { PESAN_SESI_BERAKHIR } from "../sesi.ts";

type S = BackofficeComponents["schemas"];

export interface Gagal {
  readonly ok: false;
  readonly status: number;
  readonly kode: string | null;
  readonly pesan: string;
}
export type Hasil<T> = { readonly ok: true; readonly data: T } | Gagal;

export const BASIS_BFF = "/bff";

/** Teks per kode respons (docs/05-response-codes.md). Isi galat mentah tidak pernah ditampilkan. */
const PESAN_KODE: Record<string, string> = {
  [RC.konflikStatus]: "Tiket sudah Selesai, atau statusnya baru saja berubah. Muat ulang tiket lalu coba lagi.",
  [RC.penerusanTiketNonaktif]: "Penerusan tiket ke rekanan belum diaktifkan. Hubungi tim teknis bila penerusan diperlukan.",
  [RC.terlaluBanyakPermintaan]: "Batas jumlah pesan pada tiket ini tercapai. Hubungi tim teknis bila perlu menambah pesan.",
};

const PESAN_STATUS: Record<number, string> = {
  401: PESAN_SESI_BERAKHIR,
  403: "Akun Anda tidak memiliki sub-peran Layanan Pelanggan.",
  404: "Tiket tidak ditemukan.",
  409: "Tiket sudah Selesai, atau statusnya baru saja berubah. Muat ulang tiket lalu coba lagi.",
  422: "Isian tidak valid. Periksa isian lalu coba lagi.",
  429: "Terlalu banyak permintaan. Coba lagi sebentar lagi.",
  503: "Layanan sedang tidak tersedia. Coba lagi nanti.",
};

/**
 * Galat dari respons API (ADR-034). Teks dipilih dari kode, bukan dari isi respons mentah, dan isi
 * galat tidak pernah dicatat ke console (bisa memuat data pasien).
 */
export function galat(status: number, badan: unknown): Gagal {
  const g = bacaGalat(badan);
  const kode = g.kode;
  const belumDiteruskan = g.errors.some((e) => e.field === "ticket" && e.code === "not_forwarded");
  const pesan = belumDiteruskan
    ? "Tiket belum diteruskan ke rekanan. Teruskan dulu sebelum mencatat tanggapan rekanan."
    : ((kode === null ? undefined : PESAN_KODE[kode]) ?? PESAN_STATUS[status] ?? "Permintaan gagal. Coba lagi.");
  return { ok: false, status, kode, pesan };
}

export interface Halaman {
  readonly items: readonly ItemKeluhan[];
  readonly hasMore: boolean;
  readonly nextCursor: string | null;
}

export interface KlienKeluhan {
  /** Antrean terlama dulu; tanpa `status` = semua yang belum Selesai. */
  antrean(status?: StatusTiket, cursor?: string): Promise<Hasil<Halaman>>;
  detail(id: string): Promise<Hasil<DetailKeluhan>>;
  ubahStatus(id: string, ke: StatusTiket): Promise<Hasil<S["StatusChangedDto"]>>;
  balas(id: string, teks: string): Promise<Hasil<S["MessageCreatedDto"]>>;
  teruskan(id: string, partnerId: string, catatan: string): Promise<Hasil<S["MessageCreatedDto"]>>;
  catatTanggapan(id: string, teks: string): Promise<Hasil<S["MessageCreatedDto"]>>;
}

interface Respons {
  readonly data?: unknown;
  readonly error?: unknown;
  readonly response: Response;
}

export interface OpsiKlien {
  readonly basis?: string;
  readonly fetch?: typeof fetch;
}

/** Klien dari browser lewat BFF; token CSRF sesi di `X-CSRF-Token` (token OIDC tidak ada di browser). */
export function buatKlienKeluhan(csrfToken: string, opsi: OpsiKlien = {}): KlienKeluhan {
  const fetchBff = opsi.fetch;
  const c = createBackofficeClient({
    baseUrl: opsi.basis ?? BASIS_BFF,
    headers: { "x-csrf-token": csrfToken },
    ...(fetchBff === undefined ? {} : { fetch: (r: Request) => fetchBff(r) }),
  });
  const kerjakan = async <T>(p: Promise<Respons>, ambil: (data: unknown, r: Respons) => T): Promise<Hasil<T>> => {
    let r: Respons;
    try {
      r = await p;
    } catch {
      return galat(503, null);
    }
    if (!r.response.ok) return galat(r.response.status, r.error);
    return { ok: true, data: ambil(bacaData(r.data), r) };
  };
  const path = (id: string) => ({ params: { path: { ticket_id: id } } });
  return {
    antrean: (status, cursor) =>
      kerjakan(
        c.GET("/backoffice/v1/complaints", {
          params: {
            query: { limit: 20, ...(status === undefined ? {} : { status }), ...(cursor === undefined ? {} : { cursor }) },
          },
        }),
        (_d, r) => bacaHalaman<ItemKeluhan>(r.data),
      ),
    detail: (id) => kerjakan(c.GET("/backoffice/v1/complaints/{ticket_id}", path(id)), (d) => d as DetailKeluhan),
    ubahStatus: (id, ke) =>
      kerjakan(c.POST("/backoffice/v1/complaints/{ticket_id}/status", { ...path(id), body: { to_status: ke } }), (d) => d as S["StatusChangedDto"]),
    balas: (id, teks) =>
      kerjakan(c.POST("/backoffice/v1/complaints/{ticket_id}/replies", { ...path(id), body: { body: teks } }), (d) => d as S["MessageCreatedDto"]),
    teruskan: (id, partnerId, catatan) =>
      kerjakan(
        c.POST("/backoffice/v1/complaints/{ticket_id}/forwards", {
          ...path(id),
          body: { partner_id: partnerId.trim(), partner_note: catatan },
        }),
        (d) => d as S["MessageCreatedDto"],
      ),
    catatTanggapan: (id, teks) =>
      kerjakan(
        c.POST("/backoffice/v1/complaints/{ticket_id}/partner-responses", { ...path(id), body: { body: teks } }),
        (d) => d as S["MessageCreatedDto"],
      ),
  };
}
