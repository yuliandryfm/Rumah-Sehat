import { createBackofficeClient, RC, bacaData, bacaHalaman, bacaItems } from "@rs/api-client";
import type { AlasanTolakPerusahaan, DokumenUrl, JenisDokumen } from "../perusahaan/model.ts";
import { galat, BASIS_BFF, type Gagal, type Hasil, type OpsiKlien } from "../verifikasi/klien.ts";
import type {
  AlasanPenetapan,
  DaftarHr,
  DetailPerubahan,
  HasilPenetapan,
  ItemAntreanPerubahan,
  KeputusanPerubahan,
  PerusahaanRingkas,
  SlotUnggah,
} from "./model.ts";
import { PESAN_SESI_BERAKHIR } from "../sesi.ts";

export type { Gagal, Hasil };

export const KODE_CSRF_DITOLAK = RC.csrfDitolak;
export const KODE_SUDAH_DIPUTUSKAN = RC.konflikStatus;
export const KODE_PEMISAHAN_TUGAS = RC.pemulihanPemisahanTugas;

/** Teks per kode respons layar ini (409 `3005`, `3116`, `3117`; 403 CSRF dari BFF). */
const PESAN_KODE: Record<string, string> = {
  [RC.csrfDitolak]: "Permintaan tidak dapat diverifikasi. Muat ulang halaman lalu coba lagi.",
  [RC.konflikStatus]:
    "Pengajuan sudah diputuskan, atau perusahaan tidak lagi Aktif. Keputusan pertama yang tersimpan yang berlaku.",
  [RC.nibDipakaiAktif]: "NIB baru sudah dipakai perusahaan Aktif lain, jadi perubahan ini tidak dapat disetujui. Tolak dengan alasan yang sesuai.",
  [RC.pemulihanPemisahanTugas]:
    "Email akun Anda sama dengan email akun HR yang bersangkutan. Minta Verifikator lain memeriksa (pemisahan tugas).",
};

const PESAN_STATUS: Record<number, string> = {
  401: PESAN_SESI_BERAKHIR,
  403: "Akun Anda tidak memiliki sub-peran Verifikator.",
  404: "Data tidak ditemukan. Muat ulang lalu coba lagi.",
  413: "Ukuran berkas melebihi batas. Foto JPG atau PNG paling besar 5 MiB, PDF paling besar 10 MiB.",
  415: "Berkas tidak dapat diterima. Unggah hasil pindaian atau foto dokumen dalam format JPG atau PNG.",
  422: "Isian tidak valid. Periksa isian lalu coba lagi.",
  429: "Terlalu banyak permintaan. Coba lagi sebentar lagi.",
  503: "Layanan sedang tidak tersedia. Coba lagi nanti.",
};

/** Teks dipilih dari kode, bukan dari isi respons mentah (NPWP dan email tidak pernah dicatat ke console). */
export function galatDataPerusahaan(status: number, badan: unknown): Gagal {
  const dasar = galat(status, badan);
  const pesan = (dasar.kode === null ? undefined : PESAN_KODE[dasar.kode]) ?? PESAN_STATUS[status] ?? "Permintaan gagal. Coba lagi.";
  return { ...dasar, pesan };
}

export interface HalamanPerubahan {
  readonly items: readonly ItemAntreanPerubahan[];
  readonly hasMore: boolean;
  readonly nextCursor: string | null;
}

export interface OpsiKlienDataPerusahaan extends OpsiKlien {
  /** Fetch ke URL bertanda tangan object storage (bukan BFF). */
  readonly fetchUnggah?: typeof fetch;
  readonly batasUnggahMs?: number;
}

export interface KlienDataPerusahaan {
  antrean(cursor?: string): Promise<Hasil<HalamanPerubahan>>;
  alasanTolak(): Promise<Hasil<readonly AlasanTolakPerusahaan[]>>;
  /** Detail berisi NIB dan NPWP lengkap; pembukaan dicatat E-05 di server. */
  detail(id: string): Promise<Hasil<DetailPerubahan>>;
  dokumenUrl(id: string, jenis: JenisDokumen): Promise<Hasil<DokumenUrl>>;
  setujui(id: string): Promise<Hasil<KeputusanPerubahan>>;
  tolak(id: string, kodeAlasan: string): Promise<Hasil<KeputusanPerubahan>>;
  cariPerusahaan(nib: string): Promise<Hasil<readonly PerusahaanRingkas[]>>;
  /** Daftar HR (email tersamar); pembukaan dicatat E-05 di server. */
  daftarHr(idPerusahaan: string): Promise<Hasil<DaftarHr>>;
  /** Unggah bukti kewenangan (slot lalu langsung ke object storage), lalu tetapkan Super Admin HR. */
  tetapkan(idPerusahaan: string, idAnggota: string, alasan: AlasanPenetapan, bukti: File): Promise<Hasil<HasilPenetapan>>;
}

