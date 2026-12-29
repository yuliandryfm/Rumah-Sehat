import { RC, bacaDaftar, bacaData, bacaGalat, bacaHalaman, createBackofficeClient, type BackofficeComponents } from "@rs/api-client";
import { BASIS_BFF } from "../verifikasi/klien.ts";
import type { KodeBalik, KodeTolak } from "./model.ts";
import { PESAN_SESI_BERAKHIR } from "../sesi.ts";

type S = BackofficeComponents["schemas"];

export type Mutasi = S["BankStatementEntryDto"];
export type DetailMutasi = S["BankStatementEntryDetailDto"];
export type Alokasi = S["PaymentAllocationDto"];
export type Langkah = S["PaymentHistoryDto"];
export type ItemPersetujuan = S["FinanceApprovalDto"];
export type InvoiceTerbuka = S["AllocatableInvoiceDto"];
export type DetailInvoice = S["FinanceInvoiceDetailDto"];
export type Pengaturan = S["BankStatementSettingsDto"];
export type Ringkasan = S["BankStatementSummaryDto"];
export type HasilCatatan = S["PaymentRecordResultDto"];
export type HasilAlokasi = S["PaymentAllocationCreatedDto"];
export type HasilKeputusanAlokasi = S["PaymentAllocationDecisionDto"];
export type StatusCatatan = S["PaymentRecordStatusDto"];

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

export interface Halaman<T> {
  readonly items: readonly T[];
  readonly hasMore: boolean;
  readonly nextCursor: string | null;
}

/** Teks per kode (docs/05-response-codes.md), dipilih dari kode, bukan dari isi respons mentah. */
const PESAN_KODE: Record<string, string> = {
  [RC.csrfDitolak]: "Permintaan tidak dapat diverifikasi. Muat ulang halaman lalu coba lagi.",
  [RC.konflikStatus]: "Status catatan ini sudah berubah (misalnya sudah diputuskan orang lain). Muat ulang halaman.",
  [RC.kunciIdempotensiDipakai]: "Permintaan ini sudah pernah dikirim dengan isi berbeda. Muat ulang halaman lalu isi ulang.",
  [RC.mutasiSudahTercatat]:
    "Mutasi dengan rekening tujuan, tanggal valuta, dan referensi bank ini sudah tercatat. Satu transfer hanya dicatat sekali. Bila mutasi lama salah, balik dulu mutasi lama lalu catat ulang.",
  [RC.alokasiMelebihiMutasi]: "Total alokasi melebihi sisa mutasi. Kurangi salah satu alokasi.",
  [RC.alokasiMelebihiTagihan]: "Nominal melebihi sisa tagihan invoice. Isi paling banyak sebesar sisa tagihan.",
  [RC.invoiceTidakMenerimaPembayaran]: "Invoice sudah Lunas atau Dibatalkan sehingga tidak menerima alokasi. Muat ulang daftar invoice.",
  [RC.pembalikAlokasiDitolak]: "Pembalik tidak dapat dilakukan karena pesanan sudah dijadwalkan atau selesai.",
  [RC.masihAdaAlokasi]: "Masih ada alokasi yang berlaku atau menunggu. Balik semua alokasinya dulu.",
  [RC.lintasPerusahaanBelumDikonfirmasi]:
    "Alokasi ini lintas perusahaan (nama pengirim berbeda dengan perusahaan invoice). Centang konfirmasi lalu kirim lagi.",
  [RC.pemisahanTugasPembayaran]: "Anda yang mencatat langkah ini, jadi tidak dapat memutuskannya. Minta Keuangan lain atau Super Admin.",
};

const PESAN_STATUS: Record<number, string> = {
  401: PESAN_SESI_BERAKHIR,
  403: "Menu ini hanya untuk sub-peran Keuangan.",
  404: "Data tidak ditemukan.",
  413: "Ukuran berkas melebihi batas.",
  415: "Hanya berkas PDF, JPG, atau PNG yang diizinkan.",
  422: "Isian tidak valid. Periksa isian yang ditandai.",
  429: "Terlalu banyak permintaan. Coba lagi sebentar lagi.",
  503: "Layanan sedang tidak tersedia. Coba lagi nanti.",
};

