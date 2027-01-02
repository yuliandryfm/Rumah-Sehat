import { createBackofficeClient, RC, bacaData, bacaGalat, bacaHalaman, type BackofficeComponents } from "@rs/api-client";
import type { AlasanCabut, AlasanTolak, AngkaAntrean, DetailPermintaan, ItemPermintaan, JenisPermintaan, KelompokStatus, TandaBatas } from "./model.ts";
import { PESAN_SESI_BERAKHIR } from "../sesi.ts";

type S = BackofficeComponents["schemas"];

export interface Gagal {
  readonly ok: false;
  readonly status: number;
  readonly kode: string | null;
  readonly pesan: string;
  /** Kode galat per isian dari API (mis. `response: required`), untuk menandai isian di formulir. */
  readonly isian: Readonly<Record<string, string>>;
}
export type Hasil<T> = { readonly ok: true; readonly data: T } | Gagal;

export const BASIS_BFF = "/bff";

const PESAN_STATUS_BERUBAH = "Status permintaan baru saja berubah, mungkin oleh Petugas PDP lain. Muat ulang lalu periksa lagi.";

/** Teks per kode respons (docs/05-response-codes.md). Isi galat mentah tidak pernah ditampilkan. */
const PESAN_KODE: Record<string, string> = {
  [RC.konflikStatus]: PESAN_STATUS_BERUBAH,
  [RC.csrfDitolak]: "Sesi keamanan halaman kedaluwarsa. Muat ulang halaman lalu coba lagi.",
};

const PESAN_STATUS: Record<number, string> = {
  401: PESAN_SESI_BERAKHIR,
  403: "Akun Anda tidak memiliki sub-peran Petugas PDP.",
  404: "Permintaan tidak ditemukan.",
  409: PESAN_STATUS_BERUBAH,
  413: "Berkas bukti terlalu besar. Foto paling besar 5 MB, PDF paling besar 10 MB.",
  415: "Berkas bukti harus PDF, JPG, atau PNG tanpa konten aktif.",
  422: "Isian tidak valid. Periksa isian lalu coba lagi.",
  429: "Terlalu banyak permintaan. Coba lagi sebentar lagi.",
  503: "Layanan sedang tidak tersedia. Coba lagi nanti.",
};

/** Teks per kode galat isian (bukan teks mentah dari API). */
const PESAN_ISIAN: Record<string, string> = {
  "response:required": "Tanggapan kepada pasien wajib diisi.",
  "response:too_long": "Tanggapan paling banyak 4.000 karakter.",
  "response:invalid_format": "Tanggapan memuat karakter yang tidak diizinkan.",
  "reason_code:required": "Pilih alasan penolakan.",
  "outcome:erasure_blocked": "Permintaan penghapusan belum dapat dinyatakan Selesai. Tolak dengan alasan, atau biarkan tetap Diproses.",
  "outcome:restriction_subject_not_account_owner":
    "Pembatasan pemrosesan baru dapat diterapkan pada akun pemiliknya, belum pada anggota keluarga. Tolak dengan alasan, atau biarkan tetap Diproses.",
  "reason:not_applicable": 'Alasan "Keberatan sudah diputuskan" hanya untuk permintaan keberatan.',
  "request_number:invalid_format": "Nomor permintaan berformat DS-YYMMDD-XXXXXX.",
  "evidence_upload_slot_id:not_found": "Berkas bukti belum terunggah atau sudah kedaluwarsa. Pilih ulang berkasnya lalu kirim lagi.",
  "evidence_upload_slot_id:invalid_format": "Berkas bukti belum terunggah. Pilih ulang berkasnya lalu kirim lagi.",
  "size_bytes:out_of_range": "Berkas bukti kosong. Pilih berkas lain.",
};

/** Isian galat API yang ditampilkan di isian berkas bukti. */
export const ISIAN_BUKTI: readonly string[] = ["evidence_upload_slot_id", "content_type", "size_bytes"];

