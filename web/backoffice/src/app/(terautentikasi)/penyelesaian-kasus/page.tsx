import { DaftarPenyelesaian } from "../../../komponen/penyelesaian/DaftarPenyelesaian.tsx";
import { wajibSesi } from "../../../lib/server/sesi.ts";

/** Penyelesaian kasus khusus untuk Keuangan (US-1925 AC1–AC4). Otorisasi di API Rust. */
export default async function HalamanPenyelesaianKasus() {
  const { csrfToken } = await wajibSesi();
  return <DaftarPenyelesaian csrfToken={csrfToken} />;
}
