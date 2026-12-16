import type { Metadata } from "next";
import { KehadiranPesanan } from "../../../../../komponen/pesanan/KehadiranPesanan.tsx";
import { wajibSesi } from "../../../../../lib/server/sesi.ts";

export const metadata: Metadata = { title: "Kehadiran peserta" };

const UUID = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i;
/** UUID nil: pasti tidak ada, jadi API menjawab 404 dan halaman menampilkan "Data tidak ditemukan" (KR-14). */
const UUID_NIL = "00000000-0000-0000-0000-000000000000";

/** Tab Kehadiran detail pesanan (US-1912). Pesanan perusahaan lain dijawab sama dengan yang tidak ada (AC4). */
export default async function HalamanKehadiranPesanan({ params }: { params: Promise<{ id: string }> }) {
  const { csrfToken } = await wajibSesi();
  const { id } = await params;
  return <KehadiranPesanan csrfToken={csrfToken} id={UUID.test(id) ? id : UUID_NIL} />;
}