/**
 * Galat dari respons API (ADR-034). Teks dipilih dari kode, bukan dari isi respons mentah, dan isi galat tidak pernah
 * dicatat ke console (bisa memuat data pasien).
 */
export function galat(status: number, badan: unknown): Gagal {
  const g = bacaGalat(badan);
  const kode = g.kode;
  const isian: Record<string, string> = {};
  for (const e of g.errors) {
    const teks = PESAN_ISIAN[`${e.field}:${e.code}`];
    if (teks !== undefined) isian[e.field] = teks;
  }
  const pertama = Object.values(isian)[0];
  const pesan = pertama ?? (kode === null ? undefined : PESAN_KODE[kode]) ?? PESAN_STATUS[status] ?? "Permintaan gagal. Coba lagi.";
  return { ok: false, status, kode, pesan, isian };
}

export interface Halaman {
  readonly items: readonly ItemPermintaan[];
  readonly hasMore: boolean;
  readonly nextCursor: string | null;
}

export interface Saringan {
  readonly status?: KelompokStatus;
  readonly urgency?: Exclude<TandaBatas, "closed">;
  readonly requestType?: JenisPermintaan;
  readonly requestNumber?: string;
}

export interface Keputusan {
  readonly hasil: "completed" | "rejected";
  readonly alasan?: AlasanTolak;
  readonly tanggapan: string;
  /** Berkas bukti pengerjaan (US-1603 AC7), opsional: diunggah lewat slot sebelum keputusan dikirim. */
  readonly bukti?: File;
}

export interface KlienHakSubjek {
  antrean(s: Saringan, cursor?: string): Promise<Hasil<Halaman>>;
  angka(): Promise<Hasil<AngkaAntrean>>;
  detail(id: string): Promise<Hasil<DetailPermintaan>>;
  mulai(id: string): Promise<Hasil<S["DsrStatusChangedDto"]>>;
  putuskan(id: string, k: Keputusan): Promise<Hasil<S["DsrStatusChangedDto"]>>;
  /** US-1603 AC6: cabut "Pemrosesan dibatasi" lewat permintaan pembatasan/keberatan yang sudah Selesai. */
  cabutPembatasan(id: string, alasan: AlasanCabut): Promise<Hasil<S["DsrRestrictionLiftedDto"]>>;
  /** US-1603 AC7: URL unduh berumur pendek untuk berkas bukti pengerjaan (pembukaan tercatat di audit trail). */
  bukaBukti(id: string): Promise<Hasil<{ readonly url: string }>>;
}

interface Respons {
  readonly data?: unknown;
  readonly error?: unknown;
  readonly response: Response;
}

export interface OpsiKlien {
  readonly basis?: string;
  readonly fetch?: typeof fetch;
  /** Unggah langsung ke object storage (test). */
  readonly fetchUnggah?: typeof fetch;
}

