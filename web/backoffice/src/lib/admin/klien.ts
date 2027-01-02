import { createBackofficeClient, RC, bacaData, bacaGalat, bacaItems, pesanPerIsian } from "@rs/api-client";
import { BASIS_BFF, type Gagal as GagalDasar, type OpsiKlien } from "../verifikasi/klien.ts";
import type { AkunAdmin, KodeAplikasiAdmin, KodeSubPeran } from "./model.ts";
import { PESAN_SESI_BERAKHIR } from "../sesi.ts";

/**
 * Galat klien admin: bentuk dasar ditambah `isian` (pesan pertama per isian, hanya untuk 422) supaya layar menaruh
 * galat isian dari server di bawah isiannya, bukan di Alert galat server (bo35).
 */
export interface Gagal extends GagalDasar {
  readonly isian?: Readonly<Record<string, string>>;
}
export type Hasil<T> = { readonly ok: true; readonly data: T } | Gagal;

/** Kode 403 BFF untuk penolakan CSRF/Origin (`web/packages/bff-auth/src/http.ts`): bukan soal sub-peran. */
export const KODE_CSRF_DITOLAK = RC.csrfDitolak;

/** Teks per kode respons 409 (docs/05-response-codes.md §6 modul 01; US-208 AC2, AC3, AC7). */
const PESAN_KODE: Record<string, string> = {
  [RC.aksiAkunSendiri]: "Anda tidak dapat mengubah sub-peran akun Anda sendiri.",
  [RC.superAdminTerakhir]: "Super Admin aktif terakhir tidak dapat dicabut.",
  [RC.auditorTerakhir]: "Auditor aktif terakhir tidak dapat dicabut.",
  [RC.konflikStatus]: "Status akun ini tidak mengizinkan aksi tersebut (sudah nonaktif atau undangannya masih diproses).",
  [KODE_CSRF_DITOLAK]: "Permintaan tidak dapat diverifikasi. Muat ulang halaman lalu coba lagi.",
};

/** Teks 409 khusus ganti aplikasi (CR-063): Super Admin/Auditor aktif terakhir dengan aplikasi Umum. */
const PESAN_APLIKASI: Record<string, string> = {
  [RC.aksiAkunSendiri]: "Anda tidak dapat mengubah aplikasi akun Anda sendiri.",
  [RC.superAdminTerakhir]: "Super Admin aktif terakhir yang memegang aplikasi Umum tidak dapat kehilangan aplikasi Umum.",
  [RC.auditorTerakhir]: "Auditor aktif terakhir yang memegang aplikasi Umum tidak dapat kehilangan aplikasi Umum.",
};

const PESAN_STATUS: Record<number, string> = {
  401: PESAN_SESI_BERAKHIR,
  403: "Akun Anda bukan Super Admin, jadi tidak dapat mengelola akun admin.",
  404: "Akun admin tidak ditemukan.",
  422: "Isian tidak valid. Periksa isian lalu coba lagi.",
  503: "Layanan sedang tidak tersedia. Coba lagi nanti.",
};

/**
 * Galat dari respons API (ADR-034). Teks dipilih dari kode dan status, bukan dari isi respons mentah, dan
 * isi galat tidak pernah dicatat ke console (permintaan memuat NIK staf).
 */
export function galatAdmin(status: number, badan: unknown): Gagal {
  const g = bacaGalat(badan);
  const kode = g.kode;
  const emailDipakai = status === 422 && g.errors.some((e) => e.field === "email" && e.code === "already_registered");
  const pesan = emailDipakai
    ? "Email ini sudah dipakai akun admin lain."
    : ((kode === null ? undefined : PESAN_KODE[kode]) ?? PESAN_STATUS[status] ?? "Permintaan gagal. Coba lagi.");
  if (status !== 422) return { ok: false, status, kode, pesan };
  const isian = pesanPerIsian(g);
  return { ok: false, status, kode, pesan, isian: emailDipakai ? { ...isian, email: pesan } : isian };
}

export interface PerubahanSubPeran {
  readonly granted: readonly KodeSubPeran[];
  readonly revoked: readonly KodeSubPeran[];
}

export interface PerubahanAplikasi {
  readonly granted: readonly KodeAplikasiAdmin[];
  readonly revoked: readonly KodeAplikasiAdmin[];
}

export interface AkunAdminBaru {
  readonly email: string;
  readonly namaLengkap: string;
  readonly subPeran: readonly KodeSubPeran[];
  /** Aplikasi Back Office (CR-063, minimal satu). */
  readonly aplikasi: readonly KodeAplikasiAdmin[];
  /** Hanya bila Verifikator dipilih. */
  readonly nikStaf?: string;
}

export interface HasilAkun {
  readonly account_id: string;
  readonly status: string;
}

/**
 * Pesan 409 `3005` khusus batal undangan (US-208 TD-653): undangan sudah diterima, sudah dibatalkan, atau akunnya
 * sudah nonaktif sejak daftar dimuat.
 */
