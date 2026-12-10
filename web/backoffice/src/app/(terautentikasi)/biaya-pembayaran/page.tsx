import { BiayaPembayaran } from "../../../komponen/keuangan-rekanan/BiayaPembayaran.tsx";
import { wajibSesi } from "../../../lib/server/sesi.ts";

/** Biaya layanan pembayaran korporat (CR-057 Paket 1C, US-1927). Hanya Keuangan; otorisasi di API Rust. */
export default async function HalamanBiayaPembayaran() {
  const { csrfToken } = await wajibSesi();
  return <BiayaPembayaran csrfToken={csrfToken} />;
}
