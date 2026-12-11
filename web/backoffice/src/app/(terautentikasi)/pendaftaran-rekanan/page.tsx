import { DaftarPendaftaranRekanan } from "../../../komponen/pendaftaran-rekanan/DaftarPendaftaranRekanan.tsx";
import { wajibSesi } from "../../../lib/server/sesi.ts";

/** Daftar pendaftaran rekanan untuk Verifikator (US-205 AC1). Otorisasi di API Rust. */
export default async function HalamanPendaftaranRekanan() {
  const { csrfToken } = await wajibSesi();
  return <DaftarPendaftaranRekanan csrfToken={csrfToken} />;
}
