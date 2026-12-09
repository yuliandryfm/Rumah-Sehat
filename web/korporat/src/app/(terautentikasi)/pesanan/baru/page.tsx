import type { Metadata } from "next";
import { WizardPesanan } from "../../../../komponen/pesanan/WizardPesanan.tsx";
import { wajibSesi } from "../../../../lib/server/sesi.ts";

export const metadata: Metadata = { title: "Buat pesanan" };

const UUID = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i;

/**
 * Wizard pesanan (CR-051 U-8a, KR-22 + KR-23 digabung): tanpa parameter mulai di langkah 1 (Paket); `?paket=<catalog_item_id>`
 * dari katalog membuka langkah 2 dengan paket terpilih. Parameter yang bukan UUID diabaikan (langkah 1); paket yang tidak ada
 * di katalog perusahaan tampil sebagai pemberitahuan di langkah 1. `?pengganti=<corporate_order_id>` (US-1920 AC2) mengisikan
 * paket, lokasi, dan pilihan peserta pesanan yang dibatalkan; ID yang bukan UUID diabaikan.
 */
export default async function HalamanBuatPesanan({
  searchParams,
}: {
  searchParams: Promise<Record<string, string | string[] | undefined>>;
}) {
  const { csrfToken } = await wajibSesi();
  const { paket, pengganti } = await searchParams;
  const id = typeof paket === "string" && UUID.test(paket) ? paket.toLowerCase() : "";
  const asal = typeof pengganti === "string" && UUID.test(pengganti) ? pengganti.toLowerCase() : "";
  return <WizardPesanan csrfToken={csrfToken} paketId={id} penggantiId={asal} />;
}
