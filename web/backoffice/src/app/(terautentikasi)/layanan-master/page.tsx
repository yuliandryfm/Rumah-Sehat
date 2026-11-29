import type { Metadata } from "next";
import { PanelMasterLayanan } from "../../../komponen/katalog/PanelMasterLayanan.tsx";
import { wajibSesi } from "../../../lib/server/sesi.ts";

export const metadata: Metadata = { title: "Master jenis layanan" };

/** Master jenis layanan (CR-023, CR-047 C8). Tautan menu ditambahkan orkestrator saat merge (navigasi milik agen lain). */
export default async function HalamanMasterLayanan() {
  const { csrfToken } = await wajibSesi();
  return <PanelMasterLayanan csrfToken={csrfToken} />;
}
