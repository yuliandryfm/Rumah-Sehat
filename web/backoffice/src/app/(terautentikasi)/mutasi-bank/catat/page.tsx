import { FormCatatMutasi } from "../../../../komponen/mutasi/FormCatatMutasi.tsx";
import { wajibSesi } from "../../../../lib/server/sesi.ts";

/** Catat mutasi bank dengan bukti transfer (US-1910 AC1, AC8). Otorisasi di API Rust. */
export default async function HalamanCatatMutasi() {
  const { csrfToken } = await wajibSesi();
  return <FormCatatMutasi csrfToken={csrfToken} />;
}
