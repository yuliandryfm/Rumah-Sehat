import type { Metadata } from "next";
import { DetailGrup } from "../../../../../komponen/peserta/DetailGrup.tsx";
import { wajibSesi } from "../../../../../lib/server/sesi.ts";

export const metadata: Metadata = { title: "Detail grup" };

const UUID = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i;
/** UUID nil: pasti tidak ada, jadi API menjawab 404 dan halaman menampilkan "Data tidak ditemukan" (KR-14). */
const UUID_NIL = "00000000-0000-0000-0000-000000000000";

/**
 * Detail grup, anggota, ganti nama, dan hapus (CR-051 P3, US-1919 AC4-AC9). Grup perusahaan lain dijawab sama dengan
 * yang tidak ada (AC9, KU-03). Data dimuat di klien lewat BFF (`no-store`).
 */
export default async function HalamanDetailGrup({ params }: { params: Promise<{ id: string }> }) {
  const { csrfToken } = await wajibSesi();
  const { id } = await params;
  // ID yang bukan UUID tidak pernah diteruskan ke API.
  return <DetailGrup csrfToken={csrfToken} id={UUID.test(id) ? id : UUID_NIL} />;
}
