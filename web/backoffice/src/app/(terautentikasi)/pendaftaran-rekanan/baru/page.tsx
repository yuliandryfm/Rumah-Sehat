import { FormPendaftaranRekanan } from "../../../../komponen/pendaftaran-rekanan/FormPendaftaranRekanan.tsx";
import { wajibSesi } from "../../../../lib/server/sesi.ts";

/** Formulir pendaftaran rekanan oleh Verifikator (US-205 AC1). Otorisasi di API Rust. */
export default async function HalamanDaftarkanRekanan() {
  const { csrfToken } = await wajibSesi();
  return <FormPendaftaranRekanan csrfToken={csrfToken} />;
}
