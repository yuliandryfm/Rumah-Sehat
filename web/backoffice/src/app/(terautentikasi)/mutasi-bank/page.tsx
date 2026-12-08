import { DaftarMutasi } from "../../../komponen/mutasi/DaftarMutasi.tsx";
import { wajibSesi } from "../../../lib/server/sesi.ts";

/** Mutasi bank untuk Keuangan (US-1910): daftar transfer masuk dari rekening koran. Otorisasi di API Rust. */
export default async function HalamanMutasiBank() {
  const { csrfToken } = await wajibSesi();
  return <DaftarMutasi csrfToken={csrfToken} />;
}
