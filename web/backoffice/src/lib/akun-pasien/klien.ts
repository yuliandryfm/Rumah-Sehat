import { createBackofficeClient, RC, bacaData, bacaGalat, bacaItems } from "@rs/api-client";
import { BASIS_BFF, type Gagal, type Hasil, type OpsiKlien } from "../verifikasi/klien.ts";
import type { AkunPasien } from "./model.ts";

export type { Gagal, Hasil };

const PESAN_STATUS: Record<number, string> = {
  401: "Sesi Anda berakhir. Masuk lagi untuk melanjutkan.",
  403: "Akun Anda bukan Super Admin atau Layanan Pelanggan, jadi tidak dapat mengelola akun pasien.",
  404: "Akun pasien tidak ditemukan.",
  422: "Isian tidak valid. Periksa isian lalu coba lagi.",
  503: "Layanan sedang tidak tersedia. Coba lagi nanti.",
};

/** Pesan 409 `3005` per aksi (US-207 AC1, AC4). */
const PESAN_KONFLIK = {
  nonaktifkan:
    "Akun ini tidak dapat dinonaktifkan: sudah nonaktif, penonaktifan sebelumnya masih diproses, atau pendaftarannya belum selesai. Data dimuat ulang.",
  aktifkan:
    "Akun belum dapat diaktifkan kembali: penonaktifan sebelumnya masih diproses (coba lagi sesaat lagi) atau belum tuntas (nonaktifkan lagi dulu), akun sudah aktif, atau datanya sudah dianonimkan. Data dimuat ulang.",
} as const;

/** Galat dari respons API (ADR-034); teks dari kode dan status, isi respons tidak pernah dicatat ke console. */
export function galatAkunPasien(status: number, badan: unknown, aksi?: keyof typeof PESAN_KONFLIK): Gagal {
  const kode = bacaGalat(badan).kode;
  let pesan: string;
  if (kode === RC.csrfDitolak) {
    pesan = "Permintaan tidak dapat diverifikasi. Muat ulang halaman lalu coba lagi.";
  } else if (status === 409 && kode === RC.konflikStatus && aksi !== undefined) {
    pesan = PESAN_KONFLIK[aksi];
  } else {
    pesan = PESAN_STATUS[status] ?? "Permintaan gagal. Coba lagi.";
  }
  return { ok: false, status, kode, pesan };
}

export interface HasilStatus {
  readonly account_id: string;
  readonly status: string;
}

export interface KlienAkunPasien {
  /** Cari akun pasien dengan email lengkap (tanpa pencarian sebagian). */
  cari(email: string): Promise<Hasil<readonly AkunPasien[]>>;
  /** Menonaktifkan akun pasien dengan alasan (US-207 AC1). */
  nonaktifkan(id: string, alasan: string): Promise<Hasil<HasilStatus>>;
  /** Mengaktifkan kembali akun pasien nonaktif dengan alasan (US-207 AC4). */
  aktifkan(id: string, alasan: string): Promise<Hasil<HasilStatus>>;
}

interface Respons {
  readonly data?: unknown;
  readonly error?: unknown;
  readonly response: Response;
}

/** Klien dari browser lewat BFF; token CSRF sesi di `X-CSRF-Token` (token OIDC tidak ada di browser). */
export function buatKlienAkunPasien(csrfToken: string, opsi: OpsiKlien = {}): KlienAkunPasien {
  const fetchBff = opsi.fetch;
  const c = createBackofficeClient({
    baseUrl: opsi.basis ?? BASIS_BFF,
    headers: { "x-csrf-token": csrfToken },
    ...(fetchBff === undefined ? {} : { fetch: (r: Request) => fetchBff(r) }),
  });
  const kerjakan = async <T>(
    p: Promise<Respons>,
    ambil: (badan: unknown) => T,
    aksi?: keyof typeof PESAN_KONFLIK,
  ): Promise<Hasil<T>> => {
    let r: Respons;
    try {
      r = await p;
    } catch {
      return galatAkunPasien(503, null);
    }
    if (!r.response.ok) return galatAkunPasien(r.response.status, r.error, aksi);
    return { ok: true, data: ambil(r.data) };
  };
  return {
    cari: (email) =>
      kerjakan(
        c.POST("/backoffice/v1/patient-account-searches", { body: { email: email.trim() } }),
        (b) => bacaItems(b) as readonly AkunPasien[],
      ),
    nonaktifkan: (id, alasan) =>
      kerjakan(
        c.POST("/backoffice/v1/patient-accounts/{account_id}/deactivate", {
          params: { path: { account_id: id } },
          body: { reason: alasan.trim() },
        }),
        (b) => bacaData(b) as HasilStatus,
        "nonaktifkan",
      ),
    aktifkan: (id, alasan) =>
      kerjakan(
        c.POST("/backoffice/v1/patient-accounts/{account_id}/reactivate", {
          params: { path: { account_id: id } },
          body: { reason: alasan.trim() },
        }),
        (b) => bacaData(b) as HasilStatus,
        "aktifkan",
      ),
  };
}
