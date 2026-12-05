import { createKorporatClient, RC, bacaData, bacaGalat, type KorporatComponents } from "@rs/api-client";
import { BASIS_BFF, type Gagal, type Hasil } from "../hr/klien.ts";
import { hapusNiat, penyimpananSesi, type JawabanRekan, type PenyimpananNiat } from "./niat.ts";

type S = KorporatComponents["schemas"];

export type DaftarPemulihan = S["HrRecoveryListDto"];
export type PermintaanRekan = S["PeerRecoveryRequestDto"];
export type PermintaanSaya = S["OwnRecoveryRequestDto"];
export type StatusPemulihan = S["OwnRecoveryStatusDto"];

/** Kode 401 autentikasi ulang (jawaban rekan J1): sesi BFF tetap ada (KEPUTUSAN-1040), layar membuka "Masuk ulang". */
export const KODE_AUTENTIKASI_ULANG = RC.autentikasiUlang;

/** Pesan per kode (rancangan §3.3), dipilih dari kode, bukan dari isi respons mentah. */
const PESAN_KODE: Record<string, string> = {
  [RC.tidakDitemukan]: "Data tidak ditemukan.",
  [RC.konflikStatus]: "Permintaan ini sudah selesai atau sudah Anda jawab.",
  // Tanpa rincian syarat saksi yang gagal (KEPUTUSAN-948).
  [RC.pemisahanTugasPemulihan]: "Anda tidak dapat menjadi saksi untuk permintaan ini.",
  [RC.csrfDitolak]: "Permintaan tidak dapat diverifikasi. Muat ulang halaman lalu coba lagi.",
};

const PESAN_STATUS: Record<number, string> = {
  401: "Sesi Anda berakhir. Masuk lagi untuk melanjutkan.",
  403: "Perusahaan Anda belum aktif, sehingga menu ini belum dapat dipakai.",
  404: "Data tidak ditemukan.",
  503: "Layanan sedang tidak tersedia. Coba lagi nanti.",
};

export function galatPemulihan(status: number, badan: unknown): Gagal {
  const kode = bacaGalat(badan).kode;
  const pesan = (kode === null ? undefined : PESAN_KODE[kode]) ?? PESAN_STATUS[status] ?? "Permintaan gagal. Coba lagi.";
  return { ok: false, status, kode, pesan };
}

/** 401 berkode `2008`: login ulang, bukan sesi berakhir. */
export const perluMasukUlang = (g: Gagal): boolean => g.status === 401 && g.kode === KODE_AUTENTIKASI_ULANG;

export interface KlienPemulihan {
  daftar(): Promise<Hasil<DaftarPemulihan>>;
  jawab(requestId: string, jawaban: JawabanRekan): Promise<Hasil<null>>;
  batalkan(requestId: string): Promise<Hasil<null>>;
}

export interface OpsiKlienPemulihan {
  readonly basis?: string;
  readonly fetch?: typeof fetch;
  /** Bawaan: `sessionStorage` peramban. */
  readonly penyimpanan?: PenyimpananNiat | null;
}

interface Respons {
  readonly data?: unknown;
  readonly error?: unknown;
  readonly response: Response;
}

/**
 * Klien pemulihan akses HR dari browser lewat BFF (token CSRF sesi di `X-CSRF-Token`). Setiap 401 selain `2008`
 * menghapus niat jawaban rekan yang tertunda (review keamanan S-07).
 */
export function buatKlienPemulihan(csrfToken: string, opsi: OpsiKlienPemulihan = {}): KlienPemulihan {
  const fetchBff = opsi.fetch;
  const penyimpanan = opsi.penyimpanan === undefined ? penyimpananSesi() : opsi.penyimpanan;
  const c = createKorporatClient({
    baseUrl: opsi.basis ?? BASIS_BFF,
    headers: { "x-csrf-token": csrfToken },
    ...(fetchBff === undefined ? {} : { fetch: (r: Request) => fetchBff(r) }),
  });
  const kerjakan = async <T>(jalan: () => Promise<Respons>, ambil: (data: unknown) => T): Promise<Hasil<T>> => {
    let r: Respons;
    try {
      r = await jalan();
    } catch {
      return galatPemulihan(503, null);
    }
    if (!r.response.ok) {
      const g = galatPemulihan(r.response.status, r.error);
      if (g.status === 401 && !perluMasukUlang(g)) hapusNiat(penyimpanan);
      return g;
    }
    return { ok: true, data: ambil(bacaData(r.data)) };
  };
  const path = (requestId: string) => ({ params: { path: { request_id: requestId } } });
  return {
    daftar: () => kerjakan(() => c.GET("/v1/corporate/access-recovery-requests"), (d) => d as DaftarPemulihan),
    jawab: (requestId, jawaban) =>
      kerjakan(
        () =>
          c.POST("/v1/corporate/access-recovery-requests/{request_id}/peer-responses", {
            ...path(requestId),
            body: { response: jawaban },
          }),
        () => null,
      ),
    batalkan: (requestId) =>
      kerjakan(() => c.POST("/v1/corporate/access-recovery-requests/{request_id}/cancel", path(requestId)), () => null),
  };
}
