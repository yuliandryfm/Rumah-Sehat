import { PengaturanPajak } from "../../../komponen/keuangan-rekanan/PengaturanPajak.tsx";
import { wajibSesi } from "../../../lib/server/sesi.ts";

/** Pengaturan pajak Ruang Sehat (CR-057 Paket 1B, US-1926 AC1). Hanya Keuangan; otorisasi di API Rust. */
export default async function HalamanPengaturanPajak() {
  const { csrfToken } = await wajibSesi();
  return <PengaturanPajak csrfToken={csrfToken} />;
}
