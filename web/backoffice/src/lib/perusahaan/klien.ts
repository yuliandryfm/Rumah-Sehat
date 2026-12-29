import { createBackofficeClient, RC, bacaData, bacaGalat, bacaHalaman, bacaItems, pesanPerIsian } from "@rs/api-client";
import type { BackofficeComponents } from "@rs/api-client";
import { galat, BASIS_BFF, type Gagal, type Hasil, type OpsiKlien } from "../verifikasi/klien.ts";
import type {
  AlasanTolakPerusahaan,
  DetailPerusahaan,
  DokumenUrl,
  IsianBuatPerusahaan,
  ItemAntreanPerusahaan,
  JenisDokumen,
  KeputusanPerusahaan,
  PerusahaanDibuat,
} from "./model.ts";
import { PESAN_SESI_BERAKHIR } from "../sesi.ts";

type SlotUnggah = BackofficeComponents["schemas"]["CorporateUploadSlotDto"];

/** Gagal membuat perusahaan, dengan pesan per isian dari 422 (mis. `documents.nib`: berkas kedaluwarsa). */
export interface GagalBuat extends Gagal {
  readonly isian?: Readonly<Record<string, string>>;
}

/** Hasil `buat()`: sukses, atau gagal dengan pesan per isian bila ada. */
export type HasilBuat = { readonly ok: true; readonly data: PerusahaanDibuat } | GagalBuat;

export interface OpsiKlienPerusahaan extends OpsiKlien {
  /** Fetch ke URL bertanda tangan object storage (bukan BFF). */
  readonly fetchUnggah?: typeof fetch;
  readonly batasUnggahMs?: number;
}

export type { Gagal, Hasil };

/** Kode 403 BFF untuk penolakan CSRF/Origin (`web/packages/bff-auth/src/http.ts`): bukan soal sub-peran. */
export const KODE_CSRF_DITOLAK = RC.csrfDitolak;

/** Kode 409 pembuatan perusahaan (`docs/05-response-codes.md`, US-1903 AC1/AC4). */
export const KODE_NIB_TERDAFTAR = RC.nibTerdaftar;
export const KODE_EMAIL_HR_DIPAKAI = RC.emailHrDipakai;
/** 409: persetujuan sebelum NIB, NPWP, dan bukti kewenangan lengkap (F1-T102). */
export const KODE_DOKUMEN_BELUM_LENGKAP = RC.dokumenBelumLengkap;
/** 409: dokumen berubah sejak detail dilihat; muat ulang lalu putuskan kembali (F1-T102). */
export const KODE_DOKUMEN_BERUBAH = RC.dokumenBerubah;
/** 409: NIB sudah dipakai perusahaan Aktif lain; pengajuan tidak dapat disetujui (CR-035). */
export const KODE_NIB_DIPAKAI_AKTIF = RC.nibDipakaiAktif;

/** Teks per kode respons (409 `RC.konflikStatus` US-1902 AC4; 403 `RC.csrfDitolak` dari BFF). */
const PESAN_KODE: Record<string, string> = {
  [KODE_CSRF_DITOLAK]: "Permintaan tidak dapat diverifikasi. Muat ulang halaman lalu coba lagi.",
  [KODE_NIB_TERDAFTAR]: "NIB sudah terdaftar. Hubungi Layanan Pelanggan bila perusahaan ini belum pernah didaftarkan.",
  [KODE_EMAIL_HR_DIPAKAI]: "Email HR sudah dipakai akun lain di portal perusahaan. Gunakan email HR yang lain.",
  [RC.konflikStatus]: "Pengajuan sudah diputuskan Verifikator lain. Keputusan pertama yang tersimpan yang berlaku.",
  [KODE_DOKUMEN_BELUM_LENGKAP]: "Dokumen belum lengkap. NIB, NPWP, dan bukti kewenangan wajib ada sebelum disetujui.",
  [KODE_NIB_DIPAKAI_AKTIF]:
    "NIB sudah dipakai perusahaan Aktif lain, jadi pengajuan ini tidak dapat disetujui. Periksa kepemilikan NIB; bila tidak berhak, tolak dengan alasan yang sesuai.",
  [KODE_DOKUMEN_BERUBAH]: "Pengajuan perusahaan berubah sejak Anda membukanya (dokumen diganti, atau data dikoreksi dan diajukan ulang oleh HR). Detail dimuat ulang dan dokumen yang terbuka ditutup; periksa data, buka dokumen kembali, lalu putuskan.",
};

