import type { Metadata } from "next";
import { DaftarPesanan } from "../../../komponen/pesanan/DaftarPesanan.tsx";
import { wajibSesi } from "../../../lib/server/sesi.ts";

export const metadata: Metadata = { title: "Pesanan" };

/** Daftar pesanan perusahaan (KR-25, CR-047 Paket 2). Perusahaan yang belum Aktif dijawab server 403 dan tampil sebagai layar akses. */
export default async function HalamanPesanan() {
  const { csrfToken } = await wajibSesi();
  return <DaftarPesanan csrfToken={csrfToken} />;
}