/** Galat dari respons API (ADR-034). Isi galat mentah tidak pernah ditampilkan atau dicatat; pesan isian dari server. */
export function galatMutasi(status: number, badan: unknown): Gagal {
  const g = bacaGalat(badan);
  const pesan = (g.kode === null ? undefined : PESAN_KODE[g.kode]) ?? PESAN_STATUS[status] ?? "Permintaan gagal. Coba lagi.";
  return { ok: false, status, kode: g.kode, pesan, isian: g.errors };
}

export interface IsianMutasi {
  readonly value_date: string;
  readonly bank_reference: string;
  readonly amount_idr: number;
  readonly payer_name: string;
  readonly payer_account_last4: string;
  readonly transfer_note: string | null;
}

export interface BarisAlokasi {
  readonly b2b_invoice_id: string;
  readonly amount_idr: number;
}

export interface KlienMutasi {
  pengaturan(): Promise<Hasil<Pengaturan>>;
  ringkasan(): Promise<Hasil<Ringkasan>>;
  daftar(q: { status?: StatusCatatan; q?: string; cursor?: string }): Promise<Hasil<Halaman<Mutasi>>>;
  detail(id: string): Promise<Hasil<DetailMutasi>>;
  /** Slot unggah, unggah ke object storage, lalu catat mutasi (AC1, AC8). */
  catat(isi: IsianMutasi, bukti: File): Promise<Hasil<HasilCatatan>>;
  bukaBukti(id: string): Promise<Hasil<{ readonly url: string }>>;
  putuskanMutasi(id: string, langkah: LangkahDitinjau, setuju: boolean, cocokRekeningKoran: boolean, alasan: KodeTolak | null): Promise<Hasil<HasilCatatan>>;
  balikMutasi(id: string, alasan: KodeBalik): Promise<Hasil<HasilCatatan>>;
  invoiceTerbuka(q: string): Promise<Hasil<readonly InvoiceTerbuka[]>>;
  alokasikan(mutasi: string, kunci: string, baris: readonly BarisAlokasi[], lintasDikonfirmasi: boolean): Promise<Hasil<HasilAlokasi>>;
  putuskanAlokasi(id: string, langkah: LangkahDitinjau, setuju: boolean, alasan: KodeTolak | null): Promise<Hasil<HasilKeputusanAlokasi>>;
  balikAlokasi(id: string, alasan: KodeBalik): Promise<Hasil<HasilCatatan>>;
  persetujuan(): Promise<Hasil<readonly ItemPersetujuan[]>>;
  invoice(id: string): Promise<Hasil<DetailInvoice>>;
}

/**
 * Langkah yang ditinjau penyetuju: status menunggu dan versi catatan yang tampil di layar. Server menolak keputusan
 * (`3005`, tanpa efek) bila catatan sudah berubah, mis. pembalik diminta sesudah layar dibuka (BLOKIR-1 review US-1910).
 */
export interface LangkahDitinjau {
  readonly status: "pending_approval" | "reversal_pending";
  readonly version: number;
}

/** Langkah yang ditinjau dari butir antrean; `null` bila butir tidak sedang menunggu keputusan. */
export function langkahDitinjau(i: { readonly status: string; readonly version: number }): LangkahDitinjau | null {
  return i.status === "pending_approval" || i.status === "reversal_pending" ? { status: i.status, version: i.version } : null;
}

interface Respons {
  readonly data?: unknown;
  readonly error?: unknown;
  readonly response: Response;
}

export interface OpsiKlienMutasi {
  readonly basis?: string;
  readonly fetch?: typeof fetch;
  readonly fetchUnggah?: typeof fetch;
}

