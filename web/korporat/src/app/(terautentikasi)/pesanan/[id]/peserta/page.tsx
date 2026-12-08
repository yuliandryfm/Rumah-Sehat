import type { Metadata } from "next";
import { PesertaPesanan } from "../../../../../komponen/pesanan/PesertaPesanan.tsx";
import { wajibSesi } from "../../../../../lib/server/sesi.ts";

export const metadata: Metadata = { title: "Peserta pesanan" };

const UUID = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i;
/** UUID nil: pasti tidak ada, jadi API menjawab 404 dan halaman menampilkan "Data tidak ditemukan" (KR-14). */
const UUID_NIL = "00000000-0000-0000-0000-000000000000";

/** Tab Peserta detail pesanan (KR-26, CR-051 §6.3). Pesanan perusahaan lain dijawab sama dengan yang tidak ada. */
export default async function HalamanPesertaPesanan({ params }: { params: Promise<{ id: string }> }) {
  const { csrfToken } = await wajibSesi();
  const { id } = await params;
  return <PesertaPesanan csrfToken={csrfToken} id={UUID.test(id) ? id : UUID_NIL} />;
}
