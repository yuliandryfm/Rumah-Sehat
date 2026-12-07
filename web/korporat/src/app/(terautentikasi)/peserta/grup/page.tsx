import type { Metadata } from "next";
import { DaftarGrup } from "../../../../komponen/peserta/DaftarGrup.tsx";
import { wajibSesi } from "../../../../lib/server/sesi.ts";

export const metadata: Metadata = { title: "Grup peserta" };

/**
 * Daftar grup peserta (CR-051 P3, US-1919 AC1), tab "Grup" di menu Peserta. Perusahaan yang belum Aktif dijawab server
 * 403 dan tampil sebagai layar akses. `?dihapus=1` hanya menampilkan pemberitahuan sesudah hapus; tanpa data di URL.
 */
export default async function HalamanGrup({
  searchParams,
}: {
  searchParams: Promise<Record<string, string | string[] | undefined>>;
}) {
  const { csrfToken } = await wajibSesi();
  const q = await searchParams;
  return <DaftarGrup csrfToken={csrfToken} dihapus={q["dihapus"] === "1"} />;
}
