import { RC, bacaDaftar, bacaData, createBackofficeClient, type BackofficeComponents } from "@rs/api-client";
import { galatMutasi, type Gagal, type Hasil } from "../mutasi/klien.ts";
import { BASIS_BFF } from "../verifikasi/klien.ts";
import type { JenisKasus, PihakTerkait } from "./model.ts";

type S = BackofficeComponents["schemas"];

export type Kasus = S["ManualSettlementCaseDto"];
export type Catatan = S["ManualSettlementNoteDto"];
export type DetailCatatan = S["ManualSettlementNoteDetailDto"];
export type HasilCatatan = S["ManualSettlementNoteResultDto"];
export type Penutupan = S["ManualClosureDto"];
export type DetailPenutupan = S["ManualClosureDetailDto"];
export type HasilPenutupan = S["ManualClosureResultDto"];
export type { Gagal, Hasil };

/** Pesan per kode khusus US-1925; kode lain memakai pesan mutasi bank (galat umum Keuangan). */
const PESAN_KODE: Record<string, string> = {
  [RC.pemisahanTugasPembayaran]: "Anda yang mencatat atau mengajukan ini, jadi tidak dapat memutuskannya. Minta Keuangan lain.",
  [RC.konflikStatus]: "Data ini sudah berubah (misalnya sudah diputuskan atau sudah punya pembalik). Muat ulang halaman.",
  [RC.penutupanTidakDiizinkan]:
    "Pesanan ini tidak dapat ditutup manual pada statusnya saat ini. Penutupan hanya untuk pesanan Lunas, menunggu jadwal atau Terjadwal yang belum berubah sejak diajukan.",
  [RC.penutupanMenunggu]: "Pesanan ini sudah punya pengajuan penutupan yang menunggu persetujuan.",
};

/** Galat dari respons API (ADR-034); isi galat mentah tidak pernah ditampilkan. */
export function galatPenyelesaian(status: number, badan: unknown): Gagal {
  const g = galatMutasi(status, badan);
  const khusus = g.kode === null ? undefined : PESAN_KODE[g.kode];
  return khusus === undefined ? g : { ...g, pesan: khusus };
}

export interface IsianCatatan {
  readonly case_kind: JenisKasus;
  readonly invoice_number: string | null;
  readonly b2b_payment_receipt_id: string | null;
  readonly amount_idr: number;
  readonly counterparty_kind: PihakTerkait;
  readonly summary: string;
}

export interface IsianPenutupan {
  readonly invoice_number: string;
  readonly reason: string;
  readonly manual_settlement_note_id: string | null;
}

export interface KlienPenyelesaian {
  kasus(): Promise<Hasil<readonly Kasus[]>>;
  daftarCatatan(): Promise<Hasil<readonly Catatan[]>>;
  detailCatatan(id: string): Promise<Hasil<DetailCatatan>>;
  /** Slot unggah, unggah bukti ke object storage, lalu catat (AC1). */
  catat(isi: IsianCatatan, bukti: File): Promise<Hasil<HasilCatatan>>;
  /** Catatan pembalik atas catatan Disetujui (AC4). */
  balik(id: string, alasan: string, bukti: File): Promise<Hasil<HasilCatatan>>;
  putuskanCatatan(id: string, setuju: boolean): Promise<Hasil<HasilCatatan>>;
  bukaBukti(id: string): Promise<Hasil<{ readonly url: string }>>;
  daftarPenutupan(): Promise<Hasil<readonly Penutupan[]>>;
  detailPenutupan(id: string): Promise<Hasil<DetailPenutupan>>;
  ajukanPenutupan(isi: IsianPenutupan): Promise<Hasil<HasilPenutupan>>;
  putuskanPenutupan(id: string, setuju: boolean): Promise<Hasil<HasilPenutupan>>;
}

interface Respons {
  readonly data?: unknown;
  readonly error?: unknown;
  readonly response: Response;
}

export interface OpsiKlienPenyelesaian {
  readonly basis?: string;
  readonly fetch?: typeof fetch;
  readonly fetchUnggah?: typeof fetch;
}

