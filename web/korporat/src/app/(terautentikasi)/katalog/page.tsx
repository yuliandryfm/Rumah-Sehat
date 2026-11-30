import type { Metadata } from "next";
import { KatalogKorporat } from "../../../komponen/katalog/KatalogKorporat.tsx";
import { wajibSesi } from "../../../lib/server/sesi.ts";

export const metadata: Metadata = { title: "Katalog layanan" };

/** Katalog layanan korporat (US-1905). Perusahaan yang belum Aktif dijawab server 403 dan tampil sebagai layar akses. */
export default async function HalamanKatalog() {
  const { csrfToken } = await wajibSesi();
  return <KatalogKorporat csrfToken={csrfToken} />;
}
