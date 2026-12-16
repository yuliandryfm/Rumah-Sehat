import { DaftarPenutupan } from "../../../komponen/penyelesaian/DaftarPenutupan.tsx";
import { wajibSesi } from "../../../lib/server/sesi.ts";

/** Penutupan manual pesanan korporat untuk Keuangan (US-1925 AC5–AC8). Otorisasi di API Rust. */
export default async function HalamanPenutupanPesanan() {
  const { csrfToken } = await wajibSesi();
  return <DaftarPenutupan csrfToken={csrfToken} />;
}
