import type { Metadata } from "next";
import { PanelMasterLayanan } from "../../../komponen/katalog/PanelMasterLayanan.tsx";
import { profilSesi } from "../../../lib/server/profil.ts";
import { wajibSesi } from "../../../lib/server/sesi.ts";

export const metadata: Metadata = { title: "Master jenis layanan" };

/**
 * Master jenis layanan (CR-023, CR-047 C8). Sub-peran dari profil `GET /backoffice/v1/me` (token di server) menentukan
 * aksi yang ditawarkan: tulis master hanya Super Admin (KEPUTUSAN-577), tanda PPN hanya Keuangan (KEPUTUSAN-1141,
 * TD-341). Otorisasi tetap di API Rust.
 */
export default async function HalamanMasterLayanan() {
  const { csrfToken, sesi } = await wajibSesi();
  const profil = await profilSesi(sesi);
  const sub = profil?.subPeran ?? [];
  return <PanelMasterLayanan csrfToken={csrfToken} superAdmin={sub.includes("Super Admin")} keuangan={sub.includes("Keuangan")} />;
}
