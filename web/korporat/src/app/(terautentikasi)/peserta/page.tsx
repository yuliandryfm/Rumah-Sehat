import type { Metadata } from "next";
import { DaftarPeserta } from "../../../komponen/peserta/DaftarPeserta.tsx";
import { wajibSesi } from "../../../lib/server/sesi.ts";

export const metadata: Metadata = { title: "Peserta" };

/**
 * Daftar peserta perusahaan (CR-051 P2, US-1918 AC1-AC2). Perusahaan yang belum Aktif dijawab server 403 dan tampil
 * sebagai layar akses. `?dihapus=1` hanya menampilkan pemberitahuan sesudah hapus; tidak ada data peserta di URL.
 */
export default async function HalamanPeserta({
  searchParams,
}: {
  searchParams: Promise<Record<string, string | string[] | undefined>>;
}) {
  const { csrfToken } = await wajibSesi();
  const q = await searchParams;
  return <DaftarPeserta csrfToken={csrfToken} dihapus={q["dihapus"] === "1"} />;
}
