import { DaftarPerusahaan } from "../../../komponen/daftar-perusahaan/DaftarPerusahaan.tsx";
import { wajibSesi } from "../../../lib/server/sesi.ts";

/** Daftar perusahaan dan anggota HR untuk Verifikator (US-1916 bagian K1, TD-39). Otorisasi di API Rust. */
export default async function HalamanDaftarPerusahaan() {
  const { csrfToken } = await wajibSesi();
  return <DaftarPerusahaan csrfToken={csrfToken} />;
}
