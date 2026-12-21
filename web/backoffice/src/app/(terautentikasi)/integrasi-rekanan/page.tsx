import { DaftarIntegrasiRekanan } from "../../../komponen/integrasi-rekanan/DaftarIntegrasiRekanan.tsx";
import { wajibSesi } from "../../../lib/server/sesi.ts";

/** Pemantauan integrasi rekanan (US-1405 AC1-AC3): Super Admin dan Verifikator. Otorisasi di API Rust. */
export default async function HalamanIntegrasiRekanan() {
  const { csrfToken } = await wajibSesi();
  return <DaftarIntegrasiRekanan csrfToken={csrfToken} />;
}
