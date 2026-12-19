import type { Metadata } from "next";
import { redirect } from "next/navigation";
import { PilihAplikasi } from "../../komponen/aplikasi/PilihAplikasi.tsx";
import { pathAplikasi } from "../../lib/navigasi.ts";
import { profilSesiPermintaan } from "../../lib/server/profil.ts";

export const metadata: Metadata = { title: "Pilih aplikasi" };

/**
 * Halaman awal setelah masuk (CR-063): "Pilih aplikasi" berisi kartu aplikasi Back Office yang dipegang admin. Admin
 * dengan tepat satu aplikasi langsung masuk ke beranda aplikasi itu. Profil gagal dimuat = tanpa aplikasi (gagal-tertutup,
 * KEPUTUSAN-621).
 */
export default async function HalamanPilihAplikasi() {
  const profil = await profilSesiPermintaan();
  const aplikasi = profil?.aplikasi ?? [];
  const satu = aplikasi.length === 1 ? aplikasi[0] : undefined;
  if (satu !== undefined) redirect(pathAplikasi(satu));
  return <PilihAplikasi aplikasi={aplikasi} subPeran={profil?.subPeran ?? []} />;
}