/** Klien dari browser lewat BFF; token CSRF sesi di `X-CSRF-Token`. */
export function buatKlienPenyelesaian(csrfToken: string, opsi: OpsiKlienPenyelesaian = {}): KlienPenyelesaian {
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
      return galatPenyelesaian(503, null);
    }
    if (!r.response.ok) return galatPenyelesaian(r.response.status, r.error);
    return { ok: true, data: ambil(r) };
  };
  /** Unggah bukti lewat slot bertanda tangan (ADR-018): tanpa cookie dan tanpa CSRF; isi berkas diperiksa backend. */
  const unggah = async (bukti: File): Promise<Hasil<string>> => {
    const slot = await kerjakan(
      c.POST("/backoffice/v1/bank-transfer-proof-upload-slots", { body: { content_type: bukti.type, size_bytes: bukti.size } }),
      (r) => bacaData(r.data) as S["CorporateUploadSlotDto"],
    );
    if (!slot.ok) return slot;
    try {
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
      if (!res.ok) return galatPenyelesaian(503, null);
    } catch {
      return galatPenyelesaian(503, null);
    }
    return { ok: true, data: slot.data.upload_slot_id };
  };
  const catatan = (id: string) => ({ params: { path: { note_id: id } } });
  const penutupan = (id: string) => ({ params: { path: { closure_id: id } } });
  return {
    kasus: () => kerjakan(c.GET("/backoffice/v1/manual-settlement-cases"), (r) => (bacaDaftar(r.data) ?? []) as readonly Kasus[]),
    daftarCatatan: () => kerjakan(c.GET("/backoffice/v1/manual-settlement-notes"), (r) => (bacaDaftar(r.data) ?? []) as readonly Catatan[]),
    detailCatatan: (id) => kerjakan(c.GET("/backoffice/v1/manual-settlement-notes/{note_id}", catatan(id)), (r) => bacaData(r.data) as DetailCatatan),
    catat: async (isi, bukti) => {
      const slot = await unggah(bukti);
      if (!slot.ok) return slot;
      return kerjakan(
        c.POST("/backoffice/v1/manual-settlement-notes", { body: { ...isi, upload_slot_id: slot.data } }),
        (r) => bacaData(r.data) as HasilCatatan,
      );
    },
    balik: async (id, alasan, bukti) => {
      const slot = await unggah(bukti);
      if (!slot.ok) return slot;
      return kerjakan(
        c.POST("/backoffice/v1/manual-settlement-notes/{note_id}/reversal", { ...catatan(id), body: { summary: alasan, upload_slot_id: slot.data } }),
        (r) => bacaData(r.data) as HasilCatatan,
      );
    },
    putuskanCatatan: (id, setuju) =>
      kerjakan(
        c.POST("/backoffice/v1/manual-settlement-notes/{note_id}/decision", { ...catatan(id), body: { decision: setuju ? "approve" : "reject" } }),
        (r) => bacaData(r.data) as HasilCatatan,
      ),
    bukaBukti: (id) =>
      kerjakan(c.POST("/backoffice/v1/manual-settlement-notes/{note_id}/evidence-download-url", catatan(id)), (r) => ({
        url: (bacaData(r.data) as S["DocumentUrlDto"]).url,
      })),
    daftarPenutupan: () =>
      kerjakan(c.GET("/backoffice/v1/corporate-order-manual-closures"), (r) => (bacaDaftar(r.data) ?? []) as readonly Penutupan[]),
    detailPenutupan: (id) =>
      kerjakan(c.GET("/backoffice/v1/corporate-order-manual-closures/{closure_id}", penutupan(id)), (r) => bacaData(r.data) as DetailPenutupan),
    ajukanPenutupan: (isi) =>
      kerjakan(c.POST("/backoffice/v1/corporate-order-manual-closures", { body: { ...isi } }), (r) => bacaData(r.data) as HasilPenutupan),
    putuskanPenutupan: (id, setuju) =>
      kerjakan(
        c.POST("/backoffice/v1/corporate-order-manual-closures/{closure_id}/decision", {
          ...penutupan(id),
          body: { decision: setuju ? "approve" : "reject" },
        }),
        (r) => bacaData(r.data) as HasilPenutupan,
      ),
  };
}
