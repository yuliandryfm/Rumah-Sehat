import type { Metadata } from "next";
import { FormPesanan } from "../../../../komponen/pesanan/FormPesanan.tsx";
import { wajibSesi } from "../../../../lib/server/sesi.ts";

export const metadata: Metadata = { title: "Pesan paket" };

const UUID = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i;

/**
 * Pesan paket katalog (KR-22, KR-23; CR-047 Paket 3): `?paket=<catalog_item_id>`. Paket yang tidak ada di katalog
 * perusahaan, atau parameter yang bukan UUID, tampil "Data tidak ditemukan".
 */
export default async function HalamanPesanPaket({
  searchParams,
}: {
  searchParams: Promise<Record<string, string | string[] | undefined>>;
}) {
  const { csrfToken } = await wajibSesi();
  const { paket } = await searchParams;
  const id = typeof paket === "string" && UUID.test(paket) ? paket.toLowerCase() : "";
  return <FormPesanan csrfToken={csrfToken} paketId={id} />;
}
