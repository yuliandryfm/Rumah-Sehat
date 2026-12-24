import type { Metadata } from "next";
import { RingkasanHasilPesanan } from "../../../../../komponen/pesanan/RingkasanHasilPesanan.tsx";
import { wajibSesi } from "../../../../../lib/server/sesi.ts";

export const metadata: Metadata = { title: "Ringkasan hasil peserta" };

const UUID = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i;
/** UUID nil: pasti tidak ada, jadi API menjawab 404 dan halaman menampilkan "Data tidak ditemukan" (KR-14). */
const UUID_NIL = "00000000-0000-0000-0000-000000000000";

/** Tab Ringkasan hasil detail pesanan (US-1914). Pesanan perusahaan lain dijawab sama dengan yang tidak ada. */
export default async function HalamanRingkasanHasilPesanan({ params }: { params: Promise<{ id: string }> }) {
  const { csrfToken } = await wajibSesi();
  const { id } = await params;
  return <RingkasanHasilPesanan csrfToken={csrfToken} id={UUID.test(id) ? id : UUID_NIL} />;
}