const PESAN_STATUS: Record<number, string> = {
  401: PESAN_SESI_BERAKHIR,
  403: "Akun Anda tidak memiliki sub-peran Verifikator.",
  404: "Perusahaan atau dokumen tidak ditemukan.",
  413: "Ukuran berkas melebihi batas. Foto JPG atau PNG paling besar 5 MiB, PDF paling besar 10 MiB.",
  415: "Berkas tidak dapat diterima. Unggah hasil pindaian atau foto dokumen dalam format JPG, PNG, atau PDF.",
  422: "Isian tidak valid. Periksa isian lalu coba lagi.",
  429: "Terlalu banyak permintaan. Coba lagi sebentar lagi.",
  503: "Layanan sedang tidak tersedia. Coba lagi nanti.",
};

/** Teks dipilih dari kode, bukan dari isi respons mentah (isi dan NPWP tidak pernah dicatat ke console). */
export function galatPerusahaan(status: number, badan: unknown): Gagal {
  const dasar = galat(status, badan);
  const pesan = (dasar.kode === null ? undefined : PESAN_KODE[dasar.kode]) ?? PESAN_STATUS[status] ?? "Permintaan gagal. Coba lagi.";
  return { ...dasar, pesan };
}

export interface HalamanPerusahaan {
  readonly items: readonly ItemAntreanPerusahaan[];
  readonly hasMore: boolean;
  readonly nextCursor: string | null;
}

export interface KlienPerusahaan {
  antrean(cursor?: string): Promise<Hasil<HalamanPerusahaan>>;
  alasan(): Promise<Hasil<readonly AlasanTolakPerusahaan[]>>;
  /** Membuka detail (NIB dan NPWP lengkap untuk Verifikator). */
  detail(id: string): Promise<Hasil<DetailPerusahaan>>;
  /** URL unduh berumur pendek; E-05 tercatat di server sebelum URL terbit. */
  dokumenUrl(id: string, jenis: JenisDokumen): Promise<Hasil<DokumenUrl>>;
  /** `versiDokumen` = `documents_version` dari detail yang dilihat Verifikator (keputusan terikat versi dokumen). */
  setujui(id: string, versiDokumen: string): Promise<Hasil<KeputusanPerusahaan>>;
  tolak(id: string, kodeAlasan: string, versiDokumen: string): Promise<Hasil<KeputusanPerusahaan>>;
  /**
   * Membuat perusahaan Aktif beserta dokumen NIB, NPWP, dan bukti kewenangan, lalu mengundang HR pertama (US-1903 AC1):
   * setiap berkas diunggah lewat slot langsung ke object storage, lalu ketiga ID slot dikirim bersama isian. Isian dan
   * URL unggah tidak pernah dicatat ke console.
   */
  buat(isian: IsianBuatPerusahaan, berkas: Readonly<Record<JenisDokumen, File>>): Promise<HasilBuat>;
}

interface Respons {
  readonly data?: unknown;
  readonly error?: unknown;
  readonly response: Response;
}

