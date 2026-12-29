import { RC, bacaDaftar, bacaData, bacaGalat, createBackofficeClient, type BackofficeComponents } from "@rs/api-client";
import { BASIS_BFF } from "../verifikasi/klien.ts";
import type { JenisRekanan, SumberSistem } from "./model.ts";
import { PESAN_SESI_BERAKHIR } from "../sesi.ts";

type S = BackofficeComponents["schemas"];

export type RingkasanPendaftaran = S["PartnerOnboardingSummaryDto"];
export type DetailPendaftaran = S["PartnerOnboardingDetailDto"];
export type DokumenIzin = S["LicenseDocumentDto"];

export interface GalatIsian {
  readonly field: string;
  readonly message: string;
}

export interface Gagal {
  readonly ok: false;
  readonly status: number;
  readonly kode: string | null;
  readonly pesan: string;
  readonly isian: readonly GalatIsian[];
}
export type Hasil<T> = { readonly ok: true; readonly data: T } | Gagal;

/** Teks per kode (docs/05-response-codes.md), dipilih dari kode, bukan dari isi respons mentah. */
const PESAN_KODE: Record<string, string> = {
  [RC.csrfDitolak]: "Permintaan tidak dapat diverifikasi. Muat ulang halaman lalu coba lagi.",
  [RC.konflikStatus]: "Status rekanan atau dokumen sudah berubah. Muat ulang halaman untuk melihat keadaan terbaru.",
  [RC.dataRekananBerubah]: "Data rekanan sudah diubah Verifikator lain sejak halaman ini dibuka. Muat ulang data terbaru, lalu ulangi perubahan Anda.",
};

const PESAN_STATUS: Record<number, string> = {
  401: PESAN_SESI_BERAKHIR,
  403: "Menu ini hanya untuk Verifikator.",
  404: "Data atau berkas unggahan tidak ditemukan. Bila berkas sudah lama dipilih, pilih ulang lalu simpan lagi.",
  413: "Ukuran berkas melebihi batas (foto 5 MB, PDF 10 MB).",
  415: "Berkas harus PDF, JPG, atau PNG yang sah. PDF berisi skrip atau formulir aktif ditolak.",
  422: "Isian tidak valid. Periksa isian yang ditandai.",
  429: "Terlalu banyak unggahan. Coba lagi sebentar lagi.",
  503: "Layanan sedang tidak tersedia. Coba lagi nanti.",
};

/** Galat dari respons API (ADR-034). Isi galat mentah tidak pernah ditampilkan atau dicatat; pesan isian dari server. */
export function galatPendaftaran(status: number, badan: unknown): Gagal {
  const g = bacaGalat(badan);
  const pesan = (g.kode === null ? undefined : PESAN_KODE[g.kode]) ?? PESAN_STATUS[status] ?? "Permintaan gagal. Coba lagi.";
  return { ok: false, status, kode: g.kode, pesan, isian: g.errors };
}

export interface DokumenKirim {
  readonly berkas: File;
  readonly nomor: string | null;
  readonly terbit: string | null;
  readonly berakhir: string | null;
}

export interface DataRekananKirim {
  readonly legal_name: string;
  readonly display_name: string;
  readonly partner_type: JenisRekanan;
  readonly also_outlet: boolean;
  readonly address_line: string;
  readonly province_name: string;
  readonly city_name: string;
  readonly postal_code: string | null;
  readonly time_zone: string;
  readonly system_source: SumberSistem;
}

export interface PendaftaranKirim extends DataRekananKirim {
  readonly dokumen: readonly DokumenKirim[];
}

/**
 * Ubah data pendaftaran (TD-656): data rekanan utuh + token versi dari detail yang dibuka. `konfirmasiVerifikasiUlang`
 * wajib `true` bila nama badan usaha atau jenis rekanan Aktif berubah (KEPUTUSAN-1832).
 */
export interface UbahKirim extends DataRekananKirim {
  readonly data_version: string;
  readonly konfirmasiVerifikasiUlang?: boolean;
}