const PESAN_BATAL_KONFLIK =
  "Undangan ini tidak dapat dibatalkan lagi: sudah diterima, sudah dibatalkan, atau akunnya sudah nonaktif. Daftar dimuat ulang untuk menampilkan status terbaru.";

export interface KlienAdmin {
  /** Mengundang admin baru (US-208 AC1); pengguna Keycloak dan email undangan dikerjakan worker IdP. */
  buat(akun: AkunAdminBaru): Promise<Hasil<HasilAkun>>;
  /** Menonaktifkan akun admin lain dengan alasan (US-208 AC2, AC5). */
  nonaktifkan(id: string, alasan: string): Promise<Hasil<HasilAkun>>;
  /** Membatalkan undangan yang belum diterima (US-208 TD-653): tautan undangan tidak berlaku, sub-peran dicabut. */
  batalkanUndangan(id: string): Promise<Hasil<HasilAkun>>;
  daftar(): Promise<Hasil<readonly AkunAdmin[]>>;
  /** Mengganti seluruh sub-peran akun; `nikStaf` hanya dikirim bila Verifikator baru diberikan. */
  ubahSubPeran(id: string, subPeran: readonly KodeSubPeran[], nikStaf?: string): Promise<Hasil<PerubahanSubPeran>>;
  /** Mengganti seluruh aplikasi Back Office akun (CR-063). */
  ubahAplikasi(id: string, aplikasi: readonly KodeAplikasiAdmin[]): Promise<Hasil<PerubahanAplikasi>>;
}

interface Respons {
  readonly data?: unknown;
  readonly error?: unknown;
  readonly response: Response;
}

/** Klien dari browser lewat BFF; token CSRF sesi di `X-CSRF-Token` (token OIDC tidak ada di browser). */
export function buatKlienAdmin(csrfToken: string, opsi: OpsiKlien = {}): KlienAdmin {
  const fetchBff = opsi.fetch;
  const c = createBackofficeClient({
    baseUrl: opsi.basis ?? BASIS_BFF,
    headers: { "x-csrf-token": csrfToken },
    ...(fetchBff === undefined ? {} : { fetch: (r: Request) => fetchBff(r) }),
  });
  const kerjakan = async <T>(p: Promise<Respons>, ambil: (badan: unknown) => T): Promise<Hasil<T>> => {
    let r: Respons;
    try {
      r = await p;
    } catch {
      return galatAdmin(503, null);
    }
    if (!r.response.ok) return galatAdmin(r.response.status, r.error);
    return { ok: true, data: ambil(r.data) };
  };
  return {
    buat: (a) =>
      kerjakan(
        c.POST("/backoffice/v1/admin-accounts", {
          body: {
            email: a.email.trim(),
            full_name: a.namaLengkap.trim(),
            sub_roles: [...a.subPeran],
            apps: [...a.aplikasi],
            ...(a.nikStaf === undefined ? {} : { staff_nik: a.nikStaf }),
          },
        }),
        (b) => bacaData(b) as HasilAkun,
      ),
    nonaktifkan: (id, alasan) =>
      kerjakan(
        c.POST("/backoffice/v1/admin-accounts/{account_id}/deactivate", {
          params: { path: { account_id: id } },
          body: { reason: alasan.trim() },
        }),
        (b) => bacaData(b) as HasilAkun,
      ),
    batalkanUndangan: async (id) => {
      const r = await kerjakan(
        c.POST("/backoffice/v1/admin-accounts/{account_id}/cancel-invitation", {
          params: { path: { account_id: id } },
        }),
        (b) => bacaData(b) as HasilAkun,
      );
      return !r.ok && r.status === 409 && r.kode === RC.konflikStatus ? { ...r, pesan: PESAN_BATAL_KONFLIK } : r;
    },
    daftar: () => kerjakan(c.GET("/backoffice/v1/admin-accounts"), (b) => bacaItems(b) as readonly AkunAdmin[]),
    ubahSubPeran: (id, subPeran, nikStaf) =>
      kerjakan(
        c.PUT("/backoffice/v1/admin-accounts/{account_id}/sub-roles", {
          params: { path: { account_id: id } },
          body: { sub_roles: [...subPeran], ...(nikStaf === undefined ? {} : { staff_nik: nikStaf }) },
        }),
        (b) => bacaData(b) as PerubahanSubPeran,
      ),
    ubahAplikasi: async (id, aplikasi) => {
      const r = await kerjakan(
        c.PUT("/backoffice/v1/admin-accounts/{account_id}/apps", {
          params: { path: { account_id: id } },
          body: { apps: [...aplikasi] },
        }),
        (b) => bacaData(b) as PerubahanAplikasi,
      );
      if (r.ok || r.status !== 409) return r;
      const pesan = PESAN_APLIKASI[r.kode ?? ""];
      return pesan === undefined ? r : { ...r, pesan };
    },
  };
}