interface Respons {
  readonly data?: unknown;
  readonly error?: unknown;
  readonly response: Response;
}

/** Klien dari browser lewat BFF; token CSRF sesi di `X-CSRF-Token` (token OIDC tidak ada di browser). */
export function buatKlienDataPerusahaan(csrfToken: string, opsi: OpsiKlienDataPerusahaan = {}): KlienDataPerusahaan {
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
      return galatDataPerusahaan(503, null);
    }
    if (!r.response.ok) return galatDataPerusahaan(r.response.status, r.error);
    return { ok: true, data: ambil(bacaData(r.data), r) };
  };
  const path = (id: string) => ({ params: { path: { legal_change_request_id: id } } });
  return {
    antrean: (cursor) =>
      kerjakan(
        c.GET("/backoffice/v1/corporate-legal-change-requests", { params: { query: { limit: 20, ...(cursor === undefined ? {} : { cursor }) } } }),
        (_d, r) => bacaHalaman<ItemAntreanPerubahan>(r.data),
      ),
    alasanTolak: () =>
      kerjakan(c.GET("/backoffice/v1/corporate-verification-reasons"), (_d, r) => bacaItems(r.data) as readonly AlasanTolakPerusahaan[]),
    detail: (id) =>
      kerjakan(c.GET("/backoffice/v1/corporate-legal-change-requests/{legal_change_request_id}", path(id)), (d) => d as DetailPerubahan),
    dokumenUrl: (id, jenis) =>
      kerjakan(
        c.POST("/backoffice/v1/corporate-legal-change-requests/{legal_change_request_id}/documents/{document_kind}/download-url", {
          params: { path: { legal_change_request_id: id, document_kind: jenis } },
        }),
        (d) => d as DokumenUrl,
      ),
    setujui: (id) =>
      kerjakan(c.POST("/backoffice/v1/corporate-legal-change-requests/{legal_change_request_id}/approve", path(id)), (d) => d as KeputusanPerubahan),
    tolak: (id, kodeAlasan) =>
      kerjakan(
        c.POST("/backoffice/v1/corporate-legal-change-requests/{legal_change_request_id}/reject", { ...path(id), body: { reason_code: kodeAlasan } }),
        (d) => d as KeputusanPerubahan,
      ),
    cariPerusahaan: (nib) =>
      kerjakan(c.GET("/backoffice/v1/corporate-clients", { params: { query: { nib: nib.trim() } } }), (_d, r) => bacaItems(r.data) as readonly PerusahaanRingkas[]),
    daftarHr: (id) =>
      kerjakan(
        c.GET("/backoffice/v1/corporate-clients/{corporate_client_id}/hr-members", { params: { path: { corporate_client_id: id } } }),
        (d) => d as DaftarHr,
      ),
    tetapkan: async (idPerusahaan, idAnggota, alasan, bukti) => {
      const slot = await kerjakan(
        c.POST("/backoffice/v1/corporate-super-admin-evidence-upload-slots", { body: { content_type: bukti.type, size_bytes: bukti.size } }),
        (d) => d as SlotUnggah,
      );
      if (!slot.ok) return slot;
      try {
        // URL bertanda tangan adalah rahasia berumur pendek: tidak dicatat dan tidak ditampilkan.
        const s = slot.data;
        const sinyal = AbortSignal.timeout(batasUnggah);
        let res: Response;
        if (s.method === "post") {
          const f = new FormData();
          for (const p of s.fields) f.append(p.name, p.value);
          f.append("file", bukti);
          res = await fetchUnggah(s.url, { method: "POST", body: f, credentials: "omit", referrerPolicy: "no-referrer", signal: sinyal });
        } else {
          const h = new Headers();
          for (const p of s.headers) h.set(p.name, p.value);
          res = await fetchUnggah(s.url, { method: "PUT", body: bukti, headers: h, credentials: "omit", referrerPolicy: "no-referrer", signal: sinyal });
        }
        // Status 0, bukan status object storage: 401/403 dari storage bukan sesi berakhir atau akses ditolak.
        if (!res.ok) return { ok: false, status: 0, kode: null, pesan: "Berkas bukti gagal diunggah. Pilih berkas lalu coba lagi." };
      } catch {
        return galatDataPerusahaan(503, null);
      }
      return kerjakan(
        c.POST("/backoffice/v1/corporate-clients/{corporate_client_id}/super-admin-assignments", {
          params: { path: { corporate_client_id: idPerusahaan } },
          body: { corporate_member_id: idAnggota, reason_code: alasan, upload_slot_id: slot.data.upload_slot_id },
        }),
        (d) => d as HasilPenetapan,
      );
    },
  };
}