export interface KlienPendaftaranRekanan {
  daftar(): Promise<Hasil<readonly RingkasanPendaftaran[]>>;
  detail(partnerId: string): Promise<Hasil<DetailPendaftaran>>;
  /** Setiap berkas: slot unggah lalu unggah ke object storage; kemudian pendaftaran disimpan (US-205 AC1). */
  daftarkan(isi: PendaftaranKirim): Promise<Hasil<{ readonly partner_id: string }>>;
  /** Ubah data rekanan Menunggu verifikasi atau Aktif (TD-656, KEPUTUSAN-1823); membalas detail terbaru. */
  ubah(partnerId: string, isi: UbahKirim): Promise<Hasil<DetailPendaftaran>>;
  bukaDokumen(dokumenId: string): Promise<Hasil<{ readonly url: string }>>;
  hapus(partnerId: string, alasan: string): Promise<Hasil<unknown>>;
  /**
   * Pemeriksaan satu dokumen izin (US-205 AC2); alasan hanya untuk penolakan. `versi` = `data_version` detail yang
   * dilihat Verifikator (TD-760): data rekanan yang berubah sejak itu ditolak `3504`.
   */
  periksaDokumen(dokumenId: string, keputusan: Keputusan, alasan: string | null, versi: string): Promise<Hasil<unknown>>;
  /** Keputusan verifikasi rekanan (US-205 AC2); alasan hanya untuk penolakan; `versi` seperti `periksaDokumen`. */
  putuskan(partnerId: string, keputusan: Keputusan, alasan: string | null, versi: string): Promise<Hasil<unknown>>;
}

export type Keputusan = "approve" | "reject";

interface Respons {
  readonly data?: unknown;
  readonly error?: unknown;
  readonly response: Response;
}

export interface OpsiKlien {
  readonly basis?: string;
  readonly fetch?: typeof fetch;
  readonly fetchUnggah?: typeof fetch;
}

