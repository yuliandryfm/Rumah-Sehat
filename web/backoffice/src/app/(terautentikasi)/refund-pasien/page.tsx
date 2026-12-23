import type { Metadata } from "next";
import { AntreanRefund } from "../../../komponen/refund-pasien/AntreanRefund.tsx";
import { wajibSesi } from "../../../lib/server/sesi.ts";

export const metadata: Metadata = { title: "Refund pasien manual" };

/** Antrean Keuangan dana pasien yang perlu dikembalikan secara manual (TD-1205). Otorisasi di API Rust. */
export default async function HalamanRefundPasien() {
  const { csrfToken } = await wajibSesi();
  return <AntreanRefund csrfToken={csrfToken} />;
}
