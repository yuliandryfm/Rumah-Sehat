import { AntreanPersetujuan } from "../../../komponen/mutasi/AntreanPersetujuan.tsx";
import { wajibSesi } from "../../../lib/server/sesi.ts";

/** Antrean persetujuan orang kedua Keuangan (US-1910 AC6, AC7). Otorisasi di API Rust. */
export default async function HalamanPersetujuanKeuangan() {
  const { csrfToken } = await wajibSesi();
  return <AntreanPersetujuan csrfToken={csrfToken} />;
}