/** Klien dari browser lewat BFF; token CSRF sesi di `X-CSRF-Token` (token OIDC tidak ada di browser). */
export function buatKlienMutasi(csrfToken: string, opsi: OpsiKlienMutasi = {}): KlienMutasi {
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
      return galatMutasi(503, null);
    }
    if (!r.response.ok) return galatMutasi(r.response.status, r.error);
    return { ok: true, data: ambil(r) };
  };
  const mutasi = (id: string) => ({ params: { path: { bank_statement_entry_id: id } } });
  const alokasi = (id: string) => ({ params: { path: { b2b_payment_allocation_id: id } } });
  return {
    pengaturan: () => kerjakan(c.GET("/backoffice/v1/bank-statement-settings"), (r) => bacaData(r.data) as Pengaturan),
    ringkasan: () => kerjakan(c.GET("/backoffice/v1/bank-statement-summary"), (r) => bacaData(r.data) as Ringkasan),
    daftar: (q) =>
      kerjakan(
        c.GET("/backoffice/v1/bank-statement-entries", {
          params: {
            query: {
              limit: 20,
              ...(q.status === undefined ? {} : { status: q.status }),
              ...(q.q === undefined || q.q.trim() === "" ? {} : { q: q.q.trim() }),
              ...(q.cursor === undefined ? {} : { cursor: q.cursor }),
            },
          },
        }),
        (r) => bacaHalaman<Mutasi>(r.data),
      ),
    detail: (id) => kerjakan(c.GET("/backoffice/v1/bank-statement-entries/{bank_statement_entry_id}", mutasi(id)), (r) => bacaData(r.data) as DetailMutasi),
    catat: async (isi, bukti) => {
      const slot = await kerjakan(
        c.POST("/backoffice/v1/bank-transfer-proof-upload-slots", { body: { content_type: bukti.type, size_bytes: bukti.size } }),
        (r) => bacaData(r.data) as S["CorporateUploadSlotDto"],
      );
      if (!slot.ok) return slot;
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
        if (!res.ok) return galatMutasi(503, null);
      } catch {
        return galatMutasi(503, null);
      }
      return kerjakan(
        c.POST("/backoffice/v1/bank-statement-entries", { body: { ...isi, upload_slot_id: slot.data.upload_slot_id } }),
        (r) => bacaData(r.data) as HasilCatatan,
      );
    },
    bukaBukti: (id) =>
      kerjakan(c.POST("/backoffice/v1/bank-statement-entries/{bank_statement_entry_id}/proof-download-url", mutasi(id)), (r) => ({
        url: (bacaData(r.data) as S["DocumentUrlDto"]).url,
      })),
    putuskanMutasi: (id, langkah, setuju, cocok, alasan) =>
      kerjakan(
        c.POST("/backoffice/v1/bank-statement-entries/{bank_statement_entry_id}/decision", {
          ...mutasi(id),
          body: {
            ...(setuju ? { decision: "approve", statement_checked: cocok } : { decision: "reject", reason_code: alasan }),
            expected_status: langkah.status,
            expected_version: langkah.version,
          },
        }),
        (r) => bacaData(r.data) as HasilCatatan,
      ),
    balikMutasi: (id, alasan) =>
      kerjakan(
        c.POST("/backoffice/v1/bank-statement-entries/{bank_statement_entry_id}/reversal", { ...mutasi(id), body: { reason_code: alasan } }),
        (r) => bacaData(r.data) as HasilCatatan,
      ),
    invoiceTerbuka: (q) =>
      kerjakan(
        c.GET("/backoffice/v1/allocatable-invoices", { params: { query: q.trim() === "" ? {} : { q: q.trim() } } }),
        (r) => (bacaDaftar(r.data) ?? []) as readonly InvoiceTerbuka[],
      ),
    alokasikan: (id, kunci, baris, lintas) =>
      kerjakan(
        c.POST("/backoffice/v1/bank-statement-entries/{bank_statement_entry_id}/allocations", {
          ...mutasi(id),
          body: { client_request_id: kunci, allocations: [...baris], cross_company_acknowledged: lintas },
        }),
        (r) => bacaData(r.data) as HasilAlokasi,
      ),
    putuskanAlokasi: (id, langkah, setuju, alasan) =>
      kerjakan(
        c.POST("/backoffice/v1/payment-allocations/{b2b_payment_allocation_id}/decision", {
          ...alokasi(id),
          body: {
            ...(setuju ? { decision: "approve" } : { decision: "reject", reason_code: alasan }),
            expected_status: langkah.status,
            expected_version: langkah.version,
          },
        }),
        (r) => bacaData(r.data) as HasilKeputusanAlokasi,
      ),
    balikAlokasi: (id, alasan) =>
      kerjakan(
        c.POST("/backoffice/v1/payment-allocations/{b2b_payment_allocation_id}/reversal", { ...alokasi(id), body: { reason_code: alasan } }),
        (r) => bacaData(r.data) as HasilCatatan,
      ),
    persetujuan: () => kerjakan(c.GET("/backoffice/v1/finance-approvals"), (r) => (bacaDaftar(r.data) ?? []) as readonly ItemPersetujuan[]),
    invoice: (id) => kerjakan(c.GET("/backoffice/v1/corporate-invoices/{b2b_invoice_id}", { params: { path: { b2b_invoice_id: id } } }), (r) => bacaData(r.data) as DetailInvoice),
  };
}