/** Klien dari browser lewat BFF; token CSRF sesi di `X-CSRF-Token` (token OIDC tidak ada di browser). */
export function buatKlienHakSubjek(csrfToken: string, opsi: OpsiKlien = {}): KlienHakSubjek {
  const fetchBff = opsi.fetch;
  const fetchUnggah: typeof fetch = opsi.fetchUnggah ?? ((...a) => fetch(...a));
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
  const path = (id: string) => ({ params: { path: { request_id: id } } });
  return {
    antrean: (s, cursor) =>
      kerjakan(
        c.GET("/backoffice/v1/data-subject-requests", {
          params: {
            query: {
              limit: 20,
              ...(s.status === undefined ? {} : { status: s.status }),
              ...(s.urgency === undefined ? {} : { urgency: s.urgency }),
              ...(s.requestType === undefined ? {} : { request_type: s.requestType }),
              ...(s.requestNumber === undefined ? {} : { request_number: s.requestNumber.trim().toUpperCase() }),
              ...(cursor === undefined ? {} : { cursor }),
            },
          },
        }),
        (_d, r) => bacaHalaman<ItemPermintaan>(r.data),
      ),
    angka: () => kerjakan(c.GET("/backoffice/v1/data-subject-request-summary"), (d) => d as AngkaAntrean),
    detail: (id) => kerjakan(c.GET("/backoffice/v1/data-subject-requests/{request_id}", path(id)), (d) => d as DetailPermintaan),
    mulai: (id) => kerjakan(c.POST("/backoffice/v1/data-subject-requests/{request_id}/start", path(id)), (d) => d as S["DsrStatusChangedDto"]),
    putuskan: async (id, k) => {
      let slotBukti: string | undefined;
      if (k.bukti !== undefined) {
        const bukti = k.bukti;
        const slot = await kerjakan(
          c.POST("/backoffice/v1/data-subject-request-evidence-upload-slots", { body: { content_type: bukti.type, size_bytes: bukti.size } }),
          (d) => d as S["DsrEvidenceUploadSlotDto"],
        );
        // Hanya penolakan berkas (413 ukuran, 415 jenis, 422 isian) yang ditaruh di isian bukti; galat server lain (401, 403,
        // 5xx) tetap utuh untuk `PesanGalat`, supaya teks sesi berakhir tidak tampil di bawah isian tanpa tautan (bo35).
        if (!slot.ok) return [413, 415, 422].includes(slot.status) ? { ...slot, isian: { evidence_upload_slot_id: slot.pesan, ...slot.isian } } : slot;
        try {
          // URL bertanda tangan ke object storage (ADR-018): tanpa cookie dan tanpa CSRF. Isi berkas diperiksa backend.
          const s = slot.data;
          let res: Response;
          if (s.method === "post") {
            const f = new FormData();
            for (const p of s.fields) f.append(p.name, p.value);
            f.append("file", bukti);
            res = await fetchUnggah(s.url, { method: "POST", body: f, credentials: "omit", referrerPolicy: "no-referrer" });
          } else {
            const h = new Headers();
            for (const p of s.headers) h.set(p.name, p.value);
            res = await fetchUnggah(s.url, { method: "PUT", body: bukti, headers: h, credentials: "omit", referrerPolicy: "no-referrer" });
          }
          if (!res.ok) return gagalUnggah();
        } catch {
          return gagalUnggah();
        }
        slotBukti = slot.data.upload_slot_id;
      }
      return kerjakan(
        c.POST("/backoffice/v1/data-subject-requests/{request_id}/decision", {
          ...path(id),
          body: {
            outcome: k.hasil,
            response: k.tanggapan,
            ...(k.hasil === "rejected" && k.alasan !== undefined ? { reason_code: k.alasan } : {}),
            ...(slotBukti === undefined ? {} : { evidence_upload_slot_id: slotBukti }),
          },
        }),
        (d) => d as S["DsrStatusChangedDto"],
      );
    },
    cabutPembatasan: (id, alasan) =>
      kerjakan(
        c.POST("/backoffice/v1/data-subject-requests/{request_id}/restriction-lift", { ...path(id), body: { reason: alasan } }),
        (d) => d as S["DsrRestrictionLiftedDto"],
      ),
    bukaBukti: (id) =>
      kerjakan(c.POST("/backoffice/v1/data-subject-requests/{request_id}/evidence-download-url", path(id)), (d) => ({
        url: (d as S["DsrEvidenceUrlDto"]).url,
      })),
  };
}

const PESAN_GAGAL_UNGGAH = "Berkas bukti gagal diunggah. Periksa koneksi lalu coba lagi; keputusan belum dikirim.";

function gagalUnggah(): Gagal {
  return { ok: false, status: 503, kode: null, pesan: PESAN_GAGAL_UNGGAH, isian: { evidence_upload_slot_id: PESAN_GAGAL_UNGGAH } };
}