/** Klien dari browser lewat BFF; token CSRF sesi di `X-CSRF-Token` (token OIDC tidak ada di browser). */
export function buatKlienPendaftaranRekanan(csrfToken: string, opsi: OpsiKlien = {}): KlienPendaftaranRekanan {
  const fetchUnggah: typeof fetch = opsi.fetchUnggah ?? ((...a) => fetch(...a));
  const fetchBff = opsi.fetch;
  const c = createBackofficeClient({
    baseUrl: opsi.basis ?? BASIS_BFF,
    headers: { "x-csrf-token": csrfToken },
    ...(fetchBff === undefined ? {} : { fetch: (r: Request) => fetchBff(r) }),
  });
  const kerjakan = async <T>(p: Promise<Respons>, ambil: (r: Respons) => T): Promise<Hasil<T>> => {
    let r: Respons;
    try {
      r = await p;
    } catch {
      return galatPendaftaran(503, null);
    }
    if (!r.response.ok) return galatPendaftaran(r.response.status, r.error);
    return { ok: true, data: ambil(r) };
  };
  /** Slot unggah lalu unggah berkas ke URL bertanda tangan (ADR-018): tanpa cookie dan tanpa CSRF. */
  const unggah = async (berkas: File): Promise<Hasil<string>> => {
    const slot = await kerjakan(
      c.POST("/backoffice/v1/partner-license-document-upload-slots", { body: { content_type: berkas.type, size_bytes: berkas.size } }),
      (r) => bacaData(r.data) as S["PartnerUploadSlotDto"],
    );
    if (!slot.ok) return slot;
    try {
      const s = slot.data;
      let res: Response;
      if (s.method === "post") {
        const f = new FormData();
        for (const p of s.fields) f.append(p.name, p.value);
        f.append("file", berkas);
        res = await fetchUnggah(s.url, { method: "POST", body: f, credentials: "omit", referrerPolicy: "no-referrer" });
      } else {
        const h = new Headers();
        for (const p of s.headers) h.set(p.name, p.value);
        res = await fetchUnggah(s.url, { method: "PUT", body: berkas, headers: h, credentials: "omit", referrerPolicy: "no-referrer" });
      }
      if (!res.ok) return galatPendaftaran(res.status === 413 || res.status === 400 ? 413 : 503, null);
    } catch {
      return galatPendaftaran(503, null);
    }
    return { ok: true, data: slot.data.upload_slot_id };
  };
  return {
    daftar: () => kerjakan(c.GET("/backoffice/v1/partner-onboarding"), (r) => (bacaDaftar(r.data) ?? []) as readonly RingkasanPendaftaran[]),
    detail: (id) =>
      kerjakan(c.GET("/backoffice/v1/partner-onboarding/{partner_id}", { params: { path: { partner_id: id } } }), (r) => bacaData(r.data) as DetailPendaftaran),
    daftarkan: async (isi) => {
      const slots: string[] = [];
      for (const d of isi.dokumen) {
        const s = await unggah(d.berkas);
        if (!s.ok) return s;
        slots.push(s.data);
      }
      return kerjakan(
        c.POST("/backoffice/v1/partner-onboarding", {
          body: {
            legal_name: isi.legal_name,
            display_name: isi.display_name,
            partner_type: isi.partner_type,
            also_outlet: isi.also_outlet,
            address_line: isi.address_line,
            province_name: isi.province_name,
            city_name: isi.city_name,
            ...(isi.postal_code === null ? {} : { postal_code: isi.postal_code }),
            time_zone: isi.time_zone,
            system_source: isi.system_source,
            license_documents: isi.dokumen.map((d, n) => ({
              document_type_code: "business_license" as const,
              upload_slot_id: slots[n] ?? "",
              ...(d.nomor === null ? {} : { document_number: d.nomor }),
              ...(d.terbit === null ? {} : { issued_on: d.terbit }),
              ...(d.berakhir === null ? {} : { expires_on: d.berakhir }),
            })),
          },
        }),
        (r) => ({ partner_id: (bacaData(r.data) as S["PartnerRegisteredDto"]).partner_id }),
      );
    },
    ubah: (id, isi) =>
      kerjakan(
        c.PUT("/backoffice/v1/partner-onboarding/{partner_id}", {
          params: { path: { partner_id: id } },
          body: {
            legal_name: isi.legal_name,
            display_name: isi.display_name,
            partner_type: isi.partner_type,
            also_outlet: isi.also_outlet,
            address_line: isi.address_line,
            province_name: isi.province_name,
            city_name: isi.city_name,
            ...(isi.postal_code === null ? {} : { postal_code: isi.postal_code }),
            time_zone: isi.time_zone,
            system_source: isi.system_source,
            data_version: isi.data_version,
            ...(isi.konfirmasiVerifikasiUlang === true ? { confirm_reverification: true } : {}),
          },
        }),
        (r) => bacaData(r.data) as DetailPendaftaran,
      ),
    bukaDokumen: (id) =>
      kerjakan(
        c.POST("/backoffice/v1/partner-license-documents/{license_document_id}/document-download-url", { params: { path: { license_document_id: id } } }),
        (r) => ({ url: (bacaData(r.data) as S["PartnerDocumentUrlDto"]).url }),
      ),
    periksaDokumen: (id, keputusan, alasan, versi) =>
      kerjakan(
        c.POST("/backoffice/v1/partner-license-documents/{license_document_id}/review", {
          params: { path: { license_document_id: id } },
          body: { decision: keputusan, ...(alasan === null ? {} : { rejection_reason: alasan }), data_version: versi },
        }),
        (r) => bacaData(r.data),
      ),
    putuskan: (id, keputusan, alasan, versi) =>
      kerjakan(
        c.POST("/backoffice/v1/partner-onboarding/{partner_id}/verification", {
          params: { path: { partner_id: id } },
          body: { decision: keputusan, ...(alasan === null ? {} : { reason: alasan }), data_version: versi },
        }),
        (r) => bacaData(r.data),
      ),
    hapus: (id, alasan) =>
      kerjakan(
        c.POST("/backoffice/v1/partner-onboarding/{partner_id}/delete", { params: { path: { partner_id: id } }, body: { delete_reason: alasan } }),
        (r) => bacaData(r.data),
      ),
  };
}