/** Klien dari browser lewat BFF; token CSRF sesi di `X-CSRF-Token` (token OIDC tidak ada di browser). */
export function buatKlienPerusahaan(csrfToken: string, opsi: OpsiKlienPerusahaan = {}): KlienPerusahaan {
  const fetchBff = opsi.fetch;
  const fetchUnggah: typeof fetch = opsi.fetchUnggah ?? ((...a) => fetch(...a));
  const batasUnggah = opsi.batasUnggahMs ?? 60_000;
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
      return galatPerusahaan(503, null);
    }
    if (!r.response.ok) return galatPerusahaan(r.response.status, r.error);
    return { ok: true, data: ambil(bacaData(r.data), r) };
  };
  const path = (id: string) => ({ params: { path: { corporate_client_id: id } } });
  return {
    antrean: (cursor) =>
      kerjakan(
        c.GET("/backoffice/v1/corporate-verifications", { params: { query: { limit: 20, ...(cursor === undefined ? {} : { cursor }) } } }),
        (_d, r) => bacaHalaman<ItemAntreanPerusahaan>(r.data),
      ),
    alasan: () => kerjakan(c.GET("/backoffice/v1/corporate-verification-reasons"), (_d, r) => bacaItems(r.data) as readonly AlasanTolakPerusahaan[]),
    detail: (id) => kerjakan(c.GET("/backoffice/v1/corporate-verifications/{corporate_client_id}", path(id)), (d) => d as DetailPerusahaan),
    dokumenUrl: (id, jenis) =>
      kerjakan(
        c.POST("/backoffice/v1/corporate-verifications/{corporate_client_id}/documents/{document_kind}/download-url", {
          params: { path: { corporate_client_id: id, document_kind: jenis } },
        }),
        (d) => d as DokumenUrl,
      ),
    setujui: (id, versiDokumen) =>
      kerjakan(
        c.POST("/backoffice/v1/corporate-verifications/{corporate_client_id}/approve", {
          ...path(id),
          body: { documents_version: versiDokumen },
        }),
        (d) => d as KeputusanPerusahaan,
      ),
    tolak: (id, kodeAlasan, versiDokumen) =>
      kerjakan(
        c.POST("/backoffice/v1/corporate-verifications/{corporate_client_id}/reject", {
          ...path(id),
          body: { reason_code: kodeAlasan, documents_version: versiDokumen },
        }),
        (d) => d as KeputusanPerusahaan,
      ),
    buat: async (isian, berkas) => {
      const slot: Record<JenisDokumen, string> = { nib: "", npwp: "", authority_proof: "" };
      for (const jenis of ["nib", "npwp", "authority_proof"] as const) {
        const f = berkas[jenis];
        const s = await kerjakan(
          c.POST("/backoffice/v1/corporate-client-document-upload-slots", { body: { content_type: f.type, size_bytes: f.size } }),
          (d) => d as SlotUnggah,
        );
        if (!s.ok) return s;
        try {
          // URL bertanda tangan adalah rahasia berumur pendek: tidak dicatat dan tidak ditampilkan.
          const sinyal = AbortSignal.timeout(batasUnggah);
          let res: Response;
          if (s.data.method === "post") {
            const form = new FormData();
            for (const p of s.data.fields) form.append(p.name, p.value);
            form.append("file", f);
            res = await fetchUnggah(s.data.url, { method: "POST", body: form, credentials: "omit", referrerPolicy: "no-referrer", signal: sinyal });
          } else {
            const h = new Headers();
            for (const p of s.data.headers) h.set(p.name, p.value);
            res = await fetchUnggah(s.data.url, { method: "PUT", body: f, headers: h, credentials: "omit", referrerPolicy: "no-referrer", signal: sinyal });
          }
          // Status 0: penolakan object storage bukan sesi berakhir atau akses ditolak.
          if (!res.ok) return { ok: false, status: 0, kode: null, pesan: "Berkas dokumen gagal diunggah. Pilih berkas lalu coba lagi." };
        } catch {
          return galatPerusahaan(503, null);
        }
        slot[jenis] = s.data.upload_slot_id;
      }
      let r: Respons;
      try {
        r = await c.POST("/backoffice/v1/corporate-clients", {
          body: {
            legal_name: isian.legal_name.trim(),
            nib: isian.nib.trim(),
            npwp: isian.npwp.trim(),
            office_address: isian.office_address.trim(),
            office_phone: isian.office_phone.trim(),
            hr_email: isian.hr_email.trim(),
            documents: slot,
          },
        });
      } catch {
        return galatPerusahaan(503, null);
      }
      if (!r.response.ok) {
        const g = galatPerusahaan(r.response.status, r.error);
        return r.response.status === 422 ? { ...g, isian: pesanPerIsian(bacaGalat(r.error)) } : g;
      }
      return { ok: true, data: bacaData(r.data) as PerusahaanDibuat };
    },
  };
}
