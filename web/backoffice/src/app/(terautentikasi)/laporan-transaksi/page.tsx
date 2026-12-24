import type { Metadata } from "next";
import { LaporanTransaksi } from "../../../komponen/laporan-transaksi/LaporanTransaksi.tsx";
import { wajibSesi } from "../../../lib/server/sesi.ts";

export const metadata: Metadata = { title: "Laporan transaksi pasien" };

/** Laporan transaksi pasien Keuangan dan Super Admin (US-811 AC1, AC3 bagian pasien). Otorisasi di API Rust. */
export default async function HalamanLaporanTransaksi() {
  const { csrfToken } = await wajibSesi();
  return <LaporanTransaksi csrfToken={csrfToken} />;
}
