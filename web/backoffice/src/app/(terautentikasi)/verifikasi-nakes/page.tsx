import { DaftarVerifikasiNakes } from "../../../komponen/verifikasi-nakes/DaftarVerifikasiNakes.tsx";
import { wajibSesi } from "../../../lib/server/sesi.ts";

/** Antrean verifikasi tenaga kesehatan untuk Verifikator (US-203 AC1). Otorisasi di API Rust. */
export default async function HalamanVerifikasiNakes() {
  const { csrfToken } = await wajibSesi();
  return <DaftarVerifikasiNakes csrfToken={csrfToken} />;
}
