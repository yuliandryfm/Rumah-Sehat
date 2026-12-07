import type { Metadata } from "next";
import { DaftarTagihan } from "../../../komponen/tagihan/DaftarTagihan.tsx";
import { wajibSesi } from "../../../lib/server/sesi.ts";

export const metadata: Metadata = { title: "Tagihan" };

/** Daftar invoice perusahaan (KR-27, CR-047 Paket 5b). Perusahaan yang belum Aktif dijawab server 403 dan tampil sebagai layar akses. */
export default async function HalamanTagihan() {
  const { csrfToken } = await wajibSesi();
  return <DaftarTagihan csrfToken={csrfToken} />;
}
