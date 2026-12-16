import type { Metadata } from "next";
import { SimulasiPembayaran } from "../../../../../komponen/tagihan/SimulasiPembayaran.tsx";
import { wajibSesi } from "../../../../../lib/server/sesi.ts";
import { referensiBayarSah } from "../../../../../lib/tagihan/model.ts";

export const metadata: Metadata = { title: "Simulasi pembayaran" };

/** Referensi yang pasti tidak ada (bentuk sah), sehingga API menjawab 404 dan halaman menampilkan "Data tidak ditemukan". */
const REFERENSI_KOSONG = "KP-000000-000000";

function bacaReferensi(segmen: string): string {
  try {
    return decodeURIComponent(segmen);
  } catch {
    return "";
  }
}

/**
 * Halaman bayar DOKU tiruan untuk demo (KEPUTUSAN-1773). URL ini adalah `DOKU_SIMULATION_PAGE_URL/<referensi>` yang
 * dikembalikan API saat HR menekan Bayar dalam mode simulasi; di luar mode simulasi API menjawab 404.
 */
export default async function HalamanSimulasiPembayaran({ params }: { params: Promise<{ referensi: string }> }) {
  const { csrfToken } = await wajibSesi();
  const { referensi } = await params;
  const nilai = bacaReferensi(referensi);
  return <SimulasiPembayaran csrfToken={csrfToken} referensi={referensiBayarSah(nilai) ? nilai : REFERENSI_KOSONG} />;
}
