import { DaftarRekonsiliasi } from "../../../komponen/rekonsiliasi/DaftarRekonsiliasi.tsx";
import { wajibSesi } from "../../../lib/server/sesi.ts";

/** Rekonsiliasi harian pembayaran korporat untuk Keuangan (US-1924). Otorisasi di API Rust. */
export default async function HalamanRekonsiliasi() {
  const { csrfToken } = await wajibSesi();
  return <DaftarRekonsiliasi csrfToken={csrfToken} />;
}
