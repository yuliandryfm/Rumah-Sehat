import { DaftarKeuanganRekanan } from "../../../komponen/keuangan-rekanan/DaftarKeuanganRekanan.tsx";
import { wajibSesi } from "../../../lib/server/sesi.ts";

/** Keuangan rekanan (CR-057 Paket 1): rekening settlement, perjanjian korporat, profil pajak. Otorisasi di API Rust. */
export default async function HalamanKeuanganRekanan() {
  const { csrfToken } = await wajibSesi();
  return <DaftarKeuanganRekanan csrfToken={csrfToken} />;
}
