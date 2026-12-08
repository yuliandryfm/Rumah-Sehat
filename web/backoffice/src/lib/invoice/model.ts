import type { BadgeTone } from "@rs/ui";
import type { AlasanBatal, SaringanStatusInvoice } from "./klien.ts";

/**
 * Status invoice persis UP-80 (US-1909): Terbit, Lunas, Lewat jatuh tempo, Dibatalkan. Nada sama dengan web korporat
 * (`web/korporat/src/lib/pesanan/model.ts`). Status tidak dikenal tampil netral, tidak ditebak.
 */
const LABEL_STATUS: Record<string, { readonly label: string; readonly tone: BadgeTone }> = {
  issued: { label: "Terbit", tone: "warning" },
  paid: { label: "Lunas", tone: "success" },
  overdue: { label: "Lewat jatuh tempo", tone: "danger" },
  cancelled: { label: "Dibatalkan", tone: "neutral" },
};

export function labelStatusInvoice(status: string): { readonly label: string; readonly tone: BadgeTone } {
  return LABEL_STATUS[status] ?? { label: "Status belum diketahui", tone: "neutral" };
}

/** Nilai `?status` dari URL yang dikenal; selain itu `undefined` (semua status, tidak menebak). */
export function saringanStatusDariUrl(nilai: string | string[] | undefined): SaringanStatusInvoice | undefined {
  return nilai === "issued" || nilai === "paid" || nilai === "overdue" || nilai === "cancelled" ? nilai : undefined;
}

/** Hanya Terbit dan Lewat jatuh tempo yang dapat dibatalkan + diganti (server tetap memutuskan, `3005`). */
export const dapatDiganti = (status: string): boolean => status === "issued" || status === "overdue";

/**
 * Kode alasan pembatalan dari server (KEPUTUSAN-1326) dengan label tampilan. Label DRAF: belum ditinjau user/Keuangan
 * (TD-472); kode tetap. Urutan = urutan pilihan di layar.
 */
export const ALASAN_BATAL: readonly { readonly kode: AlasanBatal; readonly label: string }[] = [
  { kode: "company_data_correction", label: "Koreksi data perusahaan" },
  { kode: "bank_account_change", label: "Perubahan rekening tujuan" },
  { kode: "other", label: "Lainnya" },
];
